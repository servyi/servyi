//! The LLM a thread asks (`docs/design.md`, 2.2 and 2.9): what the thread
//! waits for, inside `enter_syscall`, between two transitions.
//!
//! [`Chat`] is the client this repository's other tools use (refactor-check):
//! an OpenAI-compatible `chat/completions` endpoint, answered as a stream and
//! asked again when the provider rate-limits or the connection drops. [`Llm`]
//! is what a thread sees, so that a test can answer from a script.
//!
//! The client holds no key and has no way to get one: there is no key file,
//! no variable, no authorization of its own. The endpoint it talks to is an
//! LLM service (`servyi-llm-service`, `servyi/servex`) that runs where the
//! key can be read and adds it on the way to the provider.

use std::fmt;
use std::io::{BufRead, BufReader};
use std::sync::mpsc;
use std::time::{Duration, Instant};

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

const HEADER_ACCEPT: &str = "Accept";
const MIME_EVENT_STREAM: &str = "text/event-stream";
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
const DEBUG_MODEL: &str = "model";
/// A request carries one message: the thread's context with the prompt on top.
const MESSAGES_PER_REQUEST: usize = 1;
/// By how much the pause after a rate limit grows.
const BACKOFF_GROWTH_FACTOR: u32 = 2;

/// Where [`Chat`] sends its requests, and how long it waits.
#[derive(Clone, Debug)]
pub struct ChatConfig {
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
    /// The service's address and a model, with the waits refactor-check uses.
    pub fn new(api_base: &str, model: &str) -> Self {
        Self {
            api_base: api_base.to_string(),
            model: model.to_string(),
            stream_timeout: Duration::from_millis(STREAM_TIMEOUT_MS),
            max_retries: MAX_RETRIES,
            retry_pause: Duration::from_secs(RETRY_PAUSE_SECS),
            rate_limit_backoff: Duration::from_secs(RATE_LIMIT_BACKOFF_SECS),
            rate_limit_max: Duration::from_secs(RATE_LIMIT_MAX_SECS),
        }
    }
}

/// What providers say when a key is being used too much, in the words of the
/// providers in use.
const SIG_RATE_LIMIT: &str = "rate limit";
const SIG_RATE_LIMIT_SLASH: &str = "rate_limit";
const SIG_TOO_MANY_REQUESTS: &str = "too many requests";
const SIG_HTTP_429: &str = "code: 429";
const SIG_CODE_1302: &str = "code: 1302";
const SIG_CODE_1305: &str = "code: 1305";

/// Whether an error is the provider asking to wait: the key is being used
/// too much. The service passes such a refusal on as it came, so these are
/// still the words the client reads.
fn is_rate_limit(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    [
        SIG_RATE_LIMIT,
        SIG_RATE_LIMIT_SLASH,
        SIG_TOO_MANY_REQUESTS,
        SIG_HTTP_429,
        SIG_CODE_1302,
        SIG_CODE_1305,
    ]
    .iter()
    .any(|signature| lower.contains(signature))
}

/// A client of one OpenAI-compatible chat endpoint.
pub struct Chat {
    agent: ureq::Agent,
    url: String,
    config: ChatConfig,
}

impl fmt::Debug for Chat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // there is no key to keep out of it: the client has none
        f.debug_struct(DEBUG_CHAT)
            .field(DEBUG_URL, &self.url)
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
    /// The client of `config`.
    pub fn new(config: ChatConfig) -> Self {
        let base = config.api_base.trim().trim_end_matches(URL_PATH_SEPARATOR);
        let url = format!("{base}{CHAT_COMPLETIONS_PATH}");
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(SOCKET_WAKEUP)
            .build();
        Self { agent, url, config }
    }

    /// Open the stream of one request.
    fn open(&self, request: &Request<'_>) -> Result<Stream, String> {
        // no authorization is set here: the service puts its own on
        let ask = self
            .agent
            .post(&self.url)
            .set(HEADER_ACCEPT, MIME_EVENT_STREAM);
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
        // The window of quiet that ends the stream runs from the last real
        // event — read entry, or a chunk — and the wake-ups of a quiet
        // socket do not move it: a stream that stays silent past its time
        // is over, however alive the socket looks.
        let mut since = Instant::now();
        loop {
            let quiet = if answering {
                self.config.stream_timeout
            } else {
                self.config.stream_timeout * FIRST_CONTENT_FACTOR
            };
            let deadline = since + quiet;
            let failure = match stream.next(deadline.saturating_duration_since(Instant::now())) {
                // the wake-up of a quiet socket
                Some(Event::Data(payload)) if payload.is_empty() => continue,
                Some(Event::Data(payload)) => {
                    since = Instant::now();
                    match serde_json::from_str::<Chunk>(&payload) {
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
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::is_rate_limit;

    const RATE_LIMITED: &[&str] = &[
        "HTTP 429: too many requests",
        "code: 1302",
        "Rate_Limit hit",
    ];
    const NOT_A_RATE_LIMIT: &str = "http status 401: bad key";

    #[test]
    fn rate_limits_are_recognized_by_their_words() {
        for reason in RATE_LIMITED {
            assert!(is_rate_limit(reason), "{reason}");
        }

        assert!(!is_rate_limit(NOT_A_RATE_LIMIT));
    }
}
