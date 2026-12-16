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
//! either. The encodings are Node's own string-answerings: `utf8` and
//! its spellings, `latin1`/`binary`, `ascii`, `hex`, `base64` — the
//! two-byte families (`utf16le` and kin) are outside the subset and
//! refused as unknown, as Node refuses what it does not know.
//!
//! Errors are thrown as Node throws them: an object with `code`,
//! `errno`, `syscall`, `path` (and `dest`, for a copy or a rename),
//! and Node's message — `ENOENT: no such file or directory, open
//! '/x'`. The object is plain, not an `Error` instance: the engine's
//! error classes are not host-constructible with extra properties —
//! the properties are what scripts read.
//!
//! The `Stats` of a `statSync` carries the whole `st_mode` in its
//! `mode` property — type and permission bits, as Node's does — and
//! its methods are one native each, reading the type bits off the
//! `mode` they find on their receiver; a `Dirent` carries its type in
//! its `mode` the same way, so the two share the methods, and its
//! `name` is the basename with the directory in `path`, as Node's is.
//!
//! What Node itself does not carry on Linux is not carried either:
//! there is no `lchmodSync`. The Buffer-shaped signatures are the
//! subset's own: `readSync(fd, len[, position])` answers the bytes as
//! an array and `writeSync(fd, data[, position])` takes them — the
//! engine has no Buffer to fill.

use std::ffi::CString;

use vm::{
    HandleScope, Heap, NativeFn, NativeIndex, Object, PropertyDescriptor, Smi, Tagged, Thread,
    Value, VM,
};

mod args;
mod clone;
mod copy;
mod descriptors;
mod errors;
mod flags;
mod natives;
mod objects;
mod table;
mod tree;
/// The script's values as Node reads them when it checks an argument.
mod values;

use self::descriptors::{
    close, fchmod, fchown, fdatasync, fstat, fsync, ftruncate, futimes, read_fd, write,
};
use self::natives::{
    access, append_file, chmod, chown, copy_file, cp, exists, lchown, link, lstat, lutimes, mkdir,
    mkdtemp, open, read_file, readdir, readlink, realpath, rename, rm, rmdir, stat, statfs,
    symlink, truncate, unlink, utimes, write_file,
};
use self::objects::{
    dirent_class, is_block_device, is_character_device, is_directory, is_fifo, is_file, is_socket,
    is_symbolic_link, name_handle, plain_object, stats_class,
};
pub(crate) use self::table::FdTable;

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
const FUNCTION_COUNT: usize = 40;

/// Every function of the `fs` object, grouped as Node's own
/// documentation groups them (#24).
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
    entry("renameSync", 2, || rename),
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
    entry("readSync", 3, || read_fd),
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
const CONSTANT_COUNT: usize = 24;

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
    ("COPYFILE_FICLONE", 2),
    ("COPYFILE_FICLONE_FORCE", 4),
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
/// The encoding a name is read in when none is named.
const UNNAMED_ENCODING: &str = "utf8";
/// The kernel's "now", for a time the call leaves to it.
const TIME_NOW: libc::c_long = libc::UTIME_NOW;
const NONE_LEFT: libc::time_t = 0;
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
const TYPE_PROPERTY: &str = "type";
const DIRENT_PATH_PROPERTY: &str = "path";

const ATIME_MS_PROPERTY: &str = "atimeMs";
const MTIME_MS_PROPERTY: &str = "mtimeMs";
const CTIME_MS_PROPERTY: &str = "ctimeMs";
const BIRTHTIME_MS_PROPERTY: &str = "birthtimeMs";

/// A byte's whole range, as a written value.
const BYTE_RANGE: std::ops::RangeInclusive<i64> = 0..=255;

/// The high bit the `ascii` decoding drops.
const ASCII_MASK: u8 = 0o177;
/// The hex digits that make a byte.
const HEX_DIGITS_PER_BYTE: usize = 2;
/// The base64 digits that make a group of three bytes.
const BASE64_DIGITS_PER_GROUP: usize = 4;
/// The one length of base64 digits left over that makes no byte at all.
const BASE64_DIGITS_MAKING_NOTHING: usize = 1;
/// Base64 stops at its padding.
const BASE64_PAD: u8 = b'=';
/// The last code a character may have and still be ASCII.
const ASCII_LIMIT: u8 = 0o200;
/// The digits of base64, and the two the URL-safe spelling writes for
/// the last of them.
const BASE64_PLUS: u8 = b'+';
const BASE64_SLASH: u8 = b'/';
const URLSAFE_PLUS: u8 = b'-';
const URLSAFE_SLASH: u8 = b'_';
const FLAG_OPTION: &str = "flag";
const MODE_OPTION: &str = "mode";
/// What a create makes a directory with, when no mode rides along.
const DEFAULT_DIR_MODE: u32 = 0o777;
/// Node's code for `cpSync` of a directory without `recursive`.
const DIRECTORY_IS_A_DIRECTORY_CODE: &str = "ERR_FS_EISDIR";

