//! The LLM client against the LLM service: what reaches the provider, and
//! what comes back off a stream.
//!
//! Every test here goes through the real service (`servyi-llm-service`),
//! started in front of a provider that answers from a script. The client is
//! given the service's address and nothing else: it holds no key. What the
//! provider sees is the service's key — never an authorization of the
//! client's, for it has none to send.
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use servyi_llm_service::{serve, Config, ProviderConfig, Service};
use servyi_runtime::llm::{request, Chat, ChatConfig, Llm};

/// How the mock provider answers one request.
#[derive(Clone)]
enum Reply {
    /// A stream, server-sent events.
    Stream(String),
    /// An error status with a JSON body.
    Error(&'static str, &'static str),
    /// A stream's headers, then silence for this long, then a close.
    Silent(Duration),
    /// A stream's body written in pieces, with a pause between each: the
    /// events arrive broken in the middle, as a TCP stream breaks them.
    Dribbled(Vec<String>, Duration),
}

const OK: &str = "HTTP/1.1 200 OK";
const RATE_LIMITED: &str = "HTTP/1.1 429 Too Many Requests";
const SERVER_ERROR: &str = "HTTP/1.1 500 Internal Server Error";
const SSE_HEADERS: &str = "Content-Type: text/event-stream\r\nConnection: close\r\n\r\n";
const JSON_HEADERS: &str = "Content-Type: application/json\r\nConnection: close\r\n\r\n";
const AFTER_ALL_RETRIES: &str = "after all retries";
/// The one key the service is started with: the provider sees it, the client
/// never has it.
const SERVICE_KEY: &str = "the-service-s-key";
const SERVICE_PROVIDER: &str = "test";
/// Where the scripted provider's endpoints sit, under its address.
const PROVIDER_PATH: &str = "/v1";
/// How long the mock waits for the rest of a request.
const REQUEST_SILENCE: Duration = Duration::from_millis(300);
/// How long the provider waits for a request that may not come: a client that
/// gave up must not leave it — and the test with it — waiting for ever.
const NO_REQUEST: Duration = Duration::from_secs(5);
/// How often the provider looks for a connection while it waits.
const LOOK_AGAIN: Duration = Duration::from_millis(5);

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

/// The next connection on `listener`, blocking again. `Ok(None)` when none
/// came for [`NO_REQUEST`]; the listener's own failure is the error.
fn next_connection(listener: &TcpListener) -> std::io::Result<Option<TcpStream>> {
    let give_up_at = Instant::now() + NO_REQUEST;
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                // a connection taken from a nonblocking listener is nonblocking too
                socket.set_nonblocking(false)?;
                return Ok(Some(socket));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= give_up_at {
                    return Ok(None);
                }
                thread::sleep(LOOK_AGAIN);
            }
            Err(e) => return Err(e),
        }
    }
}

