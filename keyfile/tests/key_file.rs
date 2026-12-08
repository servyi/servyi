//! Reading a key by the `file:` URL of its file.
//!
//! The scenario literals below are test data; they are the one class the
//! inline_literal policy exempts via allow.
#![allow(unknown_lints)] // plain clippy does not know the driver's lints
#![allow(inline_literal)]

use servyi_keyfile::{is_rate_limit, read};

const KEY: &str = "the-key";
const NOT_A_FILE_URL: &str = "is not named by a file URL";
const KEY_FILE_UNREADABLE: &str = "cannot read the API key file";

#[test]
fn a_key_is_read_from_the_file_its_url_names() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let file = dir.path().join("the-key");
    // padded, as a key file on disk may be
    std::fs::write(&file, format!(" {KEY}\n")).expect("the key file is written");
    let url = url::Url::from_file_path(&file)
        .expect("a path is a file URL")
        .to_string();

    assert_eq!(read(&url).expect("read"), KEY);
}

#[test]
fn a_key_file_that_is_missing_is_an_error() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let absent = url::Url::from_file_path(dir.path().join("absent")).expect("a file URL");

    let err = read(absent.as_str()).expect_err("no such file");

    assert!(err.contains(KEY_FILE_UNREADABLE), "{err}");
}

#[test]
fn anything_but_a_file_url_is_refused() {
    // a key itself, a bare path, another scheme: none names a file to read
    for given in [
        "sk-abc123",
        "/root/zai.key",
        "https://example.test/zai.key",
        "",
    ] {
        let err = read(given).expect_err("not a file URL");

        assert!(err.contains(NOT_A_FILE_URL), "{given}: {err}");
    }
}

#[test]
fn an_error_never_repeats_what_was_read() {
    // the report of a missing file names the file, not anything in it
    let dir = tempfile::tempdir().expect("a temporary directory");
    let absent = url::Url::from_file_path(dir.path().join("absent")).expect("a file URL");
    let err = read(absent.as_str()).expect_err("no such file");

    assert!(err.contains("absent"), "{err}");
    assert!(!err.contains(KEY), "{err}");
}

#[test]
fn rate_limits_are_recognized_by_their_words() {
    for reason in [
        "HTTP 429: too many requests",
        "code: 1302",
        "Rate_Limit hit",
    ] {
        assert!(is_rate_limit(reason), "{reason}");
    }

    assert!(!is_rate_limit("http status 401: bad key"));
}
