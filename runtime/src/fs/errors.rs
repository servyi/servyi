//! Every error the file calls throw, as Node throws them: the shape
//! (`code`, `errno`, `syscall`, `path`, `dest`, `message`), the errno
//! table with Node's names, and the makers of each kind — the I/O
//! failure, the bad descriptor, the type and value and range faults.

use std::io;

use vm::{Heap, Tagged, ThreadState, Value, VM};

use super::objects::{plain_object, set_number, set_string};
use super::*;

/// An error as Node throws it (#24): `code`, `errno`, `syscall`, `path`
/// — and `dest` for a copy or a rename.
pub(super) struct FsError {
    pub(super) code: &'static str,
    pub(super) errno: Option<i64>,
    pub(super) syscall: &'static str,
    pub(super) path: String,
    pub(super) dest: Option<String>,
    /// Node's message, built by the maker of the error.
    pub(super) message: String,
}

/// An `errno` Node names, with its message — one table, the kernel's
/// own names for the numbers.
const ERRNO_WORDS: &[(i32, &str, &str)] = &[
    (libc::EPERM, "EPERM", "operation not permitted"),
    (libc::ENOENT, "ENOENT", "no such file or directory"),
    (libc::EBADF, "EBADF", "bad file descriptor"),
    (libc::EACCES, "EACCES", "permission denied"),
    (libc::EEXIST, "EEXIST", "file already exists"),
    (libc::ENOTDIR, "ENOTDIR", "not a directory"),
    (libc::EISDIR, "EISDIR", "illegal operation on a directory"),
    (libc::EINVAL, "EINVAL", "invalid argument"),
    (libc::ENOSPC, "ENOSPC", "no space left on device"),
    (libc::ENAMETOOLONG, "ENAMETOOLONG", "name too long"),
    (libc::ENOSYS, "ENOSYS", "function not implemented"),
    (libc::ENOTEMPTY, "ENOTEMPTY", "directory not empty"),
    (libc::ELOOP, "ELOOP", "too many symbolic links encountered"),
    (
        libc::EOPNOTSUPP,
        "EOPNOTSUPP",
        "operation not supported on socket",
    ),
];

/// Node's answer for an `errno` the table does not know.
const UNKNOWN_CODE: &str = "UNKNOWN";
const UNKNOWN_REASON: &str = "unknown error";

/// An `errno` as Node names it, with its message.
pub(super) fn errno_words(errno: i32) -> (&'static str, &'static str) {
    ERRNO_WORDS
        .iter()
        .find(|(known, _, _)| *known == errno)
        .map(|(_, code, reason)| (*code, *reason))
        .unwrap_or((UNKNOWN_CODE, UNKNOWN_REASON))
}

/// The errno of the last failed system call: the kernel always numbers
/// one; an unnumbered answer says `UNKNOWN`.
pub(super) fn last_errno() -> i32 {
    io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(NO_ERRNO)
}

/// An `errno` as Node names it, with libuv's negative numbering and
/// Node's message.
pub(super) fn from_errno(errno: i32, syscall: &'static str, path: &str) -> FsError {
    let (code, reason) = errno_words(errno);
    FsError {
        code,
        errno: Some(-i64::from(errno)),
        syscall,
        path: path.to_string(),
        dest: None,
        message: format!("{code}: {reason}, {syscall} '{path}'"),
    }
}

/// An I/O failure at `syscall` on `path`, as Node reports it.
pub(super) fn io_error(error: io::Error, syscall: &'static str, path: &str) -> FsError {
    match error.raw_os_error() {
        Some(errno) => from_errno(errno, syscall, path),
        None => {
            // a std error without an errno: the closest Node has
            let errno = match error.kind() {
                io::ErrorKind::NotFound => libc::ENOENT,
                io::ErrorKind::PermissionDenied => libc::EACCES,
                io::ErrorKind::AlreadyExists => libc::EEXIST,
                _ => NO_ERRNO,
            };
            from_errno(errno, syscall, path)
        }
    }
}

/// A bad descriptor, as Node reports one: no path, the descriptor in
/// the message.
pub(super) fn bad_fd(fd: i64, syscall: &'static str) -> FsError {
    FsError {
        code: BAD_DESCRIPTOR_CODE,
        errno: Some(-i64::from(libc::EBADF)),
        syscall,
        path: String::new(),
        dest: None,
        message: format!("EBADF: bad file descriptor, {syscall} {fd}"),
    }
}

