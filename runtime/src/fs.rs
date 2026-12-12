//! The file API of Node, as the script sees it (`docs/design.md`, 2.6;
//! issue #24). One global `fs` — the engine has no module system, so
//! there is no `require` — with Node's names, parameters, options,
//! return values and errors, in their synchronous forms: the engine has
//! no promise and no event loop, so there are no callback forms, no
//! `fs.promises`, no streams, no watchers.
//!
//! The script's `/` is the container's `/` — said by a maintainer
//! (2026-12-11): the agent runs in the container, no secret is
//! reachable there, and its code may read and write whatever it wants.
//! Paths are the file system's own, relative ones against the working
//! directory of the process, as in Node.
//!
//! Binary data has no `Buffer` here (the engine has none): bytes come
//! and go as an array of numbers. `readFileSync` with an encoding
//! gives a string; without one, the array. `writeFileSync` takes
//! either.
//!
//! Errors are thrown as Node throws them: an object with `code`,
//! `errno`, `syscall`, `path` (and `dest`, for a copy or a rename),
//! and Node's message — `ENOENT: no such file or directory, open
//! '/x'`. The object is plain, not an `Error` instance: the engine's
//! error classes are not host-constructible with extra properties —
//! the properties are what scripts read. `lchmodSync` answers as Node
//! does on Linux, where the call does not exist.
//!
//! The `Stats` of a `statSync` carries the file type in its `mode`
//! property — as Node's does internally — and its methods are one
//! native each, reading `mode` off their receiver; a `Dirent` carries
//! its type the same way, so the two share the methods.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use vm::{
    Args, CallInfo, Handle, HandleScope, HandleSlice, Heap, HostCtx, Map, MapInit, MapKind,
    NativeFn, NativeIndex, Object, PropertyDescriptor, Smi, Tagged, Thread, ThreadState, Value, VM,
};

use crate::engine::Host;

/// A host function as the script sees it: its name, how many arguments
/// it declares, and the function itself.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub(crate) name: &'static str,
    pub(crate) arity: u32,
    pub(crate) native: fn() -> NativeFn,
}

const fn entry(name: &'static str, arity: u32, native: fn() -> NativeFn) -> Entry {
    Entry {
        name,
        arity,
        native,
    }
}

/// How many functions and constructors the `fs` object carries.
const FUNCTION_COUNT: usize = 39;

/// Every function of the `fs` object, in the order the issue lists
/// them (#24).
pub(crate) const FUNCTIONS: [Entry; FUNCTION_COUNT] = [
    // files
    entry("accessSync", 1, || access),
    entry("appendFileSync", 2, || append_file),
    entry("chmodSync", 2, || chmod),
    entry("chownSync", 3, || chown),
    entry("copyFileSync", 2, || copy_file),
    entry("existsSync", 1, || exists),
    entry("openSync", 2, || open),
    entry("readFileSync", 1, || read_file),
    entry("truncateSync", 2, || truncate),
    entry("unlinkSync", 1, || unlink),
    entry("utimesSync", 3, || utimes),
    entry("writeFileSync", 2, || write_file),
    // directories
    entry("mkdirSync", 1, || mkdir),
    entry("mkdtempSync", 1, || mkdtemp),
    entry("readdirSync", 1, || readdir),
    entry("rmdirSync", 1, || rmdir),
    entry("rmSync", 1, || rm),
    entry("cpSync", 2, || cp),
    // links
    entry("linkSync", 2, || link),
    entry("lchmodSync", 2, || lchmod),
    entry("lchownSync", 3, || lchown),
    entry("lutimesSync", 3, || lutimes),
    entry("readlinkSync", 1, || readlink),
    entry("realpathSync", 1, || realpath),
    entry("symlinkSync", 2, || symlink),
    // metadata
    entry("lstatSync", 1, || lstat),
    entry("statSync", 1, || stat),
    entry("statfsSync", 1, || statfs),
    // descriptors
    entry("closeSync", 1, || close),
    entry("fchmodSync", 2, || fchmod),
    entry("fchownSync", 3, || fchown),
    entry("fdatasyncSync", 1, || fdatasync),
    entry("fstatSync", 1, || fstat),
    entry("fsyncSync", 1, || fsync),
    entry("ftruncateSync", 2, || ftruncate),
    entry("futimesSync", 3, || futimes),
    entry("writeSync", 2, || write),
    // the constructors
    entry("Stats", 0, || stats_class),
    entry("Dirent", 0, || dirent_class),
];

/// How many methods a `Stats` or a `Dirent` instance carries.
pub(crate) const METHOD_COUNT: usize = 7;

/// The methods, one native each: each reads `mode` off its receiver.
pub(crate) const METHODS: [Entry; METHOD_COUNT] = [
    entry("isFile", 0, || is_file),
    entry("isDirectory", 0, || is_directory),
    entry("isSymbolicLink", 0, || is_symbolic_link),
    entry("isBlockDevice", 0, || is_block_device),
    entry("isCharacterDevice", 0, || is_character_device),
    entry("isFIFO", 0, || is_fifo),
    entry("isSocket", 0, || is_socket),
];

/// How many constants `fs.constants` carries.
const CONSTANT_COUNT: usize = 22;

/// The constants, with Linux's values.
const CONSTANTS: [(&str, i64); CONSTANT_COUNT] = [
    ("F_OK", 0),
    ("UV_FS_O_RDONLY", 0),
    ("R_OK", 4),
    ("W_OK", 2),
    ("X_OK", 1),
    ("O_RDONLY", 0),
    ("O_WRONLY", 1),
    ("O_RDWR", 2),
    ("O_CREAT", 64),
    ("O_EXCL", 128),
    ("O_TRUNC", 512),
    ("O_APPEND", 1024),
    ("COPYFILE_EXCL", 1),
    ("S_IRUSR", 256),
    ("S_IWUSR", 128),
    ("S_IXUSR", 64),
    ("S_IRGRP", 32),
    ("S_IWGRP", 16),
    ("S_IXGRP", 8),
    ("S_IROTH", 4),
    ("S_IWOTH", 2),
    ("S_IXOTH", 1),
];

/// The property names of the objects the module builds: Node's own
/// names, one const each (#24).
const CODE_PROPERTY: &str = "code";
const ERRNO_PROPERTY: &str = "errno";
const SYSCALL_PROPERTY: &str = "syscall";
const PATH_PROPERTY: &str = "path";
const DEST_PROPERTY: &str = "dest";
const MESSAGE_PROPERTY: &str = "message";
const MODE_PROPERTY: &str = "mode";
const NAME_PROPERTY: &str = "name";
const LENGTH_PROPERTY: &str = "length";
const ENCODING_PROPERTY: &str = "encoding";
const DEV_PROPERTY: &str = "dev";
const INO_PROPERTY: &str = "ino";
const NLINK_PROPERTY: &str = "nlink";
const UID_PROPERTY: &str = "uid";
const GID_PROPERTY: &str = "gid";
const RDEV_PROPERTY: &str = "rdev";
const SIZE_PROPERTY: &str = "size";
const BLKSIZE_PROPERTY: &str = "blksize";
const BLOCKS_PROPERTY: &str = "blocks";
const BSIZE_PROPERTY: &str = "bsize";
const BAVAIL_PROPERTY: &str = "bavail";
const BFREE_PROPERTY: &str = "bfree";
const FILES_PROPERTY: &str = "files";
const FFREE_PROPERTY: &str = "ffree";

