//! The mock LLM the tests run against: an OpenAI-compatible
//! `chat/completions` endpoint that answers from a script and records
//! every request it receives. The servyi server's LLM loop is tested
//! against the real wire — the same SSE stream, the same one-message
//! request — with no key anywhere: the mock is the service's stand-in,
//! and what it records is what the server asked.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use serde::Serialize;

/// The status line of a healthy answer.
const OK: &str = "HTTP/1.1 200 OK";
/// The status line of a refused ask: the script has no reply left.
const OUT_OF_SCRIPT: &str = "HTTP/1.1 500 Internal Server Error";
/// The headers of a streamed answer, and the end of them.
const SSE_HEADERS: &str = "Content-Type: text/event-stream\r\nConnection: close\r\n\r\n";
/// The headers of a JSON answer, and the end of them.
const JSON_HEADERS: &str = "Content-Type: application/json\r\nConnection: close\r\n\r\n";
/// How long the mock waits for the rest of a request: everything sent
/// in one burst arrives in the first read; a gap is the end.
const REQUEST_SILENCE: Duration = Duration::from_millis(300);
/// The exit code of a failed run.
const EXIT_FAILURE: i32 = 1;
/// How many bytes one read of a request asks the socket for.
const READ_CHUNK: usize = 4096;
/// The buffer one read fills, empty to begin with.
const EMPTY_CHUNK: [u8; READ_CHUNK] = [0; READ_CHUNK];
/// The body's first brace: where the JSON of an ask begins.
const BODY_OPENS: u8 = b'{';
/// The word the last chunk's finish reason carries.
const FINISH_STOP: &str = "stop";
/// The end marker of a whole stream.
const SSE_DONE: &str = "[DONE]";
/// What the out-of-script refusal says.
const OUT_OF_SCRIPT_WORDS: &str = "the script ran out of replies";

/// The mock LLM: an endpoint answered from a script, every request
/// recorded.
#[derive(Parser)]
#[command(
    name = "mock-llm",
    about = "A scripted, recording chat/completions endpoint"
)]
struct Arguments {
    /// The port the endpoint listens on.
    #[arg(long)]
    port: u16,
    /// A reply, in the order the asks come; one per ask.
    #[arg(long = "reply")]
    replies: Vec<String>,
    /// The file every request's JSON body is appended to, one per
    /// line — the record of what the server asked.
    #[arg(long)]
    record: PathBuf,
}

fn main() {
    let arguments = Arguments::parse();
    if let Err(failed) = serve(arguments) {
        eprintln!("{failed}");
        std::process::exit(EXIT_FAILURE);
    }
}

/// Answer every ask in arrival order: record what was asked, answer
/// the next scripted reply, and stop when the listener does.
fn serve(arguments: Arguments) -> Result<(), String> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, arguments.port))
        .map_err(|e| format!("the endpoint could not be bound: {e}"))?;
    for (which, stream) in listener.incoming().enumerate() {
        let mut stream = stream.map_err(|e| format!("the accept failed: {e}"))?;
        let asked = read_request(&mut stream);
        record(&arguments.record, &asked)?;
        let answer = match arguments.replies.get(which) {
            Some(reply) => format!("{OK}\r\n{SSE_HEADERS}{}", stream_of(reply)),
            None => format!(
                "{OUT_OF_SCRIPT}\r\n{JSON_HEADERS}{}",
                serde_json::to_string(&Refusal {
                    error: OUT_OF_SCRIPT_WORDS
                })
                .expect("the refusal is JSON")
            ),
        };
        stream
            .write_all(answer.as_bytes())
            .map_err(|e| format!("the answer could not be written: {e}"))?;
        let _ = stream.shutdown(Shutdown::Both);
    }
    Ok(())
}

/// Everything one request says, read until a quiet gap: the client
/// sends headers and body in one burst, and a pause is the end of it.
fn read_request(socket: &mut TcpStream) -> String {
    socket
        .set_read_timeout(Some(REQUEST_SILENCE))
        .expect("a read timeout");
    let mut bytes = Vec::new();
    let mut buffer = EMPTY_CHUNK;
    loop {
        match socket.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(_) => break, // the request leaves a gap: nothing more is coming
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Append one request's JSON body to the record, one per line: from
/// the body's first brace, parsed to be sure it is whole.
fn record(path: &std::path::Path, request: &str) -> Result<(), String> {
    let start = request
        .bytes()
        .position(|b| b == BODY_OPENS)
        .ok_or_else(|| format!("no JSON body in the ask: {request}"))?;
    let body = &request[start..];
    let _parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("the body is not JSON: {e}"))?;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|e| format!("the record could not be opened: {e}"))?;
    writeln!(file, "{body}").map_err(|e| format!("the record could not be written: {e}"))
}

/// One reply as the endpoint streams it: the content in one piece,
/// then the last chunk and the end marker — the frames built as the
/// JSON they are, never as hand-written strings.
fn stream_of(reply: &str) -> String {
    let content = serde_json::to_string(&Chunk::content(reply)).expect("the frame is JSON");
    let finish = serde_json::to_string(&Chunk::finish()).expect("the frame is JSON");
    format!("data: {content}\n\ndata: {finish}\n\ndata: {SSE_DONE}\n\n")
}

/// One streamed chunk, as the endpoint's JSON.
#[derive(Serialize)]
struct Chunk {
    choices: [Choice; CHOICES_PER_CHUNK],
}

/// How many choices one chunk carries: one, as the endpoint's own
/// frames do.
const CHOICES_PER_CHUNK: usize = 1;

/// One choice of a chunk.
#[derive(Serialize)]
struct Choice {
    delta: Delta,
    #[serde(skip_serializing_if = "Option::is_none")]
    finish_reason: Option<&'static str>,
}

/// What a choice carries: the content, or nothing at the end.
#[derive(Serialize)]
struct Delta {
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

/// The refusal's body, as the endpoint's JSON.
#[derive(Serialize)]
struct Refusal {
    error: &'static str,
}

impl Chunk {
    /// The chunk that carries one piece of content.
    fn content(reply: &str) -> Self {
        Chunk {
            choices: [Choice {
                delta: Delta {
                    content: Some(reply.to_string()),
                },
                finish_reason: None,
            }],
        }
    }

    /// The last chunk of a whole stream.
    fn finish() -> Self {
        Chunk {
            choices: [Choice {
                delta: Delta { content: None },
                finish_reason: Some(FINISH_STOP),
            }],
        }
    }
}
