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
/// The fields are private, so a path or a second path is set only by
/// the makers in this file: an error without one has none, not an empty
/// one.
pub(super) struct FsError {
    /// `None` for Node's raw `TypeError`s, which carry no code at
    /// all — the thrown object then has no `code` property.
    code: Option<&'static str>,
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
            code: Some(code),
            message: message.into(),
            errno: None,
            syscall: None,
            path: None,
            dest: None,
        }
    }

    /// Node's raw `TypeError`: no code, none of the rest, the message
    /// alone.
    pub(super) fn new_uncoded(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
            errno: None,
            syscall: None,
            path: None,
            dest: None,
        }
    }

    /// The kernel's `errno`, numbered as libuv numbers it: negated.
    pub(super) fn errno(mut self, errno: i32) -> Self {
        self.errno = Some(-i64::from(errno));
        self
    }

    /// The call that failed.
    pub(super) fn syscall(mut self, syscall: &'static str) -> Self {
        self.syscall = Some(syscall);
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
    // libuv's name for it, and node's: not the kernel's EOPNOTSUPP
    (
        libc::EOPNOTSUPP,
        "ENOTSUP",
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
    let _ = syscall;
    failure(libc::EBADF, SYS_CLOSE, None, None)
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

/// An argument of a kind Node does not take, as Node reports it —
/// `The "path" argument must be of type string or an instance of Buffer
/// or URL. Received type number (42)`. `received` is what Node names
/// the value it got (`values::received`).
pub(super) fn not_a(what: &str, expected: &str, received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The {what:?} argument must be of type {expected}. Received {received}"),
    )
}

/// The data argument was neither a string nor an array of numbers.
pub(super) fn not_a_data() -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The {ARGUMENT_DATA:?} argument must be of type string or an array of numbers"),
    )
}

/// An options argument that is neither a string nor an object, as Node
/// reports it.
pub(super) fn not_options(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!(
            "The {:?} argument must be one of type string or object. Received {received}",
            ARGUMENT_OPTIONS
        ),
    )
}

/// An options property that must be a boolean and is not, as Node
/// reports it — `The "options.recursive" property must be of type
/// boolean. Received type number (0)`.
pub(super) fn option_not_boolean(what: &str, received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The \"options.{what}\" property must be of type boolean. Received {received}"),
    )
}

/// A number that is not whole — a fraction, `NaN`, infinity — as Node
/// reports it.
pub(super) fn not_whole(what: &str, received: &str) -> FsError {
    FsError::new(
        OUT_OF_RANGE_CODE,
        format!(
            "The value of \"{what}\" is out of range. It must be an integer. Received {received}"
        ),
    )
}

/// A number outside a range, as Node reports it.
pub(super) fn out_of_range(what: &str, range: &str, received: &str) -> FsError {
    FsError::new(
        OUT_OF_RANGE_CODE,
        format!("The value of \"{what}\" is out of range. It must be {range}. Received {received}"),
    )
}

/// A mode that is no number and no octal string, as Node reports one.
pub(super) fn not_a_mode(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!(
            "The argument 'mode' must be a 32-bit unsigned integer or an octal string. \
             Received {received}"
        ),
    )
}

/// A mode that is neither a number nor a string, spoken of as the
/// options' property — `The "options.mode" property must be of type
/// number. Received type boolean (true)`.
pub(super) fn option_mode_not_a_number(received: &str) -> FsError {
    option_not_a(MODE_OPTION, NUMBER_TYPE, received)
}

/// The same, for the `mode` property of an options object.
pub(super) fn not_an_option_mode(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!(
            "The property 'options.mode' must be a 32-bit unsigned integer or an octal string. \
             Received {received}"
        ),
    )
}

/// A time that is neither a date nor seconds, as Node reports it. The
/// calls name the argument `time`, `atime` or `mtime`.
pub(super) fn not_a_time(what: &str, received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!(
            "The {what:?} argument must be an instance of Date or an Time in seconds. \
             Received {received}"
        ),
    )
}

/// An options argument that is no object at all, as the removers and
/// `cpSync` report it — they take an object and nothing else.
pub(super) fn not_an_object(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!(
            "The {:?} argument must be of type object. Received {received}",
            ARGUMENT_OPTIONS
        ),
    )
}

/// An options property that must be of a type and is not, as Node
/// reports it — `The "options.retryDelay" property must be of type
/// number. Received type string ('x')`.
pub(super) fn option_not_a(what: &str, expected: &str, received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_CODE,
        format!("The \"options.{what}\" property must be of type {expected}. Received {received}"),
    )
}

