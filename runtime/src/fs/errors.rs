//! Every error the file calls throw, as Node throws them: the shape
//! (`code`, `errno`, `syscall`, `path`, `dest`, `message`), the errno
//! table with Node's names, and the makers of each kind — the I/O
//! failure, the bad descriptor, the type and value and range faults.

use std::io;

use vm::{Heap, Tagged, ThreadState, Value, VM};

use super::objects::{plain_object, set_number, set_string};
use super::*;

/// An error as Node throws it (#24): its code and its message always;
/// for a failure of the system an `errno`, the `syscall` and the path;
/// for a copy or a rename the second path too, as `dest`. A field is
/// set only when there is one — Node leaves the others off the object.
///
/// Built in two steps: [`FsError::new`] sets the two fields every error
/// has, and the methods after it each set one more, called on demand.
/// The fields are private, so that is the only way in: an error without
/// a path has none, not an empty one.
pub(super) struct FsError {
    code: &'static str,
    message: String,
    errno: Option<i64>,
    syscall: Option<&'static str>,
    path: Option<String>,
    dest: Option<String>,
}

impl FsError {
    /// The fields every error has: the code, and Node's message. A
    /// type or value error is complete here — it carries no `errno`,
    /// no `syscall` and no path.
    pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            errno: None,
            syscall: None,
            path: None,
            dest: None,
        }
    }

    /// The kernel's `errno`, numbered as libuv numbers it: negated.
    fn errno(mut self, errno: i32) -> Self {
        self.errno = Some(-i64::from(errno));
        self
    }

    /// The call that failed.
    pub(super) fn syscall(mut self, syscall: &'static str) -> Self {
        self.syscall = Some(syscall);
        self
    }

    /// A path the error names. An empty path is a path.
    pub(super) fn path(mut self, path: &str) -> Self {
        self.path = Some(path.to_string());
        self
    }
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

/// A failure of the system: the kernel's `errno` at `syscall`, made on
/// `path` — and, for a rename or a copy, to `dest`. Node's message names
/// the paths it puts on the object: `ENOENT: no such file or directory,
/// open 'x'`, and with a second path `-> 'y'`.
///
/// An empty path is a path: it is put on the object and named in the
/// message, as Node 24 does — for `fs.readFileSync('')` it answers
/// `ENOENT` with `path: ''` and the message `ENOENT: no such file or
/// directory, open ''`. (Node 18 left the empty path off; M25.)
fn failure(errno: i32, syscall: &'static str, path: Option<&str>, dest: Option<&str>) -> FsError {
    let (code, reason) = errno_words(errno);
    let mut error = FsError::new(code, format!("{code}: {reason}, {syscall}"))
        .errno(errno)
        .syscall(syscall);
    if let Some(path) = path {
        error.message.push_str(&format!(" '{path}'"));
        error.path = Some(path.to_string());
    }
    if let Some(dest) = dest {
        error.message.push_str(&format!(" -> '{dest}'"));
        error.dest = Some(dest.to_string());
    }
    error
}

/// An `errno` as Node names it, at `syscall` on `path`.
pub(super) fn from_errno(errno: i32, syscall: &'static str, path: &str) -> FsError {
    failure(errno, syscall, Some(path), None)
}

/// An `errno` as Node names it, for a call that has no path: a
/// descriptor's, or a directory read.
pub(super) fn from_errno_without_path(errno: i32, syscall: &'static str) -> FsError {
    failure(errno, syscall, None, None)
}

/// An `errno` as Node names it, for a call with two paths.
pub(super) fn both_paths(errno: i32, syscall: &'static str, path: &str, dest: &str) -> FsError {
    failure(errno, syscall, Some(path), Some(dest))
}

/// A bad descriptor, as Node reports one: no path, and no number in the
/// message — `EBADF: bad file descriptor, close`.
pub(super) fn bad_fd(syscall: &'static str) -> FsError {
    failure(libc::EBADF, syscall, None, None)
}

