//! A key for an LLM provider: how a program gets one, and how it tells that
//! a provider is refusing one.
//!
//! A key is never an argument: not on a command line, not as the value of a
//! variable, not in a log, and never handed to an agent. A program is given
//! the URL of the file that holds the key, and reads that file itself.

/// The only scheme a key file comes under.
const FILE_SCHEME: &str = "file";
const CTX_KEY_FILE: &str = "cannot read the API key file";
const CTX_KEY_URL: &str = "the key file is not named by a file URL";

/// The key in the file the `file:` URL `url` names, trimmed.
///
/// Anything but a `file:` URL is refused — the key itself, a bare path,
/// another scheme — since none of them names a file to read.
pub fn read(url: &str) -> Result<String, String> {
    let parsed = url::Url::parse(url).map_err(|_| format!("{CTX_KEY_URL}: {url}"))?;
    if parsed.scheme() != FILE_SCHEME {
        return Err(format!("{CTX_KEY_URL}: {url}"));
    }
    let path = parsed
        .to_file_path()
        .map_err(|_| format!("{CTX_KEY_URL}: {url}"))?;
    std::fs::read_to_string(&path)
        .map(|text| text.trim().to_string())
        .map_err(|e| format!("{CTX_KEY_FILE} {}: {e}", path.display()))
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
/// too much.
pub fn is_rate_limit(reason: &str) -> bool {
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