const ATIME_MS_PROPERTY: &str = "atimeMs";
const MTIME_MS_PROPERTY: &str = "mtimeMs";
const CTIME_MS_PROPERTY: &str = "ctimeMs";
const BIRTHTIME_MS_PROPERTY: &str = "birthtimeMs";

/// The flag letters: `r`/`w`/`a` base, `+` both, `x` exclusive.
const READ_BYTE: u8 = b'r';
const WRITE_BYTE: u8 = b'w';
const APPEND_BYTE: u8 = b'a';
const PLUS_MARK: char = '+';
const EXCLUSIVE_MARK: char = 'x';
const EXCLUSIVE_BYTE: u8 = b'x';

/// A byte's whole range, as a written value.
const BYTE_RANGE: std::ops::RangeInclusive<i64> = 0..=255;

/// The type errors' code, Node's own.
const INVALID_ARG_CODE: &str = "ERR_INVALID_ARG_TYPE";
/// The bad-descriptor code.
const BAD_DESCRIPTOR_CODE: &str = "EBADF";

/// An errno for errors the kernel did not number.
const NO_ERRNO: i32 = 0;

/// The tail `mkdtempSync` fills in: six Xs.
const MKDTEMP_TAIL: &str = "XXXXXX";

/// What `copyFileSync` reads when no mode rides along: plain copy.
const DEFAULT_COPY_MODE: i64 = 0;
/// The one mode bit `copyFileSync` knows: refuse an existing target.
const COPYFILE_EXCL: i64 = 1;

/// The options a call reads by name.
const WITH_FILE_TYPES_OPTION: &str = "withFileTypes";
const RECURSIVE_OPTION: &str = "recursive";
const FORCE_OPTION: &str = "force";

/// The global the functions ride on.
const FS_GLOBAL: &str = "fs";
const CONSTANTS_PROPERTY: &str = "constants";

const SYS_ACCESS: &str = "access";
const SYS_CHMOD: &str = "chmod";
const SYS_CHOWN: &str = "chown";
const SYS_CLOSE: &str = "close";
const SYS_COPYFILE: &str = "copyfile";
const SYS_CP: &str = "cp";
const SYS_FCHMOD: &str = "fchmod";
const SYS_FCHOWN: &str = "fchown";
const SYS_FDATASYNC: &str = "fdatasync";
const SYS_FSTAT: &str = "fstat";
const SYS_FSYNC: &str = "fsync";
const SYS_FTRUNCATE: &str = "ftruncate";
const SYS_FUTIMES: &str = "futimes";
const SYS_LCHMOD: &str = "lchmod";
const SYS_LCHOWN: &str = "lchown";
const SYS_LINK: &str = "link";
const SYS_LSTAT: &str = "lstat";
const SYS_LUTIMES: &str = "lutimes";
const SYS_MKDIR: &str = "mkdir";
const SYS_MKDTEMP: &str = "mkdtemp";
const SYS_OPEN: &str = "open";
const SYS_READLINK: &str = "readlink";
const SYS_REALPATH: &str = "realpath";
const SYS_RM: &str = "rm";
const SYS_RMDIR: &str = "rmdir";
const SYS_SCANDIR: &str = "scandir";
const SYS_STAT: &str = "stat";
const SYS_STATFS: &str = "statfs";
const SYS_SYMLINK: &str = "symlink";
const SYS_TRUNCATE: &str = "truncate";
const SYS_UNLINK: &str = "unlink";
const SYS_UTIMES: &str = "utimes";
const SYS_WRITE: &str = "write";

const ARGUMENT_ATIME: &str = "atime";
const ARGUMENT_DATA: &str = "data";
const ARGUMENT_DEST: &str = "dest";
const ARGUMENT_FD: &str = "fd";
const ARGUMENT_FLAGS: &str = "flags";
const ARGUMENT_MODE: &str = "mode";
const ARGUMENT_NEWPATH: &str = "newPath";
const ARGUMENT_OPTIONS: &str = "options";
const ARGUMENT_PATH: &str = "path";
const ARGUMENT_UID: &str = "uid";

/// Which argument of a call holds what (engine.rs's own names).
const SECOND_ARGUMENT: usize = 1;
const THIRD_ARGUMENT: usize = 2;

/// `mode`'s file-type bits, as the method natives test them.
const MODE_TYPE_MASK: u32 = 0o170000;
const MODE_FILE: u32 = 0o100000;
const MODE_DIRECTORY: u32 = 0o040000;
const MODE_LINK: u32 = 0o120000;
const MODE_BLOCK: u32 = 0o060000;
const MODE_CHARACTER: u32 = 0o020000;
const MODE_FIFO: u32 = 0o010000;
const MODE_SOCKET: u32 = 0o140000;

/// The file modes of the `Stats` and `Dirent` kinds.
/// A `Stats` mode is the whole `st_mode`: type and permission bits.
const MODE_FULL: u32 = 0o1777777;

/// One open file of the descriptor table.
#[derive(Debug)]
struct OpenFile {
    file: File,
    /// The path it was opened by, as the script named it — for errors.
    path: String,
}

/// The descriptor table: what `openSync` handed out and not yet given
/// back. It lives in the host, one per engine.
#[derive(Default, Debug)]
pub(crate) struct FdTable {
    next: u32,
    files: HashMap<u32, OpenFile>,
}

/// The first descriptor `openSync` hands out: 0, 1 and 2 are the
/// standard streams, as in Node.
const FIRST_DESCRIPTOR: u32 = 3;

impl FdTable {
    fn open(&mut self, file: File, path: String) -> u32 {
        let slot = FIRST_DESCRIPTOR + self.next;
        self.next += 1;
        let _replaced = self.files.insert(slot, OpenFile { file, path });
        slot
    }

    fn take(&mut self, fd: i64) -> Result<OpenFile, FsError> {
        let fd = u32::try_from(fd).map_err(|_| bad_fd(fd, SYS_CLOSE))?;
        self.files
            .remove(&fd)
            .ok_or_else(|| bad_fd(i64::from(fd), SYS_CLOSE))
    }

