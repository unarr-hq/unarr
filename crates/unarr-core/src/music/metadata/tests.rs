use super::*;
use std::path::Path;

fn recorded(rel: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/metadata/api.lidarr.audio/api/v0.4")
        .join(rel);
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}

const REMIXES: &str = "9c03cd1a-4bde-30ca-b06a-e62dfc066b11";

#[test]
fn a_recorded_album_maps_as_the_original_maps_it() {
    let album = AlbumResource::from_json(recorded(&format!("album/{REMIXES}.json"))).unwrap();
    let releases = map_album(&album, 0, &|_| 0);
    assert!(!releases.is_empty());
    let r = releases
        .iter()
        .find(|r| r.foreign_release_id == "6157b318-0987-4f51-8d5c-b301b6fd6998")
        .unwrap();
    assert_eq!(r.track_count, 4);
    assert_eq!(
        r.tracks[0].foreign_recording_id,
        "81d260e3-995c-49be-b28b-6a5f82b084ec"
    );
    assert_eq!(r.tracks[0].duration, 236786);
    // No media in the answer: one "Unknown" medium per medium number.
    assert_eq!(
        r.media,
        vec![Medium {
            number: 1,
            name: "Unknown".into(),
            format: "Unknown".into()
        }]
    );
    assert_eq!(r.album.title, "Remixes");
    assert_eq!(r.album.artist.name, "Franz Ferdinand");
    assert_eq!(releases.iter().filter(|r| r.monitored).count(), 1);
}

/// A server playing `api.lidarr.audio` from the recordings: GET by path,
/// `search/fingerprint` by its body, as the mocks name them.
async fn serve() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            let (head, body) = loop {
                let n = sock.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let len: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break (head, buf[end + 4..end + 4 + len].to_vec());
                    }
                }
            };
            let target = head.split_whitespace().nth(1).unwrap().to_string();
            let path = target.trim_start_matches("/api.lidarr.audio/api/v0.4/");
            let file = if head.starts_with("POST") {
                let ids: Vec<String> = serde_json::from_slice(&body).unwrap();
                format!("{}/{}.json", path, ids.join("-"))
            } else {
                format!("{}.json", path.split('?').next().unwrap())
            };
            let p = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/metadata/api.lidarr.audio/api/v0.4")
                .join(&file);
            let (status, body) = match std::fs::read(&p) {
                Ok(b) => ("200 OK", b),
                Err(_) => ("404 Not Found", b"{}".to_vec()),
            };
            let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(&body).await.unwrap();
        }
    });
    format!("http://{addr}")
}

fn client(base: &str) -> LidarrMetadata {
    LidarrMetadata::new(
        crate::http::build(std::time::Duration::from_secs(10)),
        Upstreams::mock(base),
        None,
    )
}

#[tokio::test]
async fn the_album_and_the_fingerprint_search_are_read() {
    let base = serve().await;
    let c = client(&base);
    let album = c.album(REMIXES).await.unwrap();
    assert_eq!(album.title, "Remixes");
    assert!(matches!(
        c.album("00000000-0000-0000-0000-000000000000").await,
        Err(MetadataError::NotFound(_))
    ));
    let ids: Vec<String> = [
        "685ad532-33a1-403e-9790-2d800c72c64b",
        "295d16bc-d21c-49b3-9795-2b83cfe5ac9a",
        "81d260e3-995c-49be-b28b-6a5f82b084ec",
        "e42610ac-c8f6-4302-9fa2-987c1410c2b6",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let found = c.search_by_recording_ids(&ids).await.unwrap();
    assert!(found.iter().any(|a| a.id == REMIXES));
    assert!(found.iter().all(|a| !a.artists.is_empty()));
}

#[test]
fn the_metadata_source_setting_replaces_the_server() {
    let c = LidarrMetadata::new(
        crate::http::build(std::time::Duration::from_secs(1)),
        Upstreams::real(),
        Some("https://mirror.example/api/v0.4"),
    );
    assert_eq!(c.base, "https://mirror.example/api/v0.4/");
    assert!(c.is_custom());
    let d = LidarrMetadata::new(
        crate::http::build(std::time::Duration::from_secs(1)),
        Upstreams::real(),
        Some(" "),
    );
    assert_eq!(d.base, DEFAULT_METADATA_URL);
    assert!(!d.is_custom());
}
