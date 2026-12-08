//! The LLM a thread asks (`docs/design.md`, 2.2 and 2.9): what the thread
//! waits for, inside `enter_syscall`, between two transitions.
//!
//! [`Chat`] is the client this repository's other tools use (refactor-check):
//! an OpenAI-compatible `chat/completions` endpoint, answered as a stream and
//! asked again when the provider rate-limits or the connection drops. [`Llm`]
//! is what a thread sees, so that a test can answer from a script.
//!
//! The key is never an argument. Either the program is given the `file:` URL
//! of the file that holds it and reads that file itself ([`read_key`]) — or
//! it holds no key at all, because the endpoint it talks to needs none: an
//! LLM service (`servyi-llm-service`) that runs where the key can be read
//! and adds it on the way to the provider.

use std::fmt;
use std::io::{BufRead, BufReader};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

/// What a thread asks, and waits for.
pub trait Llm: Send + Sync {
    /// Ask `text`. The reply, trimmed.
    fn ask(&self, text: &str) -> Result<String, String>;
}

/// How much longer a stream may stay silent before its first content than
/// between two pieces of content.
const FIRST_CONTENT_FACTOR: u32 = 4;
/// How often the reader of a stream wakes up on a quiet socket. It is what
/// lets a dropped stream end its reader.
const SOCKET_WAKEUP: Duration = Duration::from_secs(1);
/// The limit on opening the connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// The widest jitter a pause after a rate limit gains.
const JITTER: Duration = Duration::from_secs(3);
/// For how long a stream may fall silent once it answers.
const STREAM_TIMEOUT_MS: u64 = 3_000;
/// How often a failed request is sent again.
const MAX_RETRIES: u32 = 5;
/// The pause before a request is sent again.
const RETRY_PAUSE_SECS: u64 = 2;
/// The first pause after a rate limit.
const RATE_LIMIT_BACKOFF_SECS: u64 = 5;
/// The largest pause after rate limits.
const RATE_LIMIT_MAX_SECS: u64 = 120;

const HEADER_AUTHORIZATION: &str = "Authorization";
const HEADER_ACCEPT: &str = "Accept";
const MIME_EVENT_STREAM: &str = "text/event-stream";
/// What goes before the key in the authorization header.
const AUTHORIZATION_SCHEME: &str = "Bearer ";
const URL_PATH_SEPARATOR: char = '/';
const CHAT_COMPLETIONS_PATH: &str = "/chat/completions";
const SSE_DATA_PREFIX: &str = "data:";
const SSE_DONE: &str = "[DONE]";
const ROLE_USER: &str = "user";
/// The finish reason of a reply the provider cut short.
const FINISH_LENGTH: &str = "length";
/// How the error reports name themselves.
const CTX_OPEN_FAILED: &str = "the LLM request could not be opened after all retries";
const CTX_NO_CONTENT: &str = "the LLM stream failed with no content after all retries";
const CTX_EXHAUSTED: &str = "the LLM stream did not complete after all retries";
/// What the debug log calls the client and its fields.
const DEBUG_CHAT: &str = "Chat";
const DEBUG_URL: &str = "url";
const DEBUG_KEY_FILE: &str = "key_file";
const DEBUG_MODEL: &str = "model";
/// A request carries one message: the thread's context with the prompt on top.
const MESSAGES_PER_REQUEST: usize = 1;
/// By how much the pause after a rate limit grows.
const BACKOFF_GROWTH_FACTOR: u32 = 2;

/// Where [`Chat`] sends its requests, and how long it waits.
#[derive(Clone, Debug)]
pub struct ChatConfig {
    /// The `file:` URL of the file that holds the API key. `None` when the
    /// endpoint needs no key: an LLM service holds it.
    pub key_file: Option<String>,
    /// The OpenAI-compatible base URL: requests go to `<api_base>/chat/completions`.
    pub api_base: String,
    pub model: String,
    /// How long a stream may fall silent once it has started answering.
    pub stream_timeout: Duration,
    /// How often a request that failed is sent again.
    pub max_retries: u32,
    /// The pause before a request is sent again.
    pub retry_pause: Duration,
    /// The first pause after a rate limit. It doubles, up to `rate_limit_max`.
    pub rate_limit_backoff: Duration,
    /// The largest pause after rate limits.
    pub rate_limit_max: Duration,
}

impl ChatConfig {
    /// An endpoint that needs no key and a model, with the waits
    /// refactor-check uses.
    pub fn new(api_base: &str, model: &str) -> Self {
        Self {
            key_file: None,
            api_base: api_base.to_string(),
            model: model.to_string(),
            stream_timeout: Duration::from_millis(STREAM_TIMEOUT_MS),
            max_retries: MAX_RETRIES,
            retry_pause: Duration::from_secs(RETRY_PAUSE_SECS),
            rate_limit_backoff: Duration::from_secs(RATE_LIMIT_BACKOFF_SECS),
            rate_limit_max: Duration::from_secs(RATE_LIMIT_MAX_SECS),
        }
    }

