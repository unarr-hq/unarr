//! The HTTP server: `axum::serve` with a limit on how long a connection waits
//! for a request, as Kestrel, the originals' server, has by default and axum
//! gives no way to set.

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::serve::Listener;
use axum::Router;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tower::ServiceExt;

/// How long a connection waits for the whole head of a request, the first or
/// the next. hyper has one timer for a head under way and for a connection
/// idle between two requests, where Kestrel has two (`RequestHeadersTimeout`,
/// 30 s, and `KeepAliveTimeout`, 130 s). This is the idle one: it must be
/// above what the proxies in front keep an idle connection for (90 s in
/// Traefik), or one could send a request on a connection just closed. What
/// comes after the head (an upload, a slow answer, a WebSocket) has no limit.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(130);

/// How long a connection is silent before the system asks whether the
/// client is still there.
const KEEPALIVE: Duration = Duration::from_secs(60);

/// Serve `app` on `listener`, each connection in a task of its own, with the
/// client's address as [`ConnectInfo`]. Never ends: a failed accept is tried
/// again.
pub async fn serve(listener: TcpListener, app: Router) {
    serve_with(listener, app, HEADER_READ_TIMEOUT).await
}

async fn serve_with(mut listener: TcpListener, app: Router, header_read_timeout: Duration) {
    let mut http = hyper::server::conn::http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(header_read_timeout);
    loop {
        // axum's own accept, which waits and tries again after an error.
        let (stream, client) = Listener::accept(&mut listener).await;
        keep_alive(&stream);
        let connection = http
            .serve_connection(TokioIo::new(stream), service(app.clone(), client))
            .with_upgrades();
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::trace!(error = %e, %client, "a connection ended early");
            }
        });
    }
}

/// `app` as hyper calls it, for one connection.
fn service(
    app: Router,
    client: SocketAddr,
) -> impl hyper::service::Service<
    Request<hyper::body::Incoming>,
    Response = axum::response::Response,
    Error = std::convert::Infallible,
    Future = impl Send,
> {
    hyper::service::service_fn(move |request: Request<hyper::body::Incoming>| {
        let mut request = request.map(Body::new);
        request.extensions_mut().insert(ConnectInfo(client));
        app.clone().oneshot(request)
    })
}

fn keep_alive(stream: &TcpStream) {
    let wanted = socket2::TcpKeepalive::new().with_time(KEEPALIVE);
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&wanted) {
        tracing::debug!(error = %e, "could not turn TCP keepalive on");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SHORT: Duration = Duration::from_millis(200);
    const LONGER: Duration = Duration::from_millis(600);

    async fn started(app: Router) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve_with(listener, app, SHORT));
        addr
    }

    /// What the server sends until it closes the connection.
    async fn until_closed(stream: &mut TcpStream) -> String {
        let mut out = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut out))
            .await
            .expect("the server closes the connection")
            .unwrap();
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn a_request_head_that_does_not_end_closes_the_connection() {
        let addr = started(Router::new().route("/", get(|| async { "ok" }))).await;
        for sent in ["", "GET / HT", "GET / HTTP/1.1\r\nHost: x\r\n"] {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(sent.as_bytes()).await.unwrap();
            let answer = until_closed(&mut stream).await;
            assert!(!answer.contains("200 OK"), "{sent:?}: {answer}");
        }
    }

    /// The limit is for the head: a slow body and a slow answer go through,
    /// and the action knows the client.
    #[tokio::test]
    async fn a_slow_upload_and_a_slow_answer_take_their_time() {
        let addr = started(Router::new().route(
            "/",
            post(
                |ConnectInfo(client): ConnectInfo<SocketAddr>, body: String| async move {
                    tokio::time::sleep(LONGER).await;
                    format!("{body} from {client}")
                },
            ),
        ))
        .await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let client = stream.local_addr().unwrap();
        stream
            .write_all(b"POST / HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Length: 6\r\n\r\nabc")
            .await
            .unwrap();
        tokio::time::sleep(LONGER).await;
        stream.write_all(b"def").await.unwrap();
        let answer = until_closed(&mut stream).await;
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        assert!(answer.ends_with(&format!("abcdef from {client}")), "{answer}");
    }

    /// SignalR's connections stay open, silent or not.
    #[tokio::test]
    async fn a_websocket_outlives_the_limit() {
        use axum::extract::ws::{WebSocket, WebSocketUpgrade};
        use futures_util::{SinkExt, StreamExt};
        let addr = started(Router::new().route(
            "/",
            get(|upgrade: WebSocketUpgrade| async {
                upgrade.on_upgrade(|mut socket: WebSocket| async move {
                    while let Some(Ok(message)) = socket.recv().await {
                        let _ = socket.send(message).await;
                    }
                })
            }),
        ))
        .await;
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
            .await
            .unwrap();
        tokio::time::sleep(LONGER).await;
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text("still here".into()))
            .await
            .unwrap();
        let answer = socket.next().await.unwrap().unwrap();
        assert_eq!(answer.into_text().unwrap().as_str(), "still here");
    }

    #[tokio::test]
    async fn an_accepted_connection_has_keepalive_on() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        keep_alive(&stream);
        assert!(socket2::SockRef::from(&stream).keepalive().unwrap());
    }
}
