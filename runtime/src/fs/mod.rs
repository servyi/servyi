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
    Handle, HandleScope, Heap, NativeFn, NativeIndex, Object, PropertyDescriptor, Smi, Tagged,
    Thread, Value, VM,
};

mod args;
mod descriptors;
mod errors;
mod flags;
mod natives;
mod objects;
mod table;
mod tree;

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
const TYPE_PROPERTY: &str = "type";
const DIRENT_PATH_PROPERTY: &str = "path";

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

/// The decodings the subset carries, Node's own: the numbers their
/// shapes need.
const ASCII_MASK: u8 = 0o177;
const HEX_DIGITS_PER_BYTE: usize = 2;
const HEX_RADIX: u32 = 16;
const BASE64_GROUP: usize = 3;
/// How far the first byte of a base64 group sits in the packed word.
const BASE64_GROUP_MINUS_ONE: u32 = 2;
const BASE64_CHARS: usize = 4;
const ALPHABET_LEN: usize = 64;
const SEXTET_MASK: u32 = 0o77;
const HIGH_SEXTET: u32 = 18;
const MID_SEXTET: u32 = 12;
const LOW_SEXTET: u32 = 6;
const BITS_PER_SEXTET: usize = 6;
const NIBBLE_BITS: u8 = 4;
const LOW_NIBBLE: u8 = 0o17;
const BYTE_BITS: u32 = 8;
const FIRST_BYTE: usize = 0;
const SECOND_BYTE: usize = 1;
const THIRD_BYTE_IN_GROUP: usize = 2;
const BASE64_PAD: char = '=';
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
/// The bad-descriptor code.
const BAD_DESCRIPTOR_CODE: &str = "EBADF";
/// The largest `uid`/`gid` the kernel takes, as Node validates it.
const ID_LIMIT: i64 = 4294967295;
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
const SYS_LCHOWN: &str = "lchown";
const SYS_LINK: &str = "link";
const SYS_LSTAT: &str = "lstat";
const SYS_LUTIMES: &str = "lutimes";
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
const SYS_UTIMES: &str = "utimes";
const SYS_WRITE: &str = "write";

const ARGUMENT_ATIME: &str = "atime";
const ARGUMENT_DATA: &str = "data";
const ARGUMENT_DEST: &str = "dest";
const ARGUMENT_FD: &str = "fd";
const ARGUMENT_GID: &str = "gid";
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