    fn with<R>(
        &mut self,
        fd: i64,
        syscall: &'static str,
        work: impl FnOnce(&mut OpenFile) -> io::Result<R>,
    ) -> Result<R, FsError> {
        let fd = u32::try_from(fd).map_err(|_| bad_fd(fd, syscall))?;
        let open = self
            .files
            .get_mut(&fd)
            .ok_or_else(|| bad_fd(i64::from(fd), syscall))?;
        work(open).map_err(|e| io_error(e, syscall, &open.path))
    }
}

/// An error as Node throws it (#24): `code`, `errno`, `syscall`, `path`
/// — and `dest` for a copy or a rename.
struct FsError {
    code: &'static str,
    errno: Option<i64>,
    syscall: &'static str,
    path: String,
    dest: Option<String>,
    /// Node's message, built by the maker of the error.
    message: String,
}

/// An `errno`'s name and reason, Node's words.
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
fn errno_words(errno: i32) -> (&'static str, &'static str) {
    ERRNO_WORDS
        .iter()
        .find(|(known, _, _)| *known == errno)
        .map(|(_, code, reason)| (*code, *reason))
        .unwrap_or((UNKNOWN_CODE, UNKNOWN_REASON))
}

/// An `errno` as Node names it, with libuv's negative numbering and
/// Node's message.
fn from_errno(errno: i32, syscall: &'static str, path: &str) -> FsError {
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
fn io_error(error: io::Error, syscall: &'static str, path: &str) -> FsError {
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

/// A bad descriptor, as Node reports one.
fn bad_fd(fd: i64, syscall: &'static str) -> FsError {
    let _ = syscall;
    FsError {
        code: BAD_DESCRIPTOR_CODE,
        errno: Some(-i64::from(libc::EBADF)),
        syscall: SYS_CLOSE,
        path: fd.to_string(),
        dest: None,
        message: format!("EBADF: bad file descriptor, {syscall} {fd}"),
    }
}

/// An error for two paths, Node's message shape.
fn both_paths(errno: i32, syscall: &'static str, path: &str, dest: &str) -> FsError {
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
fn with_dest(mut error: FsError, dest: &str) -> FsError {
    error.dest = Some(dest.to_string());
    error
}

/// The data argument was neither a string nor an array of numbers.
fn not_data() -> FsError {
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
fn not_a_path(what: &str) -> FsError {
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
fn not_a_number(what: &str) -> FsError {
    FsError {
        code: INVALID_ARG_CODE,
        errno: None,
        syscall: SYS_OPEN,
        path: String::new(),
        dest: None,
        message: format!("The {what:?} argument must be of type number"),
    }
}

/// The data of a write, as the script gave it: a string, or an array
/// of numbers.
enum Content {
    Text(String),
    Bytes(Vec<u8>),
}

impl Content {
    /// The bytes of the content.
    fn bytes(&self) -> &[u8] {
        match self {
            Content::Text(text) => text.as_bytes(),
            Content::Bytes(bytes) => bytes,
        }
    }
}

/// Read argument `index` of a call, when it is a string.
fn text(heap: &mut Heap, args: &Args, index: usize) -> Option<String> {
    vm::StringRef::try_from(heap, args.get_handle(heap, index).as_tagged(heap))
        .map(|string| string.to_rust_string(heap))
}

/// Read argument `index` of a call, when it is a whole number.
fn number(heap: &mut Heap, args: &Args, index: usize) -> Option<i64> {
    args.get_handle(heap, index).as_tagged(heap).to_i64()
}

/// Throw `error` into the script: the error object becomes the
/// exception, with Node's properties on it.
fn throw<'a>(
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

/// A fresh plain object, `Object.prototype` behind it.
fn plain_object<'s>(vm: &VM, heap: &mut Heap, scope: &'s HandleScope<'_>) -> Handle<'s, Object> {
    let map = heap.allocate_handle::<Map>(
        MapInit {
            kind: MapKind::OBJECT.union(MapKind::EXTENDABLE),
            value_slot_count: 0,
            descriptors: &[],
            prototype: vm.known().object_prototype.get_handle(heap, scope).erase(),
        },
        scope,
    );
    scope.handle(heap.new_object(scope, map, HandleSlice::EMPTY))
}

/// Define a string-valued property on `object`.
fn set_string(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: &str,
) {
    let interned = vm.interner().intern_str(heap, scope, value);
    let property = name_handle(vm, heap, scope, name);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(scope.handle(interned.as_tagged(heap).erase())),
    )
    .expect("the object is extendable");
}

/// Define a number-valued property on `object`.
fn set_number(
    vm: &VM,
    heap: &mut Heap,
    scope: &HandleScope<'_>,
    object: Handle<'_, Object>,
    name: &str,
    value: i64,
) {
    let property = name_handle(vm, heap, scope, name);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        object,
        property,
        PropertyDescriptor::data(scope.handle(Smi::new(value).into_tagged())),
    )
    .expect("the object is extendable");
}

/// The interned name of a property, as `define_own_property` takes it.
fn name_handle<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
    name: &str,
) -> Handle<'s, vm::SlotName> {
    let interned = vm.interner().intern_str(heap, scope, name);
    scope.handle(interned.as_tagged(heap).erase().as_name())
}

/// The path argument of a call, as the script named it.
fn path_argument(heap: &mut Heap, args: &Args) -> Result<String, FsError> {
    text(heap, args, 0).ok_or_else(|| not_a_path(ARGUMENT_PATH))
}

/// The content argument of a write: a string, or an array of numbers.
fn content(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<Content, FsError> {
    if let Some(text) = text(heap, args, index) {
        return Ok(Content::Text(text));
    }
    // an array of numbers
    state
        .handle_scope(|scope| {
            let value = args.get_handle(heap, index).as_tagged(heap);
            let array = scope.cast::<Object>(heap, value)?;
            let length = array_length(vm, heap, state, &scope, array)?;
            let mut bytes = Vec::new();
            for i in 0..length {
                let byte = array_element(vm, heap, state, &scope, array, i)?.to_i64()?;
                if !BYTE_RANGE.contains(&byte) {
                    return None;
                }
                bytes.push(byte as u8);
            }
            Some(Content::Bytes(bytes))
        })
        .ok_or(not_data())
}

/// The array's length, when the value is an array.
fn array_length<'h>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &HandleScope<'_>,
    array: Handle<'_, Object>,
) -> Option<i64> {
    let name = name_handle(vm, heap, scope, LENGTH_PROPERTY);
    Object::get_property(
        vm,
        heap,
        state,
        array.erase(),
        array.erase(),
        name.erase(),
        false,
    )
    .ok()
    .and_then(|len| len.to_i64())
}

/// The array's element `i`, as a value.
fn array_element<'h>(
    vm: &'h VM,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &HandleScope<'_>,
    array: Handle<'_, Object>,
    i: i64,
) -> Option<Tagged<'h, Value>> {
    let digits = i.to_string();
    let name = name_handle(vm, heap, scope, &digits);
    Object::get_property(
        vm,
        heap,
        state,
        array.erase(),
        array.erase(),
        name.erase(),
        false,
    )
    .ok()
}