/// The errno of an I/O failure: the kernel's, or the nearest for an
/// error of std's that carries none.
fn nearest_errno(error: &io::Error) -> i32 {
    error.raw_os_error().unwrap_or(match error.kind() {
        io::ErrorKind::NotFound => libc::ENOENT,
        io::ErrorKind::PermissionDenied => libc::EACCES,
        io::ErrorKind::AlreadyExists => libc::EEXIST,
        _ => NO_ERRNO,
    })
}

/// An I/O failure at `syscall` on `path`, as Node reports it.
pub(super) fn io_error(error: io::Error, syscall: &'static str, path: &str) -> FsError {
    failure(nearest_errno(&error), syscall, Some(path), None)
}

/// An I/O failure at `syscall` from `path` to `dest`, as Node reports it.
pub(super) fn io_error_to(
    error: io::Error,
    syscall: &'static str,
    path: &str,
    dest: &str,
) -> FsError {
    failure(nearest_errno(&error), syscall, Some(path), Some(dest))
}

/// A flag that is neither one of Node's spellings nor a number of bits,
/// as Node reports one — `The argument 'flags' is invalid. Received 'zz'`.
pub(super) fn invalid_flags(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!("The argument 'flags' is invalid. Received {received}"),
    )
}

/// A number of flag bits outside the kernel's range, as Node reports one.
pub(super) fn flags_out_of_range(received: &str) -> FsError {
    FsError::new(
        OUT_OF_RANGE_CODE,
        format!(
            "The value of \"flags\" is out of range. \
             It must be >= -2147483648 && <= 2147483647. Received {received}"
        ),
    )
}

/// The data argument was neither a string nor an array of numbers.
pub(super) fn not_data() -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!(
            "The {:?} argument must be of type string or an array of numbers",
            ARGUMENT_DATA
        ),
    )
}

/// A path argument that is not a string, as Node reports it.
pub(super) fn not_a_path(what: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The {what:?} argument must be of type string"),
    )
}

/// A numeric argument that is not a number, as Node reports it.
pub(super) fn not_a_number(what: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The {what:?} argument must be of type number"),
    )
}

/// A path with a null byte in it, as Node reports one: no syscall was
/// reached.
pub(super) fn null_byte_path(what: &str, path: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!(
            "The argument '{what}' must be a string or Uint8Array \
             without null bytes. Received '{path}'"
        ),
    )
}

/// An `encoding` that is not one, as Node reports one — the wording
/// Node 20+ fixed into place (Node 18 had it inverted; a number is
/// received bare, a name quoted).
pub(super) fn invalid_encoding(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!("The argument 'encoding' is invalid encoding. Received {received}"),
    )
}

/// Whether a `uid`/`gid` is out of the kernel's range; the error to
/// throw when it is.
pub(super) fn id_error(what: &str, value: i64) -> Option<FsError> {
    (!(UNCHANGED_ID..=ID_LIMIT).contains(&value)).then(|| out_of_range_id(what, value))
}

/// A `uid` or `gid` out of the kernel's range, as Node reports one.
pub(super) fn out_of_range_id(what: &str, value: i64) -> FsError {
    FsError::new(
        OUT_OF_RANGE_CODE,
        format!(
            "The value of \"{what}\" is out of range. \
             It must be >= {UNCHANGED_ID} && <= {ID_LIMIT}. Received {value}"
        ),
    )
}

/// An I/O failure's errno, for the errors that build from one.
pub(super) fn errno_of(e: &io::Error) -> i32 {
    nearest_errno(e)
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
        if let Some(syscall) = error.syscall {
            set_string(vm, heap, &scope, object, SYSCALL_PROPERTY, syscall);
        }
        if let Some(path) = &error.path {
            set_string(vm, heap, &scope, object, PATH_PROPERTY, path);
        }
        if let Some(dest) = &error.dest {
            set_string(vm, heap, &scope, object, DEST_PROPERTY, dest);
        }
        set_string(vm, heap, &scope, object, MESSAGE_PROPERTY, &error.message);
        state.set_pending_exception(object.as_tagged(heap));
        vm.known().exception.get(heap).erase()
    })
}