/// The type errors' code, Node's own.
const INVALID_ARG_CODE: &str = "ERR_INVALID_ARG_TYPE";
/// The bad-value errors' code, Node's own.
const INVALID_ARG_VALUE_CODE: &str = "ERR_INVALID_ARG_VALUE";
/// The range errors' code, Node's own.
const OUT_OF_RANGE_CODE: &str = "ERR_OUT_OF_RANGE";
/// The largest `uid`/`gid` the kernel takes, as Node validates it.
const ID_LIMIT: i64 = 4294967295;
/// The numbers a `uid` or a `gid` has, as the script gives them.
const ID_LIMITS: std::ops::RangeInclusive<f64> = UNCHANGED_ID as f64..=ID_LIMIT as f64;
/// The same, as Node's message spells it.
const ID_RANGE_WORDS: &str = ">= -1 && <= 4294967295";
/// The `uid`/`gid` that asks the kernel to change nothing.
const UNCHANGED_ID: i64 = -1;

/// An errno for errors the kernel did not number.
const NO_ERRNO: i32 = 0;

/// The tail `mkdtempSync` fills in: six Xs.
const MKDTEMP_TAIL: &str = "XXXXXX";

/// What `openSync` creates with, when no mode rides along.
const DEFAULT_FILE_MODE: u32 = 0o666;
/// The length a truncate asked without one, and the size nothing has.
const NO_SIZE: i64 = 0;
/// The one mode bit `copyFileSync` knows: refuse an existing target.
const COPYFILE_EXCL: i32 = 1;
/// A copy's mode when none is named.
const NO_MODE: i32 = 0;

/// The options a call reads by name.
const WITH_FILE_TYPES_OPTION: &str = "withFileTypes";
const RECURSIVE_OPTION: &str = "recursive";
const FORCE_OPTION: &str = "force";
const DEREFERENCE_OPTION: &str = "dereference";
/// What Node says to a `copyFileSync` mode it cannot take — its own, short.
/// No bit of a binding's `mode`: what nothing named is.
const DEFAULT_BINDING_MODE: i32 = 0;
/// The `mode` property of an options object, as an error names it.
const OPTION_MODE: &str = "options.mode";
const FLUSH_OPTION: &str = "flush";
/// What a binding's `mode` must be, as `accessSync` and `copyFileSync`
/// name it when it is not.
const BINDING_MODE_MESSAGE: &str = "mode must be int32 or null/undefined";
/// The modes a binding's `mode` may name: the `F_OK`/`R_OK`/… bits, and
/// the `COPYFILE_*` ones.
const BINDING_MODE_RANGE: std::ops::RangeInclusive<i32> = 0..=7;
/// The same, as Node's message spells it.
const BINDING_MODE_RANGE_WORDS: &str = ">= 0 && <= 7";
/// The largest number JavaScript counts exactly, and its range as
/// Node's message spells it.
const SAFE_INTEGER: i64 = 9007199254740991;
const SAFE_RANGE_WORDS: &str = ">= -9007199254740991 && <= 9007199254740991";
/// The encoding that names the bytes themselves, and `utf8`'s other
/// spelling.
const BYTES_ENCODING: &str = "buffer";
const UTF8_DASHED: &str = "utf-8";
/// The units of the two-byte encodings, as they lie in a file.
const BYTES_PER_UNIT: usize = 2;
const PATH_SEPARATOR: &str = "/";
const FILTER_OPTION: &str = "filter";
const VERBATIM_SYMLINKS_OPTION: &str = "verbatimSymlinks";
const ERROR_ON_EXIST_OPTION: &str = "errorOnExist";
const PRESERVE_TIMESTAMPS_OPTION: &str = "preserveTimestamps";
const RETRY_DELAY_OPTION: &str = "retryDelay";
const MAX_RETRIES_OPTION: &str = "maxRetries";
const THROW_IF_NO_ENTRY_OPTION: &str = "throwIfNoEntry";

/// The global the functions ride on.
const FS_GLOBAL: &str = "fs";
const CONSTANTS_PROPERTY: &str = "constants";

