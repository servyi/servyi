//! What `openSync` asked for: Node's string flags (`r`, `w`, `a`,
//! `+`, `x`), the numeric `O_*` bits, and the `OpenOptions` they make.

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;

use vm::{Args, Heap};

use super::args::{number, text};
use super::errors::{not_a_path, FsError};
use super::*;

/// The flags argument: a string like `w+`, or a number built from the
/// `O_*` constants.
pub(super) fn open_flags(heap: &mut Heap, args: &Args, index: usize) -> Result<OpenFlags, FsError> {
    if let Some(flags) = text(heap, args, index) {
        return Ok(parse_flags(&flags));
    }
    if let Some(bits) = number(heap, args, index) {
        return Ok(bits_flags(bits));
    }
    Err(not_a_path(ARGUMENT_FLAGS))
}

/// What `openSync` asked for: Node's string flags, or the numeric
/// constants.
#[derive(Clone, Copy)]
pub(super) struct OpenFlags {
    read: bool,
    write: bool,
    create: bool,
    truncate: bool,
    append: bool,
    create_new: bool,
}

/// Node's string flags, as they spell out.
pub(super) fn parse_flags(flags: &str) -> OpenFlags {
    let mut parsed = OpenFlags {
        read: false,
        write: false,
        create: false,
        truncate: false,
        append: false,
        create_new: false,
    };
    let exclusive = flags.contains(EXCLUSIVE_MARK);
    // the base letter is the first that is not the exclusive mark
    let first = flags.bytes().find(|b| *b != EXCLUSIVE_BYTE);
    match first {
        Some(READ_BYTE) => {
            parsed.read = true;
            if flags.contains(PLUS_MARK) {
                parsed.write = true;
            }
        }
        Some(WRITE_BYTE) => {
            parsed.write = true;
            parsed.create = true;
            parsed.truncate = true;
            if flags.contains(PLUS_MARK) {
                parsed.read = true;
            }
        }
        Some(APPEND_BYTE) => {
            parsed.write = true;
            parsed.create = true;
            parsed.append = true;
            if flags.contains(PLUS_MARK) {
                parsed.read = true;
            }
        }
        _ => {
            parsed.read = true;
        }
    }
    if exclusive {
        parsed.create_new = true;
        parsed.create = false;
    }
    parsed
}

/// The numeric `O_*` bits, as flags.
pub(super) fn bits_flags(bits: i64) -> OpenFlags {
    OpenFlags {
        read: bits & i64::from(libc::O_RDWR) != 0 || bits & i64::from(libc::O_WRONLY) == 0,
        write: bits & i64::from(libc::O_WRONLY) != 0 || bits & i64::from(libc::O_RDWR) != 0,
        create: bits & i64::from(libc::O_CREAT) != 0,
        truncate: bits & i64::from(libc::O_TRUNC) != 0,
        append: bits & i64::from(libc::O_APPEND) != 0,
        create_new: bits & i64::from(libc::O_CREAT) != 0 && bits & i64::from(libc::O_EXCL) != 0,
    }
}

/// The flags as `OpenOptions`, with the mode a create makes the file
/// with.
pub(super) fn open_options(flags: &OpenFlags, mode: u32) -> OpenOptions {
    let mut options = OpenOptions::new();
    let opened = options
        .read(flags.read || !flags.write)
        .write(flags.write)
        .append(flags.append)
        .truncate(flags.truncate && !flags.append)
        .mode(mode);
    if flags.create_new {
        let _set = opened.create_new(true);
    } else {
        let _set = opened.create(flags.create);
    }
    options
}