/// The code of an encoding Node will not decode into.
const UNKNOWN_ENCODING_CODE: &str = "ERR_UNKNOWN_ENCODING";
/// The one encoding that names no text.
const BYTES_ENCODING: &str = "buffer";

/// The `buffer` encoding, where text is wanted of it, as Node reports
/// it.
pub(super) fn unknown_bytes_encoding() -> FsError {
    FsError::new(
        UNKNOWN_ENCODING_CODE,
        format!("Unknown encoding: {BYTES_ENCODING}"),
    )
}

/// What the binding says of a `mode` it cannot take.
const MODE_OUT_OF_RANGE: &str = "mode is out of range";

/// The `mode` of `accessSync` and `copyFileSync`: the binding narrows
/// it itself and reports what it cannot take in its own words — a
/// number beyond a C int's width has no range named.
pub(super) fn binding_mode_out_of_range(narrow: bool) -> FsError {
    FsError::new(
        OUT_OF_RANGE_CODE,
        if narrow {
            format!("{MODE_OUT_OF_RANGE}: {BINDING_MODE_RANGE_WORDS}")
        } else {
            MODE_OUT_OF_RANGE.to_string()
        },
    )
}

/// The code of two options Node refuses together.
const INCOMPATIBLE_OPTION_PAIR_CODE: &str = "ERR_INCOMPATIBLE_OPTION_PAIR";

/// What a filter must be, as Node's message says.
const FUNCTION_TYPE: &str = "function";

/// An `options.filter` that is no function, as Node reports it.
pub(super) fn filter_not_a_function(received: &str) -> FsError {
    option_not_a(FILTER_OPTION, FUNCTION_TYPE, received)
}

/// Two options Node refuses together, as it reports them.
pub(super) fn incompatible_options(one: &str, other: &str) -> FsError {
    FsError::new(
        INCOMPATIBLE_OPTION_PAIR_CODE,
        format!("Option \"{one}\" cannot be used in combination with option \"{other}\""),
    )
}

/// A link's `type` that is none of the four Node takes, as it reports it.
pub(super) fn not_a_link_type(received: &str) -> FsError {
    FsError::new(
        INVALID_ARG_VALUE_CODE,
        format!(
            "The argument 'type' must be one of: 'dir', 'file', 'junction', null, undefined. \
             Received {received}"
        ),
    )
}

/// A length beyond what JavaScript counts exactly, as Node reports it.
pub(super) fn len_beyond_safe(received: &str) -> FsError {
    out_of_range(ARGUMENT_LEN, SAFE_RANGE_WORDS, received)
}