/// The encoding argument of a read: a string, or an object's
/// `encoding`. An encoding answers a string; no encoding answers the
/// byte array.
fn encoding(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<bool, FsError> {
    if text(heap, args, index).is_some() {
        return Ok(true);
    }
    if args.len() <= index {
        return Ok(false);
    }
    state
        .handle_scope(|scope| {
            let value = args.get_handle(heap, index).as_tagged(heap);
            let options = scope.cast::<Object>(heap, value)?;
            let name = name_handle(vm, heap, &scope, ENCODING_PROPERTY);
            let property = Object::get_property(
                vm,
                heap,
                state,
                options.erase(),
                options.erase(),
                name.erase(),
                false,
            )
            .ok()?;
            // the property is a string when an encoding is named; the
            // shared borrow answers whether it is one
            let rooted = scope.handle(property);
            vm::StringRef::try_from(&*heap, rooted.as_tagged(heap)).map(|_| true)
        })
        .ok_or_else(|| not_a_path(ARGUMENT_OPTIONS))
}

/// A flag of the options argument: `options.name`.
fn option_flag(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
    flag: &str,
) -> bool {
    if args.len() <= index {
        return false;
    }
    state.handle_scope(|scope| {
        let value = args.get_handle(heap, index).as_tagged(heap);
        let Some(options) = scope.cast::<Object>(heap, value) else {
            return false;
        };
        // the boolean's word is read before the mutable property read
        let truth = vm.known().true_object.get(heap).raw();
        let name = name_handle(vm, heap, &scope, flag);
        Object::get_property(
            vm,
            heap,
            state,
            options.erase(),
            options.erase(),
            name.erase(),
            false,
        )
        .ok()
        .map(|value| truthy(truth, value))
        .unwrap_or(false)
    })
}

/// Whether a property value answers true: the boolean object's word,
/// or a nonzero number.
fn truthy(truth: Value, value: Tagged<'_, Value>) -> bool {
    if let Some(number) = value.to_i64() {
        return number != 0;
    }
    value == truth
}

/// The flags argument: a string like `w+`, or a number built from the
/// `O_*` constants.
fn open_flags(heap: &mut Heap, args: &Args, index: usize) -> Result<OpenFlags, FsError> {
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
struct OpenFlags {
    read: bool,
    write: bool,
    create: bool,
    truncate: bool,
    append: bool,
    create_new: bool,
}

/// Node's string flags, as they spell out.
fn parse_flags(flags: &str) -> OpenFlags {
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
                parsed.truncate = true;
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
fn bits_flags(bits: i64) -> OpenFlags {
    OpenFlags {
        read: bits & i64::from(libc::O_RDWR) != 0 || bits & i64::from(libc::O_WRONLY) == 0,
        write: bits & i64::from(libc::O_WRONLY) != 0 || bits & i64::from(libc::O_RDWR) != 0,
        create: bits & i64::from(libc::O_CREAT) != 0,
        truncate: bits & i64::from(libc::O_TRUNC) != 0,
        append: bits & i64::from(libc::O_APPEND) != 0,
        create_new: bits & i64::from(libc::O_CREAT) != 0 && bits & i64::from(libc::O_EXCL) != 0,
    }
}

/// The flags as `OpenOptions`.
fn open_options(flags: &OpenFlags) -> OpenOptions {
    let mut options = OpenOptions::new();
    let opened = options
        .read(flags.read || !flags.write)
        .write(flags.write)
        .append(flags.append)
        .truncate(flags.truncate && !flags.append);
    if flags.create_new {
        let _set = opened.create_new(true);
    } else {
        let _set = opened.create(flags.create);
    }
    options
}

/// Install the `fs` global (#24): the functions, the constants, and the
/// `Stats`/`Dirent` constructors.
pub(crate) fn install(
    vm: &VM,
    thread: &mut Thread,
    scope: &HandleScope<'_>,
    indices: [NativeIndex; FUNCTION_COUNT],
) {
    let heap = thread.heap();
    let fs = plain_object(vm, heap, scope);
    for (entry, index) in std::iter::zip(FUNCTIONS, indices) {
        let function = Object::native_function(heap, scope, index, entry.arity);
        let property = name_handle(vm, heap, scope, entry.name);
        let _defined = Object::define_own_property_ordinary(
            heap,
            scope,
            fs,
            property,
            PropertyDescriptor::method(function.erase()),
        )
        .expect("install the fs function");
    }
    // fs.constants
    let constants = plain_object(vm, heap, scope);
    for (name, value) in CONSTANTS {
        let property = name_handle(vm, heap, scope, name);
        let _defined = Object::define_own_property_ordinary(
            heap,
            scope,
            constants,
            property,
            PropertyDescriptor::data(scope.handle(Smi::new(value).into_tagged())),
        )
        .expect("install the fs constant");
    }
    let constants_property = name_handle(vm, heap, scope, CONSTANTS_PROPERTY);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        fs,
        constants_property,
        PropertyDescriptor::data(constants.erase()),
    )
    .expect("install fs.constants");

    // `fs` on the global, as `console` is
    let global = vm.known().global_object.get_handle(heap, scope);
    let fs_property = name_handle(vm, heap, scope, FS_GLOBAL);
    let _defined = Object::define_own_property_ordinary(
        heap,
        scope,
        global,
        fs_property,
        PropertyDescriptor::data(fs.erase()),
    )
    .expect("install the fs global");
}

// ── the host functions ────────────────────────────────────────────
// Each one reads its arguments, does its file-system work, and answers
// or throws.

/// `accessSync(path[, mode])`: undefined, or an error if the mode is
/// refused.
fn access<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = number(heap, &args, SECOND_ARGUMENT).unwrap_or(0);
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let ask = mode as i32;
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // flags are constants.
    let ok = unsafe { libc::faccessat(libc::AT_FDCWD, path_ptr, ask, 0) } == 0;
    if ok {
        undefined(vm, heap)
    } else {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::ENOENT);
        throw(vm, heap, state, from_errno(errno, SYS_ACCESS, &path))
    }
}

/// `appendFileSync(path, data)`.
fn append_file<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new().append(true).create(true).open(&path)?;
        io::Write::write_all(&mut file, content.bytes())
    };
    match write() {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    }
}

/// `chmodSync(path, mode)`.
fn chmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = match number(heap, &args, SECOND_ARGUMENT) {
        Some(mode) => mode,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_MODE)),
    };
    let set = || -> io::Result<()> {
        let metadata = std::fs::metadata(&path)?;
        let mut permissions = metadata.permissions();
        permissions.set_mode(mode as u32);
        std::fs::set_permissions(&path, permissions)
    };
    match set() {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_CHMOD, &path)),
    }
}

