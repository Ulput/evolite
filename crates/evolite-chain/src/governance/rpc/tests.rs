use super::*;
use evolite_api::Password;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

fn basic() -> ProposalRpcAuth {
    ProposalRpcAuth::Basic {
        username: Password::new("mock-user".into()),
        password: Password::new("mock-pass".into()),
    }
}

fn object() -> GovernanceObject {
    GovernanceObject {
        parent_hash: [0; 32],
        revision: 1,
        time: 100,
        collateral_hash: std::array::from_fn(|i| i as u8),
        data: b"{}".to_vec(),
        kind: evolite_gov::ObjectKind::Proposal,
        outpoint: dashcore::OutPoint::null(),
        signature: Vec::new(),
    }
}

fn mock(
    count: usize,
    respond: impl FnMut(usize, Value) -> (u16, Value) + Send + 'static,
) -> (Client, std::thread::JoinHandle<()>) {
    mock_checked(count, respond, false)
}

fn incoming(listener: &TcpListener, timeout: Duration) -> Option<std::net::TcpStream> {
    let start = std::time::Instant::now();
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false).unwrap();
                return Some(socket);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if start.elapsed() >= timeout {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => panic!("mock listener failed"),
        }
    }
}

fn mock_checked(
    count: usize,
    mut respond: impl FnMut(usize, Value) -> (u16, Value) + Send + 'static,
    check_extra: bool,
) -> (Client, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let client = Client::new(&host, basic(), None).unwrap();
    let task = std::thread::spawn(move || {
        for index in 0..count {
            let mut socket = incoming(&listener, Duration::from_secs(5)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut length = None;
            let mut authorized = false;
            for line in reader.by_ref().lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                let line = line.to_ascii_lowercase();
                if let Some(size) = line.strip_prefix("content-length: ") {
                    length = Some(size.parse::<usize>().unwrap());
                }
                authorized |= line.starts_with("authorization: basic ");
            }
            assert!(authorized);
            let mut body = vec![0; length.unwrap()];
            reader.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            let id = request["id"].clone();
            let (status, mut reply) = respond(index, request);
            if reply.get("error").is_some() && reply.get("result").is_none() {
                reply["result"] = Value::Null;
            }
            if reply.get("id").is_none() {
                reply["id"] = id;
            }
            let body = reply.to_string();
            let _ = write!(
                socket,
                "HTTP/1.1 {status} Mock\r\nLocation: /wrong\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        if check_extra {
            assert!(incoming(&listener, Duration::from_millis(250)).is_none());
        }
    });
    (client, task)
}

fn network() -> Value {
    json!({"result":{"version":240005, "protocolversion":70242}, "error":null})
}

fn blockchain() -> Value {
    json!({"result":{"chain":"test","blocks":12,"headers":12,"initialblockdownload":false},"error":null})
}

#[cfg(windows)]
#[test]
fn windows_rpc_cookie_requires_an_absolute_drive_path_before_io() {
    for local in [r"C:\Users\x\.cookie", "c:/x/.cookie"] {
        assert_eq!(validate_cookie_path(Path::new(local)), Ok(()));
    }
    for (case, raw) in [
        r"\/server/share/.cookie",
        r"/\server/share/.cookie",
        r"C:x\.cookie",
        r"\x\.cookie",
        r"\\server\share\.cookie",
        "//server/share/.cookie",
        r"\\?\C:\x\.cookie",
        r"\\?\UNC\server\share\.cookie",
        r"\\.\C:\x\.cookie",
        r"C:\x\other.txt",
        r"C:\x\.cookie\",
        r"C:\x\.cookie\.",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            validate_cookie_path(Path::new(raw)),
            Err(Error::AuthFailed),
            "unexpectedly accepted case {case}"
        );
    }
}

