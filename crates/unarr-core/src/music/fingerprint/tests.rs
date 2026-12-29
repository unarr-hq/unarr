use super::*;

fn vectors() -> Vec<serde_json::Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/vectors/lidarr/fingerprinting/AcoustidResponses.json");
    let wrapped: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    serde_json::from_value(wrapped["data"].clone()).unwrap()
}

/// The fingerprints and durations of a recorded request's form.
fn form_ids(form: &str) -> Vec<AcoustId> {
    let fields: HashMap<&str, &str> = form.split('&').filter_map(|kv| kv.split_once('=')).collect();
    (0..)
        .map_while(|i| {
            let fp = fields.get(format!("fingerprint.{i}").as_str())?;
            let d = fields
                .get(format!("duration.{i}").as_str())
                .and_then(|d| d.parse().ok())
                .unwrap_or(0.0);
            Some(AcoustId {
                duration: d,
                fingerprint: fp.to_string(),
            })
        })
        .collect()
}

#[test]
fn requests_are_the_originals() {
    for v in vectors() {
        let form = v["request"].as_str().unwrap();
        let ids = form_ids(form);
        if form.contains("duration.0") {
            assert_eq!(request_form(&ids.iter().collect::<Vec<_>>()), form);
        }
    }
}

#[test]
fn responses_give_the_recordings_above_the_threshold() {
    let mut answered = 0;
    for v in vectors() {
        let response: LookupResponse = serde_json::from_str(v["response"].as_str().unwrap()).unwrap();
        if response.status.as_deref() != Some("ok") {
            assert!(response.error.is_some());
            continue;
        }
        let n = form_ids(v["request"].as_str().unwrap()).len();
        let mut out = vec![None; n];
        apply_response(&response, &(0..n).collect::<Vec<_>>(), 0.5, &mut out);
        // The original's fixture: every file of the clip is that recording.
        for (i, ids) in out.iter().enumerate() {
            let has_results = response
                .fingerprints
                .iter()
                .any(|f| f.index == i && !f.results.is_empty());
            if has_results {
                assert!(ids
                    .as_ref()
                    .unwrap()
                    .contains(&"30f3f33e-8d0c-4e69-8539-cbd701d18f28".to_string()));
                answered += 1;
            }
        }
    }
    assert!(answered > 0);
}

#[test]
fn json_and_text_outputs_parse() {
    let json = Fpcalc {
        path: "fpcalc".into(),
        version: Some((1, 6, 0)),
        args: args_for(Some((1, 6, 0))),
    };
    assert_eq!(json.args, vec!["-json", "-ignore-errors"]);
    assert_eq!(
        json.parse_output("{\"duration\": 229.29, \"fingerprint\": \"AQAD\"}\n"),
        Some(AcoustId {
            duration: 229.29,
            fingerprint: "AQAD".into()
        })
    );
    let text = Fpcalc {
        args: args_for(Some((1, 3, 2))),
        ..json.clone()
    };
    assert!(text.args.is_empty());
    assert_eq!(
        text.parse_output("FILE=a.mp3\nDURATION=229\nFINGERPRINT=AQAH\n"),
        Some(AcoustId {
            duration: 229.0,
            fingerprint: "AQAH".into()
        })
    );
    assert_eq!(text.parse_output(""), None);
    assert_eq!(
        parse_version("fpcalc version 1.6.0 (FFmpeg Lavc61.3.100 Lavf61.1.100 SwR5.1.100)"),
        Some((1, 6, 0))
    );
}

#[test]
fn the_health_check_is_the_originals() {
    let old = Fpcalc {
        path: "fpcalc".into(),
        version: Some((1, 4, 2)),
        args: Vec::new(),
    };
    let new = Fpcalc {
        version: Some((1, 6, 0)),
        ..old.clone()
    };
    assert_eq!(health_message(AllowFingerprinting::Never, None), None);
    assert_eq!(
        health_message(AllowFingerprinting::NewFiles, None).unwrap().0,
        "fpcalc could not be found. Audio fingerprinting disabled."
    );
    assert_eq!(
        health_message(AllowFingerprinting::AllFiles, Some(&old))
            .unwrap()
            .0,
        "You have an old version of fpcalc. Please upgrade to 1.4.3 or newer."
    );
    assert_eq!(health_message(AllowFingerprinting::NewFiles, Some(&new)), None);
    assert_eq!(AllowFingerprinting::parse(None), AllowFingerprinting::NewFiles);
    assert_eq!(
        AllowFingerprinting::parse(Some("Never")),
        AllowFingerprinting::Never
    );
}