const SYS_ACCESS: &str = "access";
const SYS_CHMOD: &str = "chmod";
const SYS_CHOWN: &str = "chown";
const SYS_CLOSE: &str = "close";
const SYS_COPYFILE: &str = "copyfile";
const SYS_CP: &str = "cp";
/// The retrying remover's delays, as Node's defaults name them.
const RETRY_AT_MOST: i64 = 0;
const RETRY_DELAY_NONE: i64 = 0;
const RETRY_DELAY_RANGE: std::ops::RangeInclusive<i64> = 0..=i32::MAX as i64;
const RETRIES_RANGE: std::ops::RangeInclusive<i64> = 0..=u32::MAX as i64;
const RETRY_DELAY_RANGE_WORDS: &str = ">= 0 && <= 2147483647";
const RETRIES_RANGE_WORDS: &str = ">= 0 && <= 4294967295";
const SYS_FCHMOD: &str = "fchmod";
const SYS_FCHOWN: &str = "fchown";
const SYS_FDATASYNC: &str = "fdatasync";
const SYS_FSTAT: &str = "fstat";
const SYS_FSYNC: &str = "fsync";
const SYS_FTRUNCATE: &str = "ftruncate";
const SYS_FUTIME: &str = "futime";
const SYS_LCHOWN: &str = "lchown";
const SYS_LINK: &str = "link";
const SYS_LSTAT: &str = "lstat";
const SYS_LUTIME: &str = "lutime";
const SYS_MKDIR: &str = "mkdir";
const SYS_MKDTEMP: &str = "mkdtemp";
const SYS_OPEN: &str = "open";
const SYS_READ: &str = "read";
const SYS_READLINK: &str = "readlink";
const SYS_RENAME: &str = "rename";
const SYS_RM: &str = "rm";
const SYS_RMDIR: &str = "rmdir";
const SYS_SCANDIR: &str = "scandir";
const SYS_STAT: &str = "stat";
const SYS_STATFS: &str = "statfs";
const SYS_SYMLINK: &str = "symlink";
const SYS_TRUNCATE: &str = "truncate";
const SYS_UNLINK: &str = "unlink";
const SYS_UTIME: &str = "utime";
const SYS_WRITE: &str = "write";

const ARGUMENT_DATA: &str = "data";
const ARGUMENT_ATIME: &str = "atime";
const ARGUMENT_MTIME: &str = "mtime";
const ARGUMENT_OLDPATH: &str = "oldPath";
const ARGUMENT_EXISTING_PATH: &str = "existingPath";
const ARGUMENT_PREFIX: &str = "prefix";
const ARGUMENT_SRC: &str = "src";
const ARGUMENT_TARGET: &str = "target";
const ARGUMENT_DEST: &str = "dest";
const ARGUMENT_FD: &str = "fd";
const ARGUMENT_GID: &str = "gid";
const ARGUMENT_MODE: &str = "mode";
const ARGUMENT_NEWPATH: &str = "newPath";
const ARGUMENT_OPTIONS: &str = "options";
const ARGUMENT_PATH: &str = "path";
const ARGUMENT_FLAGS: &str = "flags";
const ARGUMENT_LEN: &str = "len";
const ARGUMENT_TIME: &str = "time";
/// The times a call sets: the access time and the modification time.
const TIMES_OF_A_CALL: usize = 2;
/// What Node names the types an argument takes, in its type errors.
const PATH_TYPES: &str = "string or an instance of Buffer or URL";
const DATA_TYPES: &str = "string or an instance of Buffer, TypedArray, or DataView";
const NUMBER_TYPE: &str = "number";
/// How a received `undefined` is written.
const SHOWN_UNDEFINED: &str = "undefined";
/// A descriptor's number, as far as Node lets it go.
/// The numbers a descriptor has: as the script gives them, and as
/// they are once read.
const DESCRIPTOR_LIMITS: std::ops::RangeInclusive<f64> = 0.0..=i32::MAX as f64;
const DESCRIPTOR_RANGE: std::ops::RangeInclusive<i64> = 0..=i32::MAX as i64;
const DESCRIPTOR_RANGE_WORDS: &str = ">= 0 && <= 2147483647";
/// A mode's number: the kernel's whole unsigned range.
const MODE_RANGE: std::ops::RangeInclusive<i64> = 0..=u32::MAX as i64;
const MODE_RANGE_WORDS: &str = ">= 0 && <= 4294967295";
/// The base of a mode's string.
const OCTAL: u32 = 8;
const MILLISECONDS_PER_SECOND: f64 = 1e3;
const NANOSECONDS_PER_SECOND: f64 = 1e9;
/// After "type", in a received value's name.
const ARGUMENT_UID: &str = "uid";

/// Which argument of a call holds what (engine.rs's own names).
const FIRST_ARGUMENT: usize = 0;
const SECOND_ARGUMENT: usize = 1;
const THIRD_ARGUMENT: usize = 2;
const FOURTH_ARGUMENT: usize = 3;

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
