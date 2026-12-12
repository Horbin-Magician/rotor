use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Instant,
};

struct PendingRequest {
    body: serde_json::Value,
    response: mpsc::SyncSender<(&'static str, &'static str)>,
}

struct FixtureServer {
    url: String,
    requests: mpsc::Receiver<PendingRequest>,
    worker: thread::JoinHandle<()>,
}

impl FixtureServer {
    fn start(count: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (sender, requests) = mpsc::sync_channel(count);
        let worker = thread::spawn(move || {
            let mut handlers = Vec::new();
            for _ in 0..count {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut connection = loop {
                    match listener.accept() {
                        Ok((connection, _)) => break connection,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("accepting fixture request: {error}"),
                    }
                };
                // Windows sockets can inherit nonblocking mode from accept.
                connection.set_nonblocking(false).unwrap();
                connection
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                connection
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let sender = sender.clone();
                handlers.push(thread::spawn(move || {
                    let mut reader = BufReader::new(&connection);
                    let mut length = None;
                    for line in reader.by_ref().lines() {
                        let line = line.unwrap();
                        if line.is_empty() { break; }
                        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                            length = Some(value.parse::<usize>().unwrap());
                        }
                    }
                    let length = length.unwrap();
                    assert!(length <= 8192);
                    let mut bytes = vec![0; length];
                    reader.read_exact(&mut bytes).unwrap();
                    let body = serde_json::from_slice(&bytes).unwrap();
                    let (response, receive) = mpsc::sync_channel(1);
                    sender.send(PendingRequest { body, response }).unwrap();
                    let (status, body) = receive.recv_timeout(Duration::from_secs(5)).unwrap();
                    let body = if status == "200 OK" {
                        let delta = serde_json::json!({"choices": [{"delta": {"content": body}}]});
                        format!("data: {delta}\n\ndata: [DONE]\n\n")
                    } else {
                        body.to_owned()
                    };
                    // A cancelled HTTP request is allowed to close its socket.
                    let _ = write!(connection, "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }));
            }
            for handler in handlers {
                handler.join().unwrap();
            }
        });
        Self {
            url,
            requests,
            worker,
        }
    }

    fn start_request(
        &self,
        services: &Services,
        events: &Receiver<RuntimeEvent>,
        text: &str,
    ) -> (OperationId, PendingRequest) {
        let id = services.translate(text.into()).unwrap();
        assert!(matches!(receive(services, events),
            RuntimeEvent::Translation { id: actual, event: TranslateStreamEvent::Started { text: input, .. } }
            if actual == id && input == text
        ));
        let request = self.requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(request.body["messages"][1]["content"], text);
        (id, request)
    }
}

fn isolated_services(url: &str) -> (tempfile::TempDir, Services, Receiver<RuntimeEvent>) {
    let directory = tempfile::tempdir().unwrap();
    let mut config = ConfigService::load_from(directory.path()).unwrap();
    config
        .set_many([
            ("translator_engine".into(), "ai".into()),
            ("ai_provider".into(), "custom".into()),
            ("ai_custom_base_url".into(), url.into()),
            ("ai_custom_model".into(), "fixture".into()),
        ])
        .unwrap();
    let (services, events) = Services::new(
        Arc::new(Mutex::new(config)),
        None,
        ServiceOptions { index_files: false },
    )
    .unwrap();
    (directory, services, events)
}

fn receive(services: &Services, events: &Receiver<RuntimeEvent>) -> RuntimeEvent {
    services.runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
    })
}

#[test]
fn superseding_and_cancelling_http_requests_preserves_the_newest_identity() {
    let server = FixtureServer::start(3);
    let (_directory, services, events) = isolated_services(&server.url);
    let (old, first) = server.start_request(&services, &events, "older");
    let (new, second) = server.start_request(&services, &events, "hello world");
    assert_ne!(old, new);
    services.cancel_translation_request(old);
    first.response.send(("200 OK", "obsolete")).unwrap();
    second.response.send(("200 OK", "最新结果")).unwrap();
    assert!(matches!(receive(&services, &events),
        RuntimeEvent::Translation { id, event: TranslateStreamEvent::Delta { content } }
        if id == new && content == "最新结果"
    ));
    match receive(&services, &events) {
        RuntimeEvent::TranslationFinished { id, result } => {
            assert_eq!(id, new);
            assert_eq!(result.unwrap().translated, "最新结果");
        }
        _ => panic!("expected the newest completed translation"),
    }
    let (cancelled, third) = server.start_request(&services, &events, "cancelled");
    services.cancel_translation_request(cancelled);
    third
        .response
        .send(("200 OK", "must not be delivered"))
        .unwrap();
    server.worker.join().unwrap();
    assert!(services
        .runtime()
        .block_on(async { tokio::time::timeout(Duration::from_millis(200), events.recv()).await })
        .is_err());
}

#[test]
fn http_failure_is_delivered_as_error_with_the_active_request_id() {
    let server = FixtureServer::start(1);
    let (_directory, services, events) = isolated_services(&server.url);
    let (expected, request) = server.start_request(&services, &events, "failure");
    request
        .response
        .send(("503 Service Unavailable", r#"{"error":"fixture only"}"#))
        .unwrap();
    match receive(&services, &events) {
        RuntimeEvent::TranslationFinished { id, result } => {
            assert_eq!(id, expected);
            assert!(result.unwrap_err().contains("503"));
        }
        _ => panic!("expected an identified translation failure"),
    }
    server.worker.join().unwrap();
}