/// `fpcalc` stood in for by a script that answers as 1.6.0 does.
#[test]
fn a_stand_in_fpcalc_is_run_with_the_originals_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("unarr-fpcalc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fpcalc");
    std::fs::write(
        &script,
        "#!/bin/sh\nif [ \"$1\" = -version ]; then echo 'fpcalc version 1.6.0'; exit 0; fi\n\
         [ \"$1\" = -json ] && [ \"$2\" = -ignore-errors ] || exit 3\n\
         printf '{\"duration\": 6.07, \"fingerprint\": \"FP-%s\"}\\n' \"$(basename \"$3\")\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    set_fpcalc_path(Some(script.clone()));
    let fpcalc = Fpcalc::detect().unwrap();
    set_fpcalc_path(None);
    assert_eq!(fpcalc.version, Some((1, 6, 0)));
    let clip = dir.join("clip.mp3");
    std::fs::write(&clip, b"x").unwrap();
    let id = fpcalc.fingerprint(&clip).unwrap();
    assert_eq!(id.fingerprint, "FP-clip.mp3");
    assert_eq!(fpcalc.fingerprint_uncached(&dir.join("missing.mp3")), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An answer without end is stopped, a long one is read whole.
#[test]
fn the_output_of_fpcalc_is_limited() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("unarr-fpcalc-limit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp3");
    std::fs::write(&clip, b"x").unwrap();
    let answer = |name: &str, script: &str| {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fpcalc = Fpcalc {
            path,
            version: Some((1, 6, 0)),
            args: args_for(Some((1, 6, 0))),
        };
        fpcalc.fingerprint_uncached(&clip)
    };
    assert_eq!(answer("endless", "exec cat /dev/zero"), None);
    let long = answer(
        "long",
        "printf '{\"duration\": 6, \"fingerprint\": \"'; head -c 300000 /dev/zero | tr '\\0' A; echo '\"}'",
    );
    assert_eq!(long.unwrap().fingerprint.len(), 300_000);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The lookup as AcoustID receives it: a gzip form, answered by fingerprint.
#[tokio::test]
async fn the_lookup_posts_a_gzip_form_and_reads_the_answer() {
    use std::io::Read;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map(|v| v.trim().parse().unwrap())
                    .unwrap();
                if buf.len() >= end + 4 + len {
                    assert!(head.starts_with("post /api.acoustid.org/v2/lookup"));
                    assert!(head.contains("content-encoding: gzip"));
                    let mut form = String::new();
                    flate2::read::GzDecoder::new(&buf[end + 4..end + 4 + len]).read_to_string(&mut form).unwrap();
                    break form;
                }
            }
        }
        .pipe(|form| async move {
            let body = r#"{"status":"ok","fingerprints":[{"index":"0","results":[{"id":"a","score":0.9,"recordings":[{"id":"r1"},{"id":"r1"}]},{"id":"b","score":0.2,"recordings":[{"id":"r2"}]}]}]}"#;
            let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            sock.write_all(reply.as_bytes()).await.unwrap();
            form
        })
        .await
    });
    let client = AcoustIdClient {
        client: crate::http::build(Duration::from_secs(10)),
        upstreams: Upstreams::mock(&format!("http://{addr}")),
    };
    let ids = [
        None,
        Some(AcoustId {
            duration: 6.07,
            fingerprint: "AQAD".into(),
        }),
    ];
    let out = client.lookup(&ids, 0.5).await;
    assert_eq!(out, vec![None, Some(vec!["r1".to_string()])]);
    let form = server.await.unwrap();
    assert_eq!(
        form,
        "client=QANd68ji1L&format=json&meta=recordingids&batch=1&duration.0=6&fingerprint.0=AQAD"
    );
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl<T> Pipe for T {}