/// `chownSync(path, uid, gid)`.
fn chown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let (uid, gid) = match (
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(uid), Some(gid)) => (uid, gid),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_UID)),
    };
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let owner = uid as u32;
    let group = gid as u32;
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // ids were range-checked into `uid_t`'s u32 by the cast.
    let set = unsafe { libc::chown(path_ptr, owner, group) };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM);
        throw(vm, heap, state, from_errno(errno, SYS_CHOWN, &path))
    }
}

/// `copyFileSync(src, dest[, mode])`: `COPYFILE_EXCL` refuses to
/// overwrite.
fn copy_file<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let src = match path_argument(heap, &args) {
        Ok(src) => src,
        Err(error) => return throw(vm, heap, state, error),
    };
    let dest = match text(heap, &args, SECOND_ARGUMENT) {
        Some(dest) => dest,
        None => return throw(vm, heap, state, not_a_path(ARGUMENT_DEST)),
    };
    let mode = number(heap, &args, THIRD_ARGUMENT).unwrap_or(DEFAULT_COPY_MODE);
    if mode & COPYFILE_EXCL != 0 && Path::new(&dest).exists() {
        return throw(
            vm,
            heap,
            state,
            both_paths(libc::EEXIST, SYS_COPYFILE, &src, &dest),
        );
    }
    match std::fs::copy(&src, &dest) {
        Ok(_copied) => undefined(vm, heap),
        Err(e) => {
            let error = io_error(e, SYS_COPYFILE, &src);
            throw(vm, heap, state, with_dest(error, &dest))
        }
    }
}

/// `existsSync(path)`: a boolean, never an error.
fn exists<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx { vm, heap, .. } = ctx;
    let path = text(heap, &args, 0).unwrap_or_default();
    boolean(vm, heap, Path::new(&path).exists())
}

/// `openSync(path, flags[, mode])`: a descriptor.
fn open<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let flags = match open_flags(heap, &args, SECOND_ARGUMENT) {
        Ok(flags) => flags,
        Err(error) => return throw(vm, heap, state, error),
    };
    let file = match open_options(&flags).open(&path) {
        Ok(file) => file,
        Err(e) => return throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    };
    let fd = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .open(file, path);
    state.handle_scope(|scope| {
        let value = scope.handle(Smi::new(i64::from(fd)).into_tagged());
        value.as_tagged(heap).erase()
    })
}

/// `readFileSync(path[, options])`: a string with an encoding, the
/// bytes as an array of numbers without one.
fn read_file<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) => return throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    };
    match encoding(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(true) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            state.handle_scope(|scope| {
                let interned = vm.interner().intern_str(heap, &scope, &text);
                interned.as_tagged(heap).erase()
            })
        }
        Ok(false) => state.handle_scope(|scope| {
            let values: Vec<Tagged<'static, Value>> = bytes
                .iter()
                .map(|byte| Smi::new(i64::from(*byte)).into_tagged())
                .collect();
            let staged = scope.stage(&values);
            let array = heap.new_array(&scope, staged);
            array.erase()
        }),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `truncateSync(path, len)`.
fn truncate<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let len = number(heap, &args, SECOND_ARGUMENT).unwrap_or(0);
    let set = || -> io::Result<()> {
        let file = OpenOptions::new().write(true).open(&path)?;
        file.set_len(len as u64)
    };
    match set() {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_TRUNCATE, &path)),
    }
}

/// `unlinkSync(path)`.
fn unlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::remove_file(&path) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_UNLINK, &path)),
    }
}

/// `utimesSync(path, atime, mtime)`: whole seconds.
fn utimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let (atime, mtime) = match (
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(atime), Some(mtime)) => (atime, mtime),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_ATIME)),
    };
    let c = cstring(&path);
    let times = [seconds(atime), seconds(mtime)];
    let path_ptr = c.as_ptr();
    let times_ptr = times.as_ptr();
    // SAFETY: `path_ptr` and `times_ptr` are `c`'s and `times`' own
    // bytes, both alive across the call; the flags are constants.
    let set = unsafe { libc::utimensat(libc::AT_FDCWD, path_ptr, times_ptr, 0) };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM);
        throw(vm, heap, state, from_errno(errno, SYS_UTIMES, &path))
    }
}

/// `writeFileSync(path, data)`.
fn write_file<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        io::Write::write_all(&mut file, content.bytes())
    };
    match write() {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    }
}

/// `mkdirSync(path[, options])`: `recursive` makes every level and
/// returns the path; without it an existing directory is `EEXIST`.
fn mkdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let recursive = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION);
    if Path::new(&path).exists() {
        if recursive {
            return undefined(vm, heap);
        }
        return throw(vm, heap, state, from_errno(libc::EEXIST, SYS_MKDIR, &path));
    }
    let make = if recursive {
        std::fs::create_dir_all(&path)
    } else {
        std::fs::create_dir(&path)
    };
    match make {
        Ok(()) if recursive => state.handle_scope(|scope| {
            let interned = vm.interner().intern_str(heap, &scope, &path);
            interned.as_tagged(heap).erase()
        }),
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_MKDIR, &path)),
    }
}

/// `mkdtempSync(prefix)`: the directory's name, made from the prefix
/// with six `X`s at the end.
fn mkdtemp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let prefix = match path_argument(heap, &args) {
        Ok(prefix) => prefix,
        Err(error) => return throw(vm, heap, state, error),
    };
    let template = format!("{prefix}{MKDTEMP_TAIL}");
    let mut c = cstring(&template).into_bytes().into_boxed_slice();
    let tail = c.as_mut_ptr().cast::<libc::c_char>();
    // SAFETY: `tail` is `c`'s own bytes, writable and NUL-terminated by
    // the C string it came from; the call writes the directory's name
    // into the same buffer, which is read back as `c`.
    let made = unsafe { libc::mkdtemp(tail) };
    if made.is_null() {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EACCES);
        return throw(vm, heap, state, from_errno(errno, SYS_MKDTEMP, &prefix));
    }
    let name = String::from_utf8_lossy(&c).into_owned();
    state.handle_scope(|scope| {
        let interned = vm.interner().intern_str(heap, &scope, &name);
        interned.as_tagged(heap).erase()
    })
}