/// An error for two paths, Node's message shape.
pub(super) fn both_paths(errno: i32, syscall: &'static str, path: &str, dest: &str) -> FsError {
    let (code, reason) = errno_words(errno);
    FsError {
        code,
        errno: Some(-i64::from(errno)),
        syscall,
        path: path.to_string(),
        dest: Some(dest.to_string()),
        message: format!("{code}: {reason}, {syscall} '{path}' -> '{dest}'"),
    }
}

/// The `dest` property on an error.
pub(super) fn with_dest(mut error: FsError, dest: &str) -> FsError {
    error.dest = Some(dest.to_string());
    error
}

/// The data argument was neither a string nor an array of numbers.
pub(super) fn not_data() -> FsError {
    FsError {
        code: INVALID_ARG_CODE,
        errno: None,
        syscall: SYS_WRITE,
        path: String::new(),
        dest: None,
        message: format!(
            "The {:?} argument must be of type string or an array of numbers",
            ARGUMENT_DATA
        ),
    }
}

/// A path argument that is not a string, as Node reports it.
pub(super) fn not_a_path(what: &str) -> FsError {
    FsError {
        code: INVALID_ARG_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!("The {what:?} argument must be of type string"),
    }
}

/// A numeric argument that is not a number, as Node reports it.
pub(super) fn not_a_number(what: &str) -> FsError {
    FsError {
        code: INVALID_ARG_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!("The {what:?} argument must be of type number"),
    }
}

/// A path with a null byte in it, as Node reports one: no syscall was
/// reached.
pub(super) fn null_byte_path(what: &str, path: &str) -> FsError {
    FsError {
        code: INVALID_ARG_VALUE_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!(
            "The argument '{what}' must be a string or Uint8Array \
             without null bytes. Received '{path}'"
        ),
    }
}

/// An `encoding` that is not one, as Node reports one — the wording
/// Node 20+ fixed into place (Node 18 had it inverted; a number is
/// received bare, a name quoted).
pub(super) fn invalid_encoding(received: &str) -> FsError {
    FsError {
        code: INVALID_ARG_VALUE_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!("The argument 'encoding' is invalid encoding. Received {received}"),
    }
}

/// Whether a `uid`/`gid` is out of the kernel's range; the error to
/// throw when it is.
pub(super) fn id_error(what: &str, value: i64) -> Option<FsError> {
    (!(UNCHANGED_ID..=ID_LIMIT).contains(&value)).then(|| out_of_range_id(what, value))
}

/// A `uid` or `gid` out of the kernel's range, as Node reports one.
pub(super) fn out_of_range_id(what: &str, value: i64) -> FsError {
    FsError {
        code: OUT_OF_RANGE_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!(
            "The value of \"{what}\" is out of range. \
             It must be >= {UNCHANGED_ID} && <= {ID_LIMIT}. Received {value}"
        ),
    }
}

/// An I/O failure's errno, for the errors that build from one.
pub(super) fn errno_of(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(NO_ERRNO)
}

/// An `errno` as Node names it, for the failures that carry no path.
pub(super) fn from_errno_without_path(errno: i32, syscall: &'static str) -> FsError {
    FsError {
        code: errno_words(errno).0,
        errno: Some(-i64::from(errno)),
        syscall,
        path: String::new(),
        dest: None,
        message: format!(
            "{}: {}, {syscall}",
            errno_words(errno).0,
            errno_words(errno).1
        ),
    }
}

/// Throw `error` into the script: the error object becomes the
/// exception, with Node's properties on it — each set exactly when
/// there is one to set, as Node leaves the others off.
pub(super) fn throw<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    error: FsError,
) -> Tagged<'a, Value> {
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        set_string(vm, heap, &scope, object, CODE_PROPERTY, error.code);
        if let Some(errno) = error.errno {
            set_number(vm, heap, &scope, object, ERRNO_PROPERTY, errno);
        }
        set_string(vm, heap, &scope, object, SYSCALL_PROPERTY, error.syscall);
        if !error.path.is_empty() {
            set_string(vm, heap, &scope, object, PATH_PROPERTY, &error.path);
        }
        if let Some(dest) = &error.dest {
            set_string(vm, heap, &scope, object, DEST_PROPERTY, dest);
        }
        set_string(vm, heap, &scope, object, MESSAGE_PROPERTY, &error.message);
        state.set_pending_exception(object.as_tagged(heap));
        vm.known().exception.get(heap).erase()
    })
}