    /// The same, with the key read from the file the `file:` URL `key_file`
    /// names.
    pub fn with_key_file(mut self, key_file: &str) -> Self {
        self.key_file = Some(key_file.to_string());
        self
    }
}

/// The key in the file a `file:` URL names; and whether an error is the
/// provider refusing to serve a key for now.
pub use servyi_keyfile::{is_rate_limit, read as read_key};

/// A client of one OpenAI-compatible chat endpoint.
pub struct Chat {
    agent: ureq::Agent,
    /// `None` when the endpoint needs no key.
    api_key: Option<String>,
    url: String,
    config: ChatConfig,
}

impl fmt::Debug for Chat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // the key itself is in none of them
        f.debug_struct(DEBUG_CHAT)
            .field(DEBUG_URL, &self.url)
            .field(DEBUG_KEY_FILE, &self.config.key_file)
            .field(DEBUG_MODEL, &self.config.model)
            .finish()
    }
}

/// The request, as the endpoint's JSON.
#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    messages: [Message<'a>; MESSAGES_PER_REQUEST],
    stream: bool,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

/// One chunk of the stream.
#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Deserialize, Default)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
}

/// One event off the wire.
enum Event {
    /// A `data:` payload.
    Data(String),
    /// The stream ended.
    Eof,
    /// The transport failed.
    Error(String),
}

/// The body of a response, read by a thread of its own so that the consumer
/// can time out on a quiet stream. Dropping the stream ends the thread: its
/// next send fails and the connection closes.
struct Stream {
    events: mpsc::Receiver<Event>,
}

impl Stream {
    fn new(response: ureq::Response) -> Self {
        let (send, events) = mpsc::channel();
        let _reader = std::thread::spawn(move || {
            let lines = BufReader::new(response.into_reader()).lines();
            for line in lines {
                let line = match line {
                    Ok(line) => line,
                    Err(e) => match e.kind() {
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                            // the wake-up of a quiet socket
                            if send.send(Event::Data(String::new())).is_err() {
                                break;
                            }
                            continue;
                        }
                        _ => {
                            let _ = send.send(Event::Error(e.to_string()));
                            break;
                        }
                    },
                };
                let Some(payload) = line.trim().strip_prefix(SSE_DATA_PREFIX) else {
                    continue; // a heartbeat, an `event:` or an `id:` line
                };
                let payload = payload.trim();
                if payload == SSE_DONE {
                    break;
                }
                if !payload.is_empty() && send.send(Event::Data(payload.to_string())).is_err() {
                    break;
                }
            }
            let _ = send.send(Event::Eof);
        });
        Self { events }
    }

    /// The next event, or `None` when `timeout` passed without one.
    fn next(&self, timeout: Duration) -> Option<Event> {
        self.events.recv_timeout(timeout).ok()
    }
}

/// How reading one stream ended.
enum Read {
    /// The stream ended or broke, with the content that arrived.
    Content(String, Option<String>),
    /// The provider rate-limited, and nothing had arrived.
    RateLimited,
    /// The stream broke with nothing usable on it.
    Empty(String),
}

impl Chat {
    /// The client of `config`. A key is read here, and only here, from the
    /// file [`ChatConfig::key_file`] names ([`read_key`]).
    pub fn new(config: ChatConfig) -> Result<Self, String> {
        let api_key = match &config.key_file {
            Some(url) => Some(read_key(url)?),
            None => None,
        };
        let base = config.api_base.trim().trim_end_matches(URL_PATH_SEPARATOR);
        let url = format!("{base}{CHAT_COMPLETIONS_PATH}");
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(SOCKET_WAKEUP)
            .build();
        Ok(Self {
            agent,
            api_key,
            url,
            config,
        })
    }