/// `readdirSync(path[, options])`: the names; with `withFileTypes`,
/// `Dirent`s; with `recursive`, the paths below, joined by `/`.
fn readdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let with_types = option_flag(
        vm,
        heap,
        state,
        &args,
        SECOND_ARGUMENT,
        WITH_FILE_TYPES_OPTION,
    );
    let recursive = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION);
    match std::fs::metadata(&path) {
        Ok(metadata) if !metadata.is_dir() => {
            return throw(
                vm,
                heap,
                state,
                from_errno(libc::EISDIR, SYS_SCANDIR, &path),
            )
        }
        Ok(_) => {}
        Err(e) => return throw(vm, heap, state, io_error(e, SYS_SCANDIR, &path)),
    }
    let mut entries = Vec::new();
    if recursive {
        walk(Path::new(&path), "", &mut entries);
    } else {
        match std::fs::read_dir(&path) {
            Ok(children) => {
                for child in children {
                    let Ok(child) = child else { continue };
                    let name = child.file_name().to_string_lossy().into_owned();
                    let mode = mode_of(&child.path());
                    entries.push((name, mode));
                }
            }
            Err(e) => return throw(vm, heap, state, io_error(e, SYS_SCANDIR, &path)),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    state.handle_scope(|scope| {
        let handles: Vec<Handle<'_, Value>> = entries
            .iter()
            .map(|(name, mode)| {
                if with_types {
                    let one = dirent(vm, heap, &scope, name, *mode);
                    scope.handle(one.as_tagged(heap).erase())
                } else {
                    let interned = vm.interner().intern_str(heap, &scope, name);
                    scope.handle(interned.as_tagged(heap).erase())
                }
            })
            .collect();
        let staged = scope.stage_handles(&handles);
        let array = heap.new_array(&scope, staged);
        array.erase()
    })
}

/// `rmdirSync(path)`: an empty directory.
fn rmdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::remove_dir(&path) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_RMDIR, &path)),
    }
}

/// `rmSync(path[, options])`: `force` ignores a missing path,
/// `recursive` removes a tree.
fn rm<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let force = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, FORCE_OPTION);
    let recursive = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION);
    let remove = if recursive {
        std::fs::remove_dir_all(&path)
    } else {
        remove_one(Path::new(&path))
    };
    match remove {
        Ok(()) => undefined(vm, heap),
        Err(e) if force && e.kind() == io::ErrorKind::NotFound => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_RM, &path)),
    }
}

/// Remove one path as `rmSync` does without `recursive`: a file
/// unlinks, an empty directory rmdirs, a full directory answers
/// `ENOTEMPTY` — Node's own line.
fn remove_one(path: &Path) -> io::Result<()> {
    if let Err(e) = std::fs::remove_file(path) {
        if e.raw_os_error() != Some(libc::EISDIR) {
            return Err(e);
        }
        let full = std::fs::read_dir(path)?.next().is_some();
        if full {
            return Err(io::Error::from_raw_os_error(libc::ENOTEMPTY));
        }
        return std::fs::remove_dir(path);
    }
    Ok(())
}

/// `cpSync(src, dest[, options])`: a file, or a tree with `recursive`.
fn cp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let src = match path_argument(heap, &args) {
        Ok(src) => src,
        Err(error) => return throw(vm, heap, state, error),
    };
    let dest = match text(heap, &args, SECOND_ARGUMENT) {
        Some(dest) => dest,
        None => return throw(vm, heap, state, not_a_path(ARGUMENT_DEST)),
    };
    let recursive = option_flag(vm, heap, state, &args, THIRD_ARGUMENT, RECURSIVE_OPTION);
    let src_path = PathBuf::from(&src);
    let copy = || -> io::Result<()> {
        if src_path.is_dir() {
            if !recursive {
                return Err(io::Error::from_raw_os_error(libc::EISDIR));
            }
            copy_tree(&src_path, Path::new(&dest))
        } else {
            std::fs::copy(&src, &dest).map(|_copied| ())
        }
    };
    match copy() {
        Ok(()) => undefined(vm, heap),
        Err(e) => {
            let error = io_error(e, SYS_CP, &src);
            throw(vm, heap, state, with_dest(error, &dest))
        }
    }
}

/// `linkSync(existing, newpath)`: a hard link.
fn link<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let existing = match path_argument(heap, &args) {
        Ok(existing) => existing,
        Err(error) => return throw(vm, heap, state, error),
    };
    let newpath = match text(heap, &args, SECOND_ARGUMENT) {
        Some(newpath) => newpath,
        None => return throw(vm, heap, state, not_a_path(ARGUMENT_NEWPATH)),
    };
    match std::fs::hard_link(&existing, &newpath) {
        Ok(()) => undefined(vm, heap),
        Err(e) => {
            let error = io_error(e, SYS_LINK, &existing);
            throw(vm, heap, state, with_dest(error, &newpath))
        }
    }
}

/// `lchmodSync(path, mode)`: Linux has no such call — Node answers
/// `ENOSYS`, and so does this.
fn lchmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    throw(vm, heap, state, from_errno(libc::ENOSYS, SYS_LCHMOD, &path))
}

/// `lchownSync(path, uid, gid)`.
fn lchown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let (uid, gid) = match (
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(uid), Some(gid)) => (uid, gid),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_UID)),
    };
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let owner = uid as u32;
    let group = gid as u32;
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // ids were range-checked into `uid_t`'s u32 by the cast.
    let set = unsafe { libc::lchown(path_ptr, owner, group) };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM);
        throw(vm, heap, state, from_errno(errno, SYS_LCHOWN, &path))
    }
}

/// `lutimesSync(path, atime, mtime)`: the times of the link itself.
fn lutimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let (atime, mtime) = match (
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(atime), Some(mtime)) => (atime, mtime),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_ATIME)),
    };
    let c = cstring(&path);
    let times = [seconds(atime), seconds(mtime)];
    let path_ptr = c.as_ptr();
    let times_ptr = times.as_ptr();
    // SAFETY: `path_ptr` and `times_ptr` are `c`'s and `times`' own
    // bytes, both alive across the call; the flags are constants.
    let set = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path_ptr,
            times_ptr,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM);
        throw(vm, heap, state, from_errno(errno, SYS_LUTIMES, &path))
    }
}

/// `readlinkSync(path)`: where the link points.
fn readlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::read_link(&path) {
        Ok(target) => {
            let target = target.to_string_lossy().into_owned();
            state.handle_scope(|scope| {
                let interned = vm.interner().intern_str(heap, &scope, &target);
                interned.as_tagged(heap).erase()
            })
        }
        Err(e) => throw(vm, heap, state, io_error(e, SYS_READLINK, &path)),
    }
}

/// `realpathSync(path)`: the absolute path with every link resolved.
fn realpath<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::canonicalize(&path) {
        Ok(real) => {
            let real = real.to_string_lossy().into_owned();
            state.handle_scope(|scope| {
                let interned = vm.interner().intern_str(heap, &scope, &real);
                interned.as_tagged(heap).erase()
            })
        }
        Err(e) => throw(vm, heap, state, io_error(e, SYS_REALPATH, &path)),
    }
}