/// A `cpSync` of a directory without `recursive`: Node's own error,
/// which carries neither an errno nor a syscall.
pub(super) fn directory_without_recursive(source: &str) -> FsError {
    // node's own error for it (measured on node 18): errno 22,
    // syscall cp, its own message, the source as the path
    let mut error = FsError::new(
        DIRECTORY_IS_A_DIRECTORY_CODE,
        format!(
            "Path is a directory: cp returned EISDIR ({source} is a directory (not copied)) {source}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(source.to_string());
    error
}

/// The code of the copy's refusals, and of the one that is a system
/// error's shape.
const COPY_EXISTS_CODE: &str = "ERR_FS_CP_EEXIST";
const COPY_REFUSED_CODE: &str = "ERR_FS_CP_EINVAL";
const COPY_FILE_ONTO_DIRECTORY_CODE: &str = "ERR_FS_CP_NON_DIR_TO_DIR";
const COPY_DIRECTORY_ONTO_FILE_CODE: &str = "ERR_FS_CP_DIR_TO_NON_DIR";
const COPY_LINK_ONTO_OWN_SUBTREE_CODE: &str = "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY";
const COPY_PIPE_CODE: &str = "ERR_FS_CP_FIFO_PIPE";
const COPY_SOCKET_CODE: &str = "ERR_FS_CP_SOCKET";
/// Node's message for options of null, read off the null itself.
const NULL_OPTIONS_REASON: &str = "Cannot read properties of null (reading 'bigint')";
/// Node's un-negated errnos for its own copy errors (measured, M35).
const CP_DIR_ERRNO: i64 = 20;
const CP_FILE_ERRNO: i64 = 21;
const CP_EINVAL_ERRNO: i64 = 22;

/// A `cpSync` onto something that is there, with `force` off and
/// `errorOnExist` on: Node's own error, shaped as a system error's —
/// `errno: 17`, un-negated, `syscall: 'cp'`, the destination as the
/// path.
pub(super) fn copy_target_exists(dest: &str) -> FsError {
    let mut error = FsError::new(
        COPY_EXISTS_CODE,
        format!("Target already exists: cp returned EEXIST ({dest} already exists) {dest}"),
    );
    error.errno = Some(i64::from(libc::EEXIST));
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// A file onto a directory: refused, whatever `force` says.
pub(super) fn cannot_overwrite_directory(dest: &str, src: &str) -> FsError {
    let mut error = FsError::new(
        COPY_FILE_ONTO_DIRECTORY_CODE,
        format!(
            "Cannot overwrite non-directory with directory: cp returned \
             ENOTDIR (cannot overwrite non-directory {src} with directory \
             {dest}) {dest}"
        ),
    );
    error.errno = Some(CP_DIR_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// A directory onto what is no directory: refused, whatever `force`
/// says.
pub(super) fn cannot_overwrite_file(dest: &str, src: &str) -> FsError {
    let mut error = FsError::new(
        COPY_DIRECTORY_ONTO_FILE_CODE,
        format!(
            "Cannot overwrite directory with non-directory: cp returned \
             EISDIR (cannot overwrite directory {src} with non-directory \
             {dest}) {dest}"
        ),
    );
    error.errno = Some(CP_FILE_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// A path onto itself.
pub(super) fn copy_same(path: &str) -> FsError {
    let mut error = FsError::new(
        COPY_REFUSED_CODE,
        format!(
            "Invalid src or dest: cp returned EINVAL \
             (src and dest cannot be the same) {path}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(path.to_string());
    error
}

/// A path into its own subtree — a directory literally, or the target
/// a copied link resolves to. The message names the two paths node
/// names; the error's own path is where the copy was headed.
pub(super) fn copy_into_itself(src: &str, dest: &str, path: &str) -> FsError {
    let mut error = FsError::new(
        COPY_REFUSED_CODE,
        format!(
            "Invalid src or dest: cp returned EINVAL (cannot copy {src} \
             to a subdirectory of self {dest}) {path}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(path.to_string());
    error
}

/// A copied link whose target sits inside the destination link's
/// target: refusing is what keeps the copy from unlinking its own
/// source. The message names the two resolved targets.
pub(super) fn copy_link_onto_own_subtree(
    dest_target: &str,
    src_target: &str,
    dest: &str,
) -> FsError {
    let mut error = FsError::new(
        COPY_LINK_ONTO_OWN_SUBTREE_CODE,
        format!(
            "Cannot overwrite symlink in subdirectory of self: cp returned \
             EINVAL (cannot overwrite {dest_target} with {src_target}) {dest}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// A pipe: not copied.
pub(super) fn cannot_copy_pipe(dest: &str) -> FsError {
    let mut error = FsError::new(
        COPY_PIPE_CODE,
        format!(
            "Cannot copy a FIFO pipe: cp returned EINVAL \
             (cannot copy a FIFO pipe: {dest}) {dest}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// A socket: not copied either, and named as its own refusal.
pub(super) fn cannot_copy_socket(dest: &str) -> FsError {
    let mut error = FsError::new(
        COPY_SOCKET_CODE,
        format!(
            "Cannot copy a socket file: cp returned EINVAL \
             (cannot copy a socket file: {dest}) {dest}"
        ),
    );
    error.errno = Some(CP_EINVAL_ERRNO);
    error.syscall = Some(SYS_CP);
    error.path = Some(dest.to_string());
    error
}

/// An `rmSync` of a directory without `recursive`: Node's own error,
/// the one error that carries its errno as it is, un-negated.
pub(super) fn directory_refused_by_rm(path: &str) -> FsError {
    let mut error = FsError::new(
        DIRECTORY_IS_A_DIRECTORY_CODE,
        format!("Path is a directory: rm returned EISDIR (is a directory) {path}"),
    );
    error.errno = Some(i64::from(libc::EISDIR));
    error.syscall = Some(SYS_RM);
    error.path = Some(path.to_string());
    error
}

/// Node's own TypeError for null options — it reads a property off
/// null and dies; the mirroring law carries the throw (measured on
/// node 18 and 24.22.3: `Cannot read properties of null (reading
/// 'bigint')`, no code, no errno, no syscall).
pub(super) fn null_options(syscall: &'static str) -> FsError {
    FsError::new_uncoded(NULL_OPTIONS_REASON).syscall(syscall)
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
        if let Some(code) = error.code {
            set_string(vm, heap, &scope, object, CODE_PROPERTY, code);
        }
        if let Some(errno) = error.errno {
            set_number(vm, heap, &scope, object, ERRNO_PROPERTY, errno as f64);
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
