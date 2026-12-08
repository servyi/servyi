//! The LLM client against a local endpoint: what goes over the wire, and
//! what comes back off a stream.
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use servyi_runtime::llm::{request, Chat, ChatConfig, Llm};

/// How the mock endpoint answers one request.
#[derive(Clone)]
enum Reply {
    /// A stream, server-sent events.
    Stream(String),
    /// An error status with a JSON body.
    Error(&'static str, &'static str),
    /// A stream's headers, then silence for this long, then a close.
    Silent(Duration),
}

const OK: &str = "HTTP/1.1 200 OK";
const RATE_LIMITED: &str = "HTTP/1.1 429 Too Many Requests";
const SERVER_ERROR: &str = "HTTP/1.1 500 Internal Server Error";
const SSE_HEADERS: &str = "Content-Type: text/event-stream\r\nConnection: close\r\n\r\n";
const JSON_HEADERS: &str = "Content-Type: application/json\r\nConnection: close\r\n\r\n";
const AFTER_ALL_RETRIES: &str = "after all retries";
const KEY: &str = "the-key";
const KEY_FILE: &str = "the-key";
/// How long the mock waits for the rest of a request.
const REQUEST_SILENCE: Duration = Duration::from_millis(300);

/// One piece of content, as the provider streams it.
fn piece(content: &str) -> String {
    format!("data: {{\"choices\":[{{\"delta\":{{\"content\":{content}}}}}]}}\n\n")
}

/// The last chunk of a whole stream, then the end marker.
const STREAM_END: &str =
    "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

/// A whole reply, in the pieces a provider sends it in, with a comment
/// line in between.
fn hello_stream() -> String {
    piece("\"  Hel\"") + "\n: keep-alive\n\n" + piece("\"lo \"").as_str() + STREAM_END
}