/// `symlinkSync(target, path)`.
fn symlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let target = match path_argument(heap, &args) {
        Ok(target) => target,
        Err(error) => return throw(vm, heap, state, error),
    };
    let path = match text(heap, &args, SECOND_ARGUMENT) {
        Some(path) => path,
        None => return throw(vm, heap, state, not_a_path(ARGUMENT_PATH)),
    };
    match std::os::unix::fs::symlink(&target, &path) {
        Ok(()) => undefined(vm, heap),
        Err(e) => {
            let error = io_error(e, SYS_SYMLINK, &target);
            throw(vm, heap, state, with_dest(error, &path))
        }
    }
}

/// `lstatSync(path)`: the metadata of the link itself.
fn lstat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => stats_object(vm, heap, state, &metadata),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_LSTAT, &path)),
    }
}

/// `statSync(path)`.
fn stat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::metadata(&path) {
        Ok(metadata) => stats_object(vm, heap, state, &metadata),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_STAT, &path)),
    }
}

/// `statfsSync(path)`: the file system the path is on.
fn statfs<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mut raw = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let raw_ptr = raw.as_mut_ptr();
    // SAFETY: `path_ptr` is `c`'s own bytes and `raw_ptr` points at
    // `raw`'s uninitialized `statfs`, both alive across the call; the
    // kernel fills the whole struct on success, which the return says.
    let filled = unsafe { libc::statfs(path_ptr, raw_ptr) };
    if filled != 0 {
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::ENOENT);
        return throw(vm, heap, state, from_errno(errno, SYS_STATFS, &path));
    }
    // SAFETY: the call above returned 0, so the kernel initialized
    // every field of `raw`.
    let raw = unsafe { raw.assume_init() };
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        set_number(vm, heap, &scope, object, BSIZE_PROPERTY, raw.f_bsize);
        set_number(
            vm,
            heap,
            &scope,
            object,
            BLOCKS_PROPERTY,
            raw.f_blocks as i64,
        );
        set_number(vm, heap, &scope, object, BFREE_PROPERTY, raw.f_bfree as i64);
        set_number(
            vm,
            heap,
            &scope,
            object,
            BAVAIL_PROPERTY,
            raw.f_bavail as i64,
        );
        set_number(vm, heap, &scope, object, FILES_PROPERTY, raw.f_files as i64);
        set_number(vm, heap, &scope, object, FFREE_PROPERTY, raw.f_ffree as i64);
        object.as_tagged(heap).erase()
    })
}

/// `closeSync(fd)`.
fn close<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let fd = match number(heap, &args, 0) {
        Some(fd) => fd,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let taken = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take(fd);
    match taken {
        Ok(_file) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `fchmodSync(fd, mode)`.
fn fchmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let (fd, mode) = match (number(heap, &args, 0), number(heap, &args, SECOND_ARGUMENT)) {
        (Some(fd), Some(mode)) => (fd, mode),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let result = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FCHMOD, |open| {
            let mut permissions = open.file.metadata()?.permissions();
            permissions.set_mode(mode as u32);
            open.file.set_permissions(permissions)
        });
    match result {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `fchownSync(fd, uid, gid)`.
fn fchown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let (fd, uid, gid) = match (
        number(heap, &args, 0),
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(fd), Some(uid), Some(gid)) => (fd, uid, gid),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let raw = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FCHOWN, |open| {
            let raw = open.file.as_raw_fd();
            let owner = uid as u32;
            let group = gid as u32;
            // SAFETY: `raw` is the descriptor the table lent, and the
            // ids were range-checked into `uid_t`'s u32 by the cast.
            let set = unsafe { libc::fchown(raw, owner, group) };
            if set == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    match raw {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `fdatasyncSync(fd)`.
fn fdatasync<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    descriptor_sync(ctx, args, SYS_FDATASYNC, |file| file.sync_data())
}

/// `fsyncSync(fd)`.
fn fsync<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    descriptor_sync(ctx, args, SYS_FSYNC, |file| file.sync_all())
}

/// `fstatSync(fd)`.
fn fstat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let fd = match number(heap, &args, 0) {
        Some(fd) => fd,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let metadata = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FSTAT, |open| open.file.metadata());
    match metadata {
        Ok(metadata) => stats_object(vm, heap, state, &metadata),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `ftruncateSync(fd, len)`.
fn ftruncate<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let (fd, len) = match (number(heap, &args, 0), number(heap, &args, SECOND_ARGUMENT)) {
        (Some(fd), Some(len)) => (fd, len),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let result = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FTRUNCATE, |open| open.file.set_len(len as u64));
    match result {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `futimesSync(fd, atime, mtime)`.
fn futimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let (fd, atime, mtime) = match (
        number(heap, &args, 0),
        number(heap, &args, SECOND_ARGUMENT),
        number(heap, &args, THIRD_ARGUMENT),
    ) {
        (Some(fd), Some(atime), Some(mtime)) => (fd, atime, mtime),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let times = [seconds(atime), seconds(mtime)];
    let result = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FUTIMES, |open| {
            let raw = open.file.as_raw_fd();
            let times_ptr = times.as_ptr();
            // SAFETY: `raw` is the descriptor the table lent, and
            // `times_ptr` is `times`' own bytes, alive across the call.
            let set = unsafe { libc::futimens(raw, times_ptr) };
            if set == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    match result {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `writeSync(fd, data[, position])`: how many bytes went out.
fn write<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let fd = match number(heap, &args, 0) {
        Some(fd) => fd,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let position = number(heap, &args, THIRD_ARGUMENT);
    let written = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_WRITE, |open| {
            if let Some(position) = position {
                let _moved = open.file.seek(SeekFrom::Start(position as u64))?;
            }
            io::Write::write_all(&mut open.file, content.bytes())?;
            Ok(content.bytes().len())
        });
    match written {
        Ok(written) => state.handle_scope(|scope| {
            let value = scope.handle(Smi::new(written as i64).into_tagged());
            value.as_tagged(heap).erase()
        }),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `fs.Stats()`: a blank one, every field zero, the methods on it.
fn stats_class<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        for &(name, value) in STATS_FIELDS {
            set_number(vm, heap, &scope, object, name, value);
        }
        attach_methods(vm, heap, &scope, object);
        object.as_tagged(heap).erase()
    })
}

/// `fs.Dirent()`: a blank one.
fn dirent_class<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let one = dirent(vm, heap, &scope, "", 0);
        one.as_tagged(heap).erase()
    })
}

/// The shared shape of `fsyncSync` and `fdatasyncSync`.
fn descriptor_sync<'a>(
    ctx: HostCtx<'a>,
    args: Args,
    syscall: &'static str,
    sync: impl Fn(&File) -> io::Result<()>,
) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let fd = match number(heap, &args, 0) {
        Some(fd) => fd,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let result = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, syscall, |open| sync(&open.file));
    match result {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

// ── Stats, Dirent, and their methods ─────────────────────────────

/// The numeric fields of a blank `Stats`.
const STATS_FIELDS: &[(&str, i64)] = &[
    ("dev", 0),
    ("ino", 0),
    ("mode", 0),
    ("nlink", 0),
    ("uid", 0),
    ("gid", 0),
    ("rdev", 0),
    ("size", 0),
    ("blksize", 0),
    ("blocks", 0),
    ("atimeMs", 0),
    ("mtimeMs", 0),
    ("ctimeMs", 0),
    ("birthtimeMs", 0),
];

/// A `Stats` object: the metadata's fields, the methods. On Linux the
/// birth time is the change time — the kernel gives no other.
fn stats_object<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    metadata: &Metadata,
) -> Tagged<'a, Value> {
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        set_number(
            vm,
            heap,
            &scope,
            object,
            DEV_PROPERTY,
            metadata.dev() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            INO_PROPERTY,
            metadata.ino() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            MODE_PROPERTY,
            i64::from(metadata.mode() & MODE_FULL),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            NLINK_PROPERTY,
            metadata.nlink() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            UID_PROPERTY,
            i64::from(metadata.uid()),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            GID_PROPERTY,
            i64::from(metadata.gid()),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            RDEV_PROPERTY,
            metadata.rdev() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            SIZE_PROPERTY,
            metadata.size() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            BLKSIZE_PROPERTY,
            metadata.blksize() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            BLOCKS_PROPERTY,
            metadata.blocks() as i64,
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            ATIME_MS_PROPERTY,
            milliseconds(metadata.atime()),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            MTIME_MS_PROPERTY,
            milliseconds(metadata.mtime()),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            CTIME_MS_PROPERTY,
            milliseconds(metadata.ctime()),
        );
        set_number(
            vm,
            heap,
            &scope,
            object,
            BIRTHTIME_MS_PROPERTY,
            milliseconds(metadata.ctime()),
        );
        attach_methods(vm, heap, &scope, object);
        object.as_tagged(heap).erase()
    })
}