#[test]
fn rejects_ambiguous_or_insecure_endpoints_before_any_io() {
    for url in [
        "http://host.example",
        "http://127.0.0.1@host.example",
        "127.0.0.1:0",
        "file:///missing",
        "https://host.example/path",
        "https://host.example/?credential",
        "https://host.example/#secret",
        "https://host.example\\@localhost",
        "http://user:pass@localhost",
        "http://127.0.0.1\nsomething",
        "http://127.0.0.1.example",
    ] {
        assert!(Client::new(url, basic(), Some(url)).is_err());
    }
    let host = "https://host.example";
    assert!(matches!(
        Client::new(host, basic(), None),
        Err(Error::ConsentRequired)
    ));
    let remote = Client::new(host, basic(), Some(host)).unwrap();
    assert_eq!(
        remote.same_endpoint("https://host.example:2443", Some(host)),
        Err(Error::ConsentRequired)
    );
    assert!(matches!(
        Client::new("https://other.example", basic(), Some(host)),
        Err(Error::ConsentRequired)
    ));
    let cookie = ProposalRpcAuth::Cookie {
        path: Password::new(
            std::env::temp_dir()
                .join(".cookie")
                .to_string_lossy()
                .into_owned(),
        ),
    };
    assert!(matches!(
        Client::new(host, cookie, Some(host)),
        Err(Error::ConsentRequired)
    ));
    assert!(Client::new("[::1]:19998", basic(), None).is_ok());
    assert!(Client::new("127.255.0.1:19998", basic(), None).is_ok());
    for host in [
        "localhost:19998",
        "127.1",
        "2130706433",
        "0x7f000001",
        "[::ffff:127.0.0.1]",
    ] {
        assert!(matches!(
            Client::new(host, basic(), Some(host)),
            Err(Error::ConsentRequired)
        ));
    }
    let client = Client::new("127.0.0.1:19998", basic(), None).unwrap();
    assert_eq!(client.host(), "http://127.0.0.1:19998");
    let header = authorization(&basic()).unwrap();
    assert!(header.is_sensitive());
    assert!(!format!("{header:?}").contains("Basic"));
}

#[tokio::test]
async fn timeout_does_not_repeat_the_request() {
    let (client, task) = mock_checked(
        1,
        |_, _| {
            std::thread::sleep(Duration::from_millis(250));
            (200, network())
        },
        true,
    );
    let result = client
        .call_with_timeout::<NetworkInfo>("getnetworkinfo", json!([]), Duration::from_millis(75))
        .await;
    assert!(matches!(result, Err(Error::Timeout)));
    task.join().unwrap();
}

#[tokio::test]
async fn cancellation_while_waiting_for_the_first_reply_prevents_the_next_request() {
    for unauthorized in [false, true] {
        let (seen, first_request) = tokio::sync::oneshot::channel();
        let mut seen = Some(seen);
        let (release, wait) = std::sync::mpsc::channel();
        let (mut client, server) = mock_checked(
            1,
            move |_, request| {
                assert_eq!(request["method"], "getnetworkinfo");
                seen.take().unwrap().send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                if unauthorized {
                    (401, json!({}))
                } else {
                    (200, network())
                }
            },
            true,
        );
        let dir = crate::governance::store::tests::Sandbox::new();
        if unauthorized {
            let path = dir.path().join(".cookie");
            std::fs::write(&path, format!("__cookie__:{}", "7".repeat(64))).unwrap();
            client.auth = Arc::new(ProposalRpcAuth::Cookie {
                path: Password::new(path.to_string_lossy().into_owned()),
            });
        }
        let auth = Arc::downgrade(&client.auth);
        let check = tokio::spawn(async move { client.check(12).await });
        tokio::time::timeout(Duration::from_secs(3), first_request)
            .await
            .unwrap()
            .unwrap();
        check.abort();
        assert!(check.await.unwrap_err().is_cancelled());
        assert!(auth.upgrade().is_none());
        release.send(()).unwrap();
        server.join().unwrap();
    }
}

#[tokio::test]
async fn read_check_has_no_submit_and_send_binds_the_original_object() {
    let (client, task) = mock(3, |index, request| {
        assert_eq!(request["jsonrpc"], "1.0");
        match index {
            0 => {
                assert_eq!(request["method"], "getnetworkinfo");
                (200, network())
            }
            1 => {
                assert_eq!(request["method"], "getblockchaininfo");
                (200, blockchain())
            }
            _ => {
                let object = object();
                assert_eq!(request["method"], "gobject");
                assert!(
                    request["params"]
                        == json!([
                            "submit",
                            "0",
                            1,
                            100,
                            "7b7d",
                            display_hash(object.collateral_hash)
                        ])
                );
                (
                    200,
                    json!({"result":display_hash(object.hash()),"error":null}),
                )
            }
        }
    });
    assert_eq!(client.check(12).await, Ok(()));
    assert_eq!(client.submit(&object()).await, Ok(()));
    task.join().unwrap();
}