/// Everything one request says, headers and body.
fn read_request(socket: &mut TcpStream) -> String {
    socket
        .set_read_timeout(Some(REQUEST_SILENCE))
        .expect("a read timeout");
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        match socket.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(_) => break, // the request leaves a gap: nothing more is coming
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A file that holds a key, and its `file:` URL. The directory has to outlive
/// the client that reads it.
struct KeyFile {
    _dir: tempfile::TempDir,
    url: String,
}

impl KeyFile {
    fn new(key: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let file = dir.path().join(KEY_FILE);
        // padded, as a key file on disk may be
        std::fs::write(&file, format!(" {key}\n")).expect("the key file is written");
        let url = url::Url::from_file_path(&file)
            .expect("a path is a file URL")
            .to_string();
        Self { _dir: dir, url }
    }
}

/// A mock endpoint on a local port. It answers the `replies` in order and
/// returns, when joined, what it was asked.
fn endpoint(
    replies: Vec<Reply>,
    tune: impl FnOnce(&mut ChatConfig),
) -> (Chat, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("the address").port();
    let server = thread::spawn(move || {
        let mut answered = Vec::new();
        for reply in replies {
            let (socket, _) = listener.accept().expect("a request");
            // every connection on a thread of its own: a request sent again
            // while another is still being answered must not queue behind it
            answered.push(thread::spawn(move || {
                let mut socket = socket;
                let asked = read_request(&mut socket);
                let answer = match reply {
                    Reply::Stream(body) => format!("{OK}\r\n{SSE_HEADERS}{body}"),
                    Reply::Error(status, body) => format!("{status}\r\n{JSON_HEADERS}{body}"),
                    Reply::Silent(silent) => {
                        let _ = socket.write_all(format!("{OK}\r\n{SSE_HEADERS}").as_bytes());
                        thread::sleep(silent);
                        String::new()
                    }
                };
                let _ = socket.write_all(answer.as_bytes());
                let _ = socket.shutdown(Shutdown::Both);
                asked
            }));
        }
        // what was asked, in the order it came
        answered
            .into_iter()
            .map(|answer| answer.join().expect("the answer is complete"))
            .collect::<Vec<String>>()
    });
    let key = KeyFile::new(KEY);
    let mut config = ChatConfig::new(&format!("http://127.0.0.1:{port}/v1"), "the-model")
        .with_key_file(&key.url);
    config.retry_pause = Duration::from_millis(1);
    config.rate_limit_backoff = Duration::from_millis(1);
    config.rate_limit_max = Duration::from_millis(2);
    config.stream_timeout = Duration::from_secs(5);
    tune(&mut config);
    let chat = Chat::new(config).expect("a client");
    (chat, server)
}

/// The JSON body of a request.
fn body(request: &str) -> serde_json::Value {
    let start = request
        .bytes()
        .position(|b| b == b'{')
        .expect("a JSON body");
    serde_json::from_str(&request[start..]).expect("the body is JSON")
}

#[test]
fn a_reply_is_read_off_the_stream() {
    let (chat, server) = endpoint(vec![Reply::Stream(hello_stream())], |_| {});
    // trimmed: the leading space of the first piece and the trailing one are gone
    assert_eq!(chat.ask("the question").expect("a reply"), "Hello");

    let asked = server.join().expect("the server ends");
    assert_eq!(asked.len(), 1);
    let request = &asked[0];
    assert!(request.contains("POST /v1/chat/completions"), "{request}");
    assert!(
        request.contains("Authorization: Bearer the-key"),
        "{request}"
    );
    let body = body(request);
    assert_eq!(body["model"], "the-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][0]["content"], "the question");
}

#[test]
fn a_rate_limited_request_is_asked_again_after_a_pause() {
    let (chat, server) = endpoint(
        vec![
            Reply::Error(
                RATE_LIMITED,
                "{\"error\":{\"code\":\"1302\",\"message\":\"rate limit reached\"}}",
            ),
            Reply::Stream(piece("\"second try\"")),
        ],
        |_| {},
    );
    assert_eq!(chat.ask("q").expect("a reply"), "second try");
    assert_eq!(server.join().expect("the server ends").len(), 2);
}

#[test]
fn a_failed_request_is_asked_again() {
    let (chat, server) = endpoint(
        vec![
            Reply::Error(SERVER_ERROR, "{\"error\":\"boom\"}"),
            Reply::Stream(piece("\"after the failure\"")),
        ],
        |_| {},
    );
    assert_eq!(chat.ask("q").expect("a reply"), "after the failure");
    assert_eq!(server.join().expect("the server ends").len(), 2);
}

#[test]
fn a_request_that_keeps_failing_is_given_up_after_its_retries() {
    const REQUESTS: usize = 6;
    let failure = Reply::Error(SERVER_ERROR, "{\"error\":\"boom\"}");
    let (chat, server) = endpoint(vec![failure; REQUESTS], |_| {});
    let err = chat.ask("q").expect_err("the endpoint keeps failing");
    assert!(err.contains(AFTER_ALL_RETRIES), "{err}");
    assert_eq!(server.join().expect("the server ends").len(), REQUESTS);
}

#[test]
fn a_stream_that_ends_before_its_marker_keeps_what_arrived() {
    let (chat, server) = endpoint(vec![Reply::Stream(piece("\"all there\""))], |_| {});
    assert_eq!(chat.ask("q").expect("a reply"), "all there");
    let _asked = server.join().expect("the server ends");
}

#[test]
fn a_stream_that_stays_silent_is_asked_again() {
    let silence = Duration::from_millis(900);
    let (chat, server) = endpoint(
        vec![
            Reply::Silent(silence),
            Reply::Stream(piece("\"second stream\"")),
        ],
        |config| config.stream_timeout = Duration::from_millis(50),
    );
    assert_eq!(chat.ask("q").expect("a reply"), "second stream");
    assert_eq!(server.join().expect("the server ends").len(), 2);
}

#[test]
fn a_reply_cut_short_at_the_length_limit_is_returned() {
    let cut = "data: {\"choices\":[{\"delta\":{\"content\":\"partial an\"},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n";
    let (chat, server) = endpoint(vec![Reply::Stream(cut.to_string())], |_| {});
    assert_eq!(chat.ask("q").expect("a reply"), "partial an");
    let _asked = server.join().expect("the server ends");
}

#[test]
fn the_request_is_the_context_then_the_prompt() {
    assert_eq!(request("", "the prompt"), "the prompt");
    assert_eq!(
        request("the context", "the prompt"),
        "the context\n\nthe prompt"
    );
}

#[test]
fn the_client_talks_to_an_llm_service_and_holds_no_key() {
    use servyi_llm_service::mock::{Provider, Reply};
    use servyi_llm_service::{serve, Config, ProviderConfig, Service};

    const PROVIDER_PATH: &str = "/v4";
    const REAL_KEY: &str = "the-real-key";
    const OK: u16 = 200;

    // the real LLM's stand-in, behind the service that holds the key
    let provider = Provider::new(PROVIDER_PATH, vec![Reply::AtOnce(OK, hello_stream())]);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port");
    let service = format!("http://{}", listener.local_addr().expect("an address"));
    let held = Arc::new(
        Service::new(Config::One(ProviderConfig {
            provider: "test".to_string(),
            url: provider.base().to_string(),
            keys: vec![REAL_KEY.to_string()],
        }))
        .expect("the service is built"),
    );
    let _server = thread::spawn(move || serve(listener, held));

    // no key file: nothing to read, nothing to leak
    let mut config = ChatConfig::new(&service, "the-model");
    config.stream_timeout = Duration::from_secs(5);
    let chat = Chat::new(config).expect("a client without a key");

    assert_eq!(chat.ask("the question").expect("a reply"), "Hello");
    let asked = provider.asked();
    assert_eq!(asked.len(), 1);
    // the provider saw the service's key, not the client's absence of one
    assert_eq!(
        asked[0].authorization.as_deref(),
        Some("Bearer the-real-key")
    );
    assert_eq!(asked[0].path, "/v4/chat/completions");
    assert!(asked[0].body.contains("the question"), "{}", asked[0].body);
}