    /// Open the stream of one request.
    fn open(&self, request: &Request<'_>) -> Result<Stream, String> {
        let mut ask = self
            .agent
            .post(&self.url)
            .set(HEADER_ACCEPT, MIME_EVENT_STREAM);
        if let Some(key) = &self.api_key {
            ask = ask.set(
                HEADER_AUTHORIZATION,
                &format!("{AUTHORIZATION_SCHEME}{key}"),
            );
        }
        match ask.send_json(request) {
            Ok(response) => Ok(Stream::new(response)),
            Err(ureq::Error::Status(code, response)) => {
                let body = response.into_string().unwrap_or_default();
                Err(format!("http status {code}: {body}"))
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Wait out a rate limit, and say how long the next one is waited out.
    fn wait_out_rate_limit(&self, backoff: Duration) -> Duration {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let jitter = Duration::from_nanos((nanos % JITTER.as_nanos()) as u64);
        std::thread::sleep(backoff + jitter);
        backoff
            .saturating_mul(BACKOFF_GROWTH_FACTOR)
            .min(self.config.rate_limit_max)
    }

    /// Read one open stream until it ends or breaks.
    fn read(&self, stream: Stream) -> Read {
        let mut content = String::new();
        let mut answering = false;
        let mut finish_reason = None;
        loop {
            let quiet = if answering {
                self.config.stream_timeout
            } else {
                self.config.stream_timeout * FIRST_CONTENT_FACTOR
            };
            let failure = match stream.next(quiet) {
                // the wake-up of a quiet socket
                Some(Event::Data(payload)) if payload.is_empty() => continue,
                Some(Event::Data(payload)) => match serde_json::from_str::<Chunk>(&payload) {
                    Ok(chunk) => {
                        if let Some(choice) = chunk.choices.first() {
                            if let Some(piece) = choice.delta.content.as_deref() {
                                if !piece.is_empty() {
                                    answering = true;
                                    content.push_str(piece);
                                }
                            }
                            if choice.finish_reason.is_some() {
                                finish_reason = choice.finish_reason.clone();
                            }
                        }
                        continue;
                    }
                    Err(e) => format!("malformed SSE chunk: {e}"),
                },
                Some(Event::Error(reason)) => reason,
                Some(Event::Eof) => return Read::Content(content, finish_reason),
                None => format!(
                    "timeout after {}ms ({} bytes received)",
                    quiet.as_millis(),
                    content.len()
                ),
            };
            // The stream broke. What arrived may still be a whole reply.
            if content.trim().is_empty() {
                if is_rate_limit(&failure) {
                    return Read::RateLimited;
                }
                return Read::Empty(failure);
            }
            warn!(
                failure,
                "LLM stream broke; keeping the content that arrived"
            );
            return Read::Content(content, finish_reason);
        }
    }
}

impl Llm for Chat {
    fn ask(&self, text: &str) -> Result<String, String> {
        let request = Request {
            model: &self.config.model,
            messages: [Message {
                role: ROLE_USER,
                content: text,
            }],
            stream: true,
        };
        let mut attempt: u32 = 0;
        let mut backoff = self.config.rate_limit_backoff;
        loop {
            if attempt > 0 {
                std::thread::sleep(self.config.retry_pause);
            }
            let stream = loop {
                match self.open(&request) {
                    Ok(stream) => {
                        backoff = self.config.rate_limit_backoff;
                        break stream;
                    }
                    Err(reason) if is_rate_limit(&reason) => {
                        warn!(backoff = ?backoff, reason, "LLM rate limit; waiting");
                        backoff = self.wait_out_rate_limit(backoff);
                    }
                    Err(reason) if attempt < self.config.max_retries => {
                        warn!(
                            attempt,
                            max_retries = self.config.max_retries,
                            reason,
                            "LLM request failed; asking again"
                        );
                        attempt += 1;
                    }
                    Err(reason) => return Err(format!("{CTX_OPEN_FAILED}: {reason}")),
                }
            };
            match self.read(stream) {
                Read::Content(content, finish_reason) => {
                    if finish_reason.as_deref() == Some(FINISH_LENGTH) {
                        warn!(
                            bytes = content.len(),
                            "LLM reply cut short: the provider stopped at its length limit"
                        );
                    }
                    for line in content.lines() {
                        debug!(line, "LLM reply");
                    }
                    return Ok(content.trim().to_string());
                }
                Read::RateLimited => {
                    warn!(backoff = ?backoff, "LLM rate limit on the stream; waiting");
                    backoff = self.wait_out_rate_limit(backoff);
                    // a rate limit is the provider's pause, not a failed attempt
                }
                Read::Empty(failure) => {
                    if attempt >= self.config.max_retries {
                        return Err(format!("{CTX_NO_CONTENT}: {failure}"));
                    }
                    warn!(
                        attempt,
                        max_retries = self.config.max_retries,
                        failure,
                        "LLM stream broke; asking again"
                    );
                    attempt += 1;
                }
            }
            if attempt > self.config.max_retries {
                return Err(CTX_EXHAUSTED.to_string());
            }
        }
    }
}

/// The text a thread sends the LLM: its context, then the prompt.
#[must_use]
pub fn request(context: &str, prompt: &str) -> String {
    const SEPARATOR: &str = "\n\n";
    if context.is_empty() {
        prompt.to_string()
    } else {
        format!("{context}{SEPARATOR}{prompt}")
    }
}