#[tokio::test]
async fn rejects_incompatible_nodes_and_chains() {
    for (field, value, error) in [
        ("chain", json!("main"), Error::WrongNetwork),
        ("initialblockdownload", json!(true), Error::NotSynced),
        ("headers", json!(13), Error::NotSynced),
        ("blocks", json!("12"), Error::BadResponse),
    ] {
        let (client, task) = mock(2, move |index, _| {
            if index == 0 {
                return (200, network());
            }
            let mut result = blockchain();
            result["result"][field] = value.clone();
            (200, result)
        });
        assert_eq!(client.check(12).await, Err(error));
        task.join().unwrap();
    }
    let (client, task) = mock(1, |_, _| {
        (
            200,
            json!({"result":{"version":230000,"protocolversion":70242},"error":null}),
        )
    });
    assert_eq!(client.check(12).await, Err(Error::Unsupported));
    task.join().unwrap();
}

#[tokio::test]
async fn errors_and_response_substitution_are_not_acceptance() {
    for (status, body, expected) in [
        (
            200,
            json!({"result":"other","error":null}),
            Error::BadResponse,
        ),
        (
            200,
            json!({"result":display_hash(object().hash()),"id":"wrong"}),
            Error::BadResponse,
        ),
        (
            500,
            json!({"error":{"code":-32603,"message":"Can't find collateral tx"}}),
            Error::CollateralNotFound,
        ),
        (
            500,
            json!({"error":{"code":-10,"message":"wait"}}),
            Error::NotSynced,
        ),
        (
            500,
            json!({"error":{"code":-8,"message":"Invalid proposal data"}}),
            Error::Rejected,
        ),
        (
            404,
            json!({"error":{"code":-32601,"message":"method"}}),
            Error::Unsupported,
        ),
        (401, json!({}), Error::AuthFailed),
        (403, json!({}), Error::AuthFailed),
        (302, json!({}), Error::BadResponse),
        (
            200,
            json!({"result":"x".repeat(RESPONSE_LIMIT as usize)}),
            Error::BadResponse,
        ),
    ] {
        let (client, task) = mock(1, move |_, _| (status, body.clone()));
        assert_eq!(client.submit(&object()).await, Err(expected));
        task.join().unwrap();
    }
    for invalid in [
        r#"{"id":"ok","id":"ok","result":"x","error":null}"#,
        r#"{"id":"ok","result":"x","error":{"code":-10,"message":"wait"}}"#,
        r#"{"id":"ok","result":null,"error":null}"#,
        r#"{"id":"ok","result":"x"}"#,
        r#"{"id":"ok","error":{"code":-10,"message":"wait"}}"#,
        "not-json",
    ] {
        assert_eq!(
            decode::<String>(invalid.as_bytes(), "ok", 200),
            Err(Error::BadResponse)
        );
    }
}

#[tokio::test]
async fn refreshes_rotated_cookie_once_after_unauthorized() {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).unwrap();
    let dir = std::env::temp_dir().join(evolite_common::hex(&nonce));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join(".cookie");
    std::fs::write(&path, format!("__cookie__:{}", "1".repeat(64))).unwrap();
    let copy = path.clone();
    let (mut client, task) = mock(3, move |index, _| match index {
        0 => {
            std::fs::write(&copy, format!("__cookie__:{}", "2".repeat(64))).unwrap();
            (401, json!({}))
        }
        1 => (200, network()),
        _ => (200, blockchain()),
    });
    client.auth = Arc::new(ProposalRpcAuth::Cookie {
        path: Password::new(path.to_string_lossy().into_owned()),
    });
    assert_eq!(client.check(12).await, Ok(()));
    task.join().unwrap();
    std::fs::write(&path, "other-format").unwrap();
    assert!(read_cookie(&path).is_err());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