/// One `Dirent`: the name, the mode, and the methods.
fn dirent<'s>(
    vm: &VM,
    heap: &mut Heap,
    scope: &'s HandleScope<'_>,
    name: &str,
    mode: u32,
) -> Handle<'s, Object> {
    let object = plain_object(vm, heap, scope);
    set_string(vm, heap, scope, object, NAME_PROPERTY, name);
    set_number(vm, heap, scope, object, MODE_PROPERTY, i64::from(mode));
    attach_methods(vm, heap, scope, object);
    object
}

/// The methods on a `Stats` or a `Dirent` instance: the shared
/// natives, fresh function objects per instance.
fn attach_methods(vm: &VM, heap: &mut Heap, scope: &HandleScope<'_>, object: Handle<'_, Object>) {
    let indices = vm.runtime::<Host>().method_indices();
    for (entry, index) in std::iter::zip(METHODS, indices) {
        let function = Object::native_function(heap, scope, index, entry.arity);
        let property = name_handle(vm, heap, scope, entry.name);
        let _defined = Object::define_own_property_ordinary(
            heap,
            scope,
            object,
            property,
            PropertyDescriptor::method(function.erase()),
        )
        .expect("the instance is extendable");
    }
}

/// The mode a path's own type gives it, for a `Dirent`.
fn mode_of(path: &Path) -> u32 {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata.mode() & MODE_TYPE_MASK,
        Err(_) => NO_MODE,
    }
}

/// The `mode` test methods, one shape: read the `mode` property off
/// the receiver, test its type bits.
fn mode_check<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, kind: u32) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    state.handle_scope(|scope| {
        let receiver = call.receiver.as_tagged(heap);
        let Some(object) = scope.cast::<Object>(heap, receiver) else {
            return boolean(vm, heap, false);
        };
        let name = name_handle(vm, heap, &scope, MODE_PROPERTY);
        let mode = Object::get_property(
            vm,
            heap,
            state,
            object.erase(),
            object.erase(),
            name.erase(),
            false,
        )
        .ok()
        .and_then(|value| value.to_i64())
        .map(|mode| (mode as u32) & MODE_TYPE_MASK)
        .unwrap_or(0);
        boolean(vm, heap, mode == kind)
    })
}

fn is_file<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_FILE)
}

fn is_directory<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_DIRECTORY)
}

fn is_symbolic_link<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_LINK)
}

fn is_block_device<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_BLOCK)
}

fn is_character_device<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_CHARACTER)
}

fn is_fifo<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_FIFO)
}

fn is_socket<'a>(ctx: HostCtx<'a>, call: CallInfo<'_>, _args: Args) -> Tagged<'a, Value> {
    mode_check(ctx, call, MODE_SOCKET)
}

// ── the small helpers ────────────────────────────────────────────

/// The undefined value.
fn undefined<'a>(vm: &VM, heap: &'a mut Heap) -> Tagged<'a, Value> {
    vm.known().undefined.get(heap).erase()
}

/// A boolean value.
fn boolean<'a>(vm: &VM, heap: &'a mut Heap, value: bool) -> Tagged<'a, Value> {
    if value {
        vm.known().true_object.get(heap).erase()
    } else {
        vm.known().false_object.get(heap).erase()
    }
}

/// A path as the C string the C calls take.
fn cstring(path: &str) -> CString {
    CString::new(path).unwrap_or_default()
}

/// A whole number of seconds as the time the C calls take.
fn seconds(value: i64) -> libc::timespec {
    libc::timespec {
        tv_sec: value,
        tv_nsec: 0,
    }
}

/// A mode nobody can read: the fallback when the metadata cannot.
const NO_MODE: u32 = 0;

/// The milliseconds a second carries.
const MS_PER_SECOND: i64 = 1000;

/// A time in whole seconds since the epoch, as whole milliseconds.
fn milliseconds(seconds: i64) -> i64 {
    seconds.saturating_mul(MS_PER_SECOND)
}

/// Walk a directory tree, collecting the paths below `root`, joined by
/// `/`, with their modes.
fn walk(root: &Path, prefix: &str, entries: &mut Vec<(String, u32)>) {
    let Ok(children) = std::fs::read_dir(root) else {
        return;
    };
    for child in children.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let below = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let mode = mode_of(&child.path());
        entries.push((below.clone(), mode));
        if (mode & MODE_TYPE_MASK) == MODE_DIRECTORY {
            walk(&child.path(), &below, entries);
        }
    }
}

/// Copy a tree.
fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for child in std::fs::read_dir(src)? {
        let child = child?;
        let name = child.file_name();
        let from = child.path();
        let to = dest.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            let _copied = std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}