/// A client of the LLM service, and the scripted provider the service is
/// started in front of. The provider answers the `replies` in order and
/// returns, when joined, what it was asked.
fn endpoint(
    replies: Vec<Reply>,
    tune: impl FnOnce(&mut ChatConfig),
) -> (Chat, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("the address").port();
    let server = thread::spawn(move || {
        let mut answered = Vec::new();
        listener
            .set_nonblocking(true)
            .expect("a listener that can look without waiting");
        for reply in replies {
            let next = next_connection(&listener).expect("the provider's listener");
            let Some(socket) = next else {
                break;
            };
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
                    Reply::Dribbled(pieces, pause) => {
                        let _ = socket.write_all(format!("{OK}\r\n{SSE_HEADERS}").as_bytes());
                        for piece in pieces {
                            thread::sleep(pause);
                            let _ = socket.write_all(piece.as_bytes());
                        }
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
    // the real service, in front of the scripted provider, holding one key
    let front = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let address = format!("http://{}", front.local_addr().expect("an address"));
    let held = Arc::new(
        Service::new(Config::One(ProviderConfig {
            provider: SERVICE_PROVIDER.to_string(),
            url: format!("http://127.0.0.1:{port}{PROVIDER_PATH}"),
            keys: vec![SERVICE_KEY.to_string()],
        }))
        .expect("the service is built"),
    );
    let _front = thread::spawn(move || serve(front, held));

    // the client gets the service's address, and nothing else
    let mut config = ChatConfig::new(&address, "the-model");
    config.retry_pause = Duration::from_millis(1);
    config.rate_limit_backoff = Duration::from_millis(1);
    config.rate_limit_max = Duration::from_millis(2);
    config.stream_timeout = Duration::from_secs(5);
    tune(&mut config);
    (
        Chat::new(config).expect("the service's address is a URL"),
        server,
    )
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
    // the service's key: the client sent no authorization, for it has none
    let expected = format!("Authorization: Bearer {SERVICE_KEY}");
    assert!(request.contains(&expected), "{request}");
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
fn a_stream_that_stays_silent_is_given_up_when_quiet_outlasts_the_wake_ups() {
    // the shape the default configuration has: the first quiet (2 s here)
    // is longer than the socket's 1 s wake-ups, so only a deadline the
    // wake-ups cannot push back ends this stream
    let (chat, _server) = endpoint(vec![Reply::Silent(Duration::from_secs(8))], |config| {
        config.stream_timeout = Duration::from_millis(500);
        config.max_retries = 0;
    });
    let started = Instant::now();
    let err = chat.ask("q").expect_err("the stream stays silent");
    assert!(err.contains("timeout after 2000ms"), "{err}");
    // not the 8 s the server held the stream open
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_event_the_stream_broke_in_the_middle_of_is_read_whole() {
    // the pieces cut the first data line in the middle: what arrived is
    // held, and the event is completed when the rest of it comes
    const PIECES: [&str; 4] = [
        "data: {\"choices\":[{\"delta\":{\"content\":\"  He",
        "l\"}}]}\n\n: keep-alive\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo \"",
        "}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    ];
    let (chat, server) = endpoint(
        vec![Reply::Dribbled(
            PIECES.iter().map(|piece| piece.to_string()).collect(),
            Duration::from_millis(150),
        )],
        |_| {},
    );
    assert_eq!(chat.ask("q").expect("a reply"), "Hello");
    let _ = server.join().expect("the server ends");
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

    const STAND_IN_PATH: &str = "/v4";
    const ANSWERED: u16 = 200;

    // the real LLM's stand-in, behind the service that holds the key
    let provider = Provider::new(STAND_IN_PATH, vec![Reply::AtOnce(ANSWERED, hello_stream())]);
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let service = format!("http://{}", listener.local_addr().expect("an address"));
    let held = Arc::new(
        Service::new(Config::One(ProviderConfig {
            provider: SERVICE_PROVIDER.to_string(),
            url: provider.base().to_string(),
            keys: vec![SERVICE_KEY.to_string()],
        }))
        .expect("the service is built"),
    );
    let _server = thread::spawn(move || serve(listener, held));

    // the client gets an address: there is no key to give it
    let mut config = ChatConfig::new(&service, "the-model");
    config.stream_timeout = Duration::from_secs(5);
    let chat = Chat::new(config).expect("the service's address is a URL");

    assert_eq!(chat.ask("the question").expect("a reply"), "Hello");
    let asked = provider.asked();
    assert_eq!(asked.len(), 1);
    // the provider saw the service's key, and only that
    let expected = format!("Bearer {SERVICE_KEY}");
    assert_eq!(asked[0].authorization.as_deref(), Some(expected.as_str()));
    assert_eq!(asked[0].path, "/v4/chat/completions");
    assert!(asked[0].body.contains("the question"), "{}", asked[0].body);
}

#[test]
fn a_scheme_less_base_names_http() {
    // issue #41, ruled 2026-12-24: `--llm 0.0.0.0:8787` — a base
    // without a scheme is an http base, `http://` put in front of it,
    // and the client speaks to it: the ask runs, the reply is read
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().expect("the address").port();
    let answerer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("the ask arrives");
        let _asked = read_request(&mut socket);
        let answer = format!("{OK}\r\n{SSE_HEADERS}{}", piece("\"it answered\""));
        let _ = socket.write_all(answer.as_bytes());
        let _ = socket.shutdown(Shutdown::Both);
    });
    let config = ChatConfig::new(&format!("127.0.0.1:{port}"), "the-model");
    let chat = Chat::new(config).expect("the base is an http base");
    let replied = chat.ask("anything").expect("the ask runs");
    assert_eq!(replied, "it answered");
    answerer.join().expect("the answerer is done");
}

#[test]
fn a_localhost_base_is_a_host_not_a_scheme() {
    // measured: the URL library alone takes `localhost:8787` for a
    // URL of the SCHEME `localhost` (no host at all) — construction
    // would pass and the request fail five retries later. The `://`
    // separator is the mark of a scheme the user wrote; without it,
    // `localhost:8787` is the host and port of an http base
    let config = ChatConfig::new("localhost:8787", "the-model");
    let chat = Chat::new(config).expect("the base is an http base");
    let said = format!("{chat:?}");
    assert!(said.contains("scheme: \"http\""), "{said}");
    assert!(said.contains("Domain(\"localhost\")"), "{said}");
    assert!(said.contains("8787"), "{said}");
}

#[test]
fn a_base_of_another_scheme_is_refused_at_the_start() {
    // a scheme the client does not speak is a failed start, not a
    // request that fails five retries later
    let config = ChatConfig::new("ftp://example.invalid", "the-model");
    let refused = Chat::new(config).expect_err("the base is refused");
    assert!(refused.contains("http or https"), "{refused}");
}

#[test]
fn a_garbage_base_is_refused_with_the_form_to_write() {
    // the refusal must say what to write instead of leaving the user
    // to guess
    let config = ChatConfig::new("not a url", "the-model");
    let refused = Chat::new(config).expect_err("the base is refused");
    assert!(refused.contains("http://"), "{refused}");
}
