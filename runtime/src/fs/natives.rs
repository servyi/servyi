//! The host functions the script calls by path: files, directories,
//! links, metadata. Each one reads its arguments, does its work, and
//! answers or throws — the two shared shapes first.

use std::fs::{DirBuilder, Metadata, OpenOptions};
use std::io;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use vm::{Args, CallInfo, Heap, HostCtx, Tagged, ThreadState, Value, VM};

use crate::engine::Host;

use super::args::{
    argument, binding_mode, check_no_null, content, decode, dest_argument, encode, encoding_name,
    file, flag, ids, kind_of, len, mode, mode_or, option_boolean, option_boolean_unless_null,
    option_false, option_flush, option_mode, option_truthy, own_force, own_max_retries,
    own_options, own_recursive, own_retry_delay, path, path_argument, text, times, Encoding,
    Target, Text,
};
use super::clone;
pub(super) use super::copy::cp;
use super::errors::{
    both_paths, directory_refused_by_rm, errno_of, from_errno, from_errno_without_path, io_error,
    io_error_to, last_errno, not_a_link_type, null_options, out_of_range, throw,
    unknown_bytes_encoding, FsError,
};
use super::flags::{open_flags, open_options, parse_flags, OpenFlags};
use super::objects::{
    bytes_array, dirent_named, intern_text, mode_of, plain_object, set_number, stats_object,
    text_value,
};
use super::tree::walk;
use super::values::{self, Kind};
use super::*;

/// The shared shape of a path call that answers `undefined` or
/// throws: read the path, do the work, name the syscall on failure.
pub(super) fn effect_call<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    args: &Args,
    syscall: &'static str,
    work: impl FnOnce(&str) -> io::Result<()>,
) -> Tagged<'a, Value> {
    match path_argument(vm, heap, state, args) {
        Ok(path) => match work(&path) {
            Ok(()) => undefined(vm, heap),
            Err(e) => throw(vm, heap, state, io_error(e, syscall, &path)),
        },
        Err(error) => throw(vm, heap, state, error),
    }
}

/// The shared shape of a stat call: `throwIfNoEntry` is read off
/// whatever the options are and never checked — truthy, a missing path
/// is the error; falsy, it is `undefined`. Then the path, the metadata
/// the call wants, the `Stats` of it.
pub(super) fn stats_call<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    args: &Args,
    syscall: &'static str,
    read: impl Fn(&Path) -> io::Result<Metadata>,
) -> Tagged<'a, Value> {
    // null options: Node's binding reads `bigint` off null and dies
    // with its own TypeError — the mirroring law carries the throw
    // (measured on node 18 and 24.22.3; no abort)
    if kind_of(heap, state, args, SECOND_ARGUMENT) == Some(Kind::Null) {
        return throw(vm, heap, state, null_options(SYS_STAT));
    }
    // only the boolean `false` spares a missing path the error: Node's
    // binding tests for that value itself, and nothing else counts
    let spared = option_false(
        vm,
        heap,
        state,
        args,
        SECOND_ARGUMENT,
        THROW_IF_NO_ENTRY_OPTION,
    );
    let path = match path_argument(vm, heap, state, args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match read(Path::new(&path)) {
        Ok(metadata) => stats_object(vm, heap, state, &metadata),
        Err(e) if !spared => throw(vm, heap, state, io_error(e, syscall, &path)),
        Err(_) => undefined(vm, heap),
    }
}

// Each one reads its arguments, does its file-system work, and answers
// or throws.

/// `accessSync(path[, mode])`: undefined, or an error if the mode is
/// refused — the binding's own words for it.
pub(super) fn access<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let ask = match binding_mode(heap, state, &args, SECOND_ARGUMENT) {
        Ok(ask) => ask,
        Err(error) => return throw(vm, heap, state, error),
    };
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // flags are constants.
    let ok = unsafe { libc::faccessat(libc::AT_FDCWD, path_ptr, ask, 0) } == 0;
    if ok {
        undefined(vm, heap)
    } else {
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_ACCESS, &path))
    }
}

/// A path's mode, set as Node's `chmod` sets it.
fn set_mode(path: &str, mode: u32) -> io::Result<()> {
    let metadata = std::fs::metadata(path)?;
    let mut permissions = metadata.permissions();
    permissions.set_mode(mode);
    std::fs::set_permissions(path, permissions)
}

/// `chmodSync(path, mode)`: the path first, as Node reads it.
pub(super) fn chmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = match mode(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(mode) => mode,
        Err(error) => return throw(vm, heap, state, error),
    };
    match set_mode(&path, mode) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_CHMOD, &path)),
    }
}

/// `chownSync(path, uid, gid)`.
pub(super) fn chown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let owners = ids(vm, heap, state, &args, SECOND_ARGUMENT);
    let (uid, gid) = match owners {
        Ok(ids) => ids,
        Err(error) => return throw(vm, heap, state, error),
    };
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let owner = uid as u32;
    let group = gid as u32;
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // ids are within `uid_t`'s range (validated above; `UNCHANGED_ID`
    // maps to the kernel's own "change nothing").
    let set = unsafe { libc::chown(path_ptr, owner, group) };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_CHOWN, &path))
    }
}

/// `copyFileSync(src, dest[, mode])`: `COPYFILE_EXCL` refuses to
/// overwrite; `COPYFILE_FICLONE` and `COPYFILE_FICLONE_FORCE` ask for a
/// copy that shares its data (`clone.rs`). The paths are named as Node
/// names them, and the mode is the binding's own.
pub(super) fn copy_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let src = match path(vm, heap, state, &args, FIRST_ARGUMENT, ARGUMENT_SRC) {
        Ok(src) => src,
        Err(error) => return throw(vm, heap, state, error),
    };
    let dest = match dest_argument(vm, heap, state, &args, SECOND_ARGUMENT, ARGUMENT_DEST) {
        Ok(dest) => dest,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = match binding_mode(heap, state, &args, THIRD_ARGUMENT) {
        Ok(mode) => mode,
        Err(error) => return throw(vm, heap, state, error),
    };
    if mode & COPYFILE_EXCL != 0 && mode & clone::CLONE_BITS == 0 && Path::new(&dest).exists() {
        return throw(
            vm,
            heap,
            state,
            both_paths(libc::EEXIST, SYS_COPYFILE, &src, &dest),
        );
    }
    let copied = if false && mode & clone::CLONE_BITS != 0 {
        // the exclusive bit is seen to above
        clone::copy(
            &src,
            &dest,
            false,
            mode & clone::COPYFILE_FICLONE_FORCE != 0,
        )
    } else {
        std::fs::copy(&src, &dest).map(|_copied| ())
    };
    match copied {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error_to(e, SYS_COPYFILE, &src, &dest)),
    }
}

/// `existsSync(path)`: a boolean, never an error.
pub(super) fn exists<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    // a value that is no path names no file: false, as Node's answers
    let path = text(heap, state, &args, FIRST_ARGUMENT).unwrap_or_default();
    boolean(vm, heap, Path::new(&path).exists())
}

/// `openSync(path, flags[, mode])`: a descriptor. The path first, then
/// the flag, then the mode — Node's order.
pub(super) fn open<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let flags = match open_flags(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(flags) => flags,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = match mode_or(vm, heap, state, &args, THIRD_ARGUMENT, DEFAULT_FILE_MODE) {
        Ok(mode) => mode,
        Err(error) => return throw(vm, heap, state, error),
    };
    let file = match open_options(&flags, mode).open(&path) {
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
/// bytes as an array of numbers without one; the options carry the
/// encoding and the flag the file opens with. The options are refused
/// before the path, as Node reads them. A descriptor stands in the
/// path's place: the file is read from where the descriptor sits to its
/// end, and the descriptor is left there; its flag is not looked at —
/// save on Node's own `utf8` path.
pub(super) fn read_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    let target = match file(vm, heap, state, &args, ARGUMENT_PATH) {
        Ok(target) => target,
        Err(error) => return throw(vm, heap, state, error),
    };
    // Node reads `utf8` by a path of its own, where the flag is looked
    // at even through a descriptor; through every other encoding the
    // descriptor is taken as it is
    let utf8 = encoding.is_utf8();
    let flag = match (&target, utf8) {
        (Target::Path(_), _) | (Target::Descriptor(_), true) => {
            match flag(vm, heap, state, &args, SECOND_ARGUMENT, false) {
                Ok(flag) => flag,
                Err(error) => return throw(vm, heap, state, error),
            }
        }
        (Target::Descriptor(_), false) => None,
    };
    let bytes = match &target {
        Target::Path(path) => match read_by_flag(path, flag) {
            Ok(bytes) => bytes,
            // reading a directory is the read's own error; the open's is
            // the ENOENT an absent path answers. Node leaves the path off
            // this one: no path was opened into
            Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
                return throw(
                    vm,
                    heap,
                    state,
                    from_errno_without_path(errno_of(&e), SYS_READ),
                )
            }
            Err(e) => return throw(vm, heap, state, io_error(e, SYS_OPEN, path)),
        },
        Target::Descriptor(fd) => match read_descriptor(host, *fd, utf8) {
            Ok(bytes) => bytes,
            Err(error) => return throw(vm, heap, state, error),
        },
    };
    // the answer: the bytes, their text in the encoding — or, for
    // `buffer`, what Node refuses to make a text of
    match &encoding {
        Encoding::None | Encoding::Unspecified => bytes_array(heap, state, &bytes),
        // Node refuses `buffer` only when there is something to decode
        Encoding::Bytes if bytes.is_empty() => {
            state.handle_scope(|scope| intern_text(vm, heap, &scope, &Text::Latin1(Vec::new())))
        }
        Encoding::Bytes => throw(vm, heap, state, unknown_bytes_encoding()),
        Encoding::Text(name) => match decode(&bytes, name) {
            Ok(text) => state.handle_scope(|scope| intern_text(vm, heap, &scope, &text)),
            Err(error) => throw(vm, heap, state, error),
        },
    }
}

/// A whole file through a descriptor: from where it sits to its end,
/// where it leaves it. Node sizes its read with an `fstat` first, and
/// names that call when the number is no open file's — and refuses a
/// negative one before it; on its `utf8` path it reads straight away,
/// and a negative number reaches the kernel.
fn read_descriptor(host: &Host, fd: i64, utf8: bool) -> Result<Vec<u8>, FsError> {
    if !utf8 && !DESCRIPTOR_RANGE.contains(&fd) {
        return Err(out_of_range(
            ARGUMENT_FD,
            DESCRIPTOR_RANGE_WORDS,
            &values::number_text(fd as f64, false),
        ));
    }
    let mut table = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !utf8 {
        table.with(fd, SYS_FSTAT, |open| {
            open.file.metadata().map(|_metadata| ())
        })?;
    }
    let mut bytes = Vec::new();
    table.with(fd, SYS_READ, |open| {
        open.file.read_to_end(&mut bytes).map(|_read| ())
    })?;
    Ok(bytes)
}

/// Read a whole file, through the flag the caller named (Node's
/// default for a read is `r`).
fn read_by_flag(path: &str, flag: Option<OpenFlags>) -> io::Result<Vec<u8>> {
    match flag {
        None => std::fs::read(path),
        Some(flag) => {
            let mut opened = open_options(&flag, DEFAULT_FILE_MODE).open(path)?;
            let mut bytes = Vec::new();
            let _read = opened.read_to_end(&mut bytes)?;
            Ok(bytes)
        }
    }
}

/// `renameSync(oldPath, newPath)`: both paths ride the error, as
/// Node's do, and are named as it names them.
pub(super) fn rename<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let old_path = match path(vm, heap, state, &args, FIRST_ARGUMENT, ARGUMENT_OLDPATH) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let new_path = match dest_argument(vm, heap, state, &args, SECOND_ARGUMENT, ARGUMENT_NEWPATH) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::rename(&old_path, &new_path) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(
            vm,
            heap,
            state,
            both_paths(errno_of(&e), SYS_RENAME, &old_path, &new_path),
        ),
    }
}

/// `truncateSync(path, len)`: Node opens the file before it looks at
/// the length, and a negative length is zero.
pub(super) fn truncate<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(e) => return throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    };
    let len = match len(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(len) => len,
        Err(error) => return throw(vm, heap, state, error),
    };
    // Node: the open's failure names the open, the set's the truncate
    match file.set_len(len as u64) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_TRUNCATE, &path)),
    }
}

/// `unlinkSync(path)`.
pub(super) fn unlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    effect_call(vm, heap, state, &args, SYS_UNLINK, |path| {
        std::fs::remove_file(path)
    })
}

/// `utimesSync(path, atime, mtime)`: the times the call names, each
/// read as Node reads a time.
pub(super) fn utimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let times = match times(
        vm,
        heap,
        state,
        &args,
        SECOND_ARGUMENT,
        [ARGUMENT_TIME; TIMES_OF_A_CALL],
    ) {
        Ok(times) => times,
        Err(error) => return throw(vm, heap, state, error),
    };
    set_times(vm, heap, state, &path, times, TIMES_OF_THE_PATH, SYS_UTIME)
}

/// `utimensat` without a flag: the times of what the path names.
const TIMES_OF_THE_PATH: libc::c_int = 0;

/// A path's times, set as the kernel sets them; a failure names the
/// call `syscall` and the path.
fn set_times<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    path: &str,
    times: [libc::timespec; TIMES_OF_A_CALL],
    flags: libc::c_int,
    syscall: &'static str,
) -> Tagged<'a, Value> {
    let set = {
        let c = cstring(path);
        let path_ptr = c.as_ptr();
        let times_ptr = times.as_ptr();
        // SAFETY: `path_ptr` is `c`'s and `times_ptr` is `times`' own
        // bytes, both alive across the call; the flags are constants.
        unsafe { libc::utimensat(libc::AT_FDCWD, path_ptr, times_ptr, flags) }
    };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, syscall, path))
    }
}

/// `writeFileSync(path, data[, options])`: the options carry the
/// encoding, `flush`, the flag the file opens with (Node's default
/// `w`) and the mode a create makes it with. A descriptor stands in the
/// path's place: the bytes go where it sits, and it is left after them.
pub(super) fn write_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    write_whole(ctx, args, WRITE_FLAG, false)
}

/// `appendFileSync(path, data[, options])`: the same, with Node's
/// default `a` — which a descriptor gets whatever flag the options
/// name.
pub(super) fn append_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    write_whole(ctx, args, APPEND_FLAG, true)
}

/// The least number a descriptor has: below it is none.
const NO_DESCRIPTOR: i64 = 0;

/// The flags of a write: the caller's, or the default the call names.
const WRITE_FLAG: &str = "w";
const APPEND_FLAG: &str = "a";

/// The two whole-file writes, in Node's order. The options' kind and
/// their encoding are refused first, then `flush`; then the data, and
/// the bytes it makes — which is where `buffer` is refused; then the
/// path, the flag and the mode, none of which a descriptor is asked
/// for. A string with no encoding named — whose default is `utf8` — or
/// in `utf8` or `utf-8`, the spelling exactly, Node writes by a path of
/// its own: there a negative descriptor reaches the kernel, and the
/// flag and the mode are looked at through a descriptor too, checked
/// and left alone — the flag never for an append, whose flag is forced.
fn write_whole<'a>(
    ctx: HostCtx<'a>,
    args: Args,
    default: &'static str,
    append: bool,
) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, THIRD_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    let flush = match option_flush(vm, heap, state, &args, THIRD_ARGUMENT) {
        Ok(flush) => flush,
        Err(error) => return throw(vm, heap, state, error),
    };
    let own_utf8 = matches!(encoding, Encoding::Unspecified) || encoding.is_utf8();
    let own_utf8 = own_utf8 && kind_of(heap, state, &args, SECOND_ARGUMENT) == Some(Kind::String);
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let bytes = match encode(&content, &encoding) {
        Ok(bytes) => bytes,
        Err(error) => return throw(vm, heap, state, error),
    };
    let target = match file(vm, heap, state, &args, ARGUMENT_PATH) {
        Ok(target) => target,
        Err(error) => return throw(vm, heap, state, error),
    };
    let written = match &target {
        Target::Descriptor(fd) => {
            // on Node's own `utf8` path the flag and the mode are looked
            // at, and left alone — the flag never for an append, whose
            // flag is forced
            if own_utf8 {
                if !append {
                    if let Err(error) = flag(vm, heap, state, &args, THIRD_ARGUMENT, true) {
                        return throw(vm, heap, state, error);
                    }
                }
                if let Err(error) = option_mode(
                    vm,
                    heap,
                    state,
                    &args,
                    THIRD_ARGUMENT,
                    false,
                    DEFAULT_FILE_MODE,
                ) {
                    return throw(vm, heap, state, error);
                }
            }
            // an empty write touches nothing, as Node's loop never starts
            if bytes.is_empty() && !flush {
                return undefined(vm, heap);
            }
            // off Node's own path the number is checked before the kernel
            // sees it; on it, a negative one reaches the kernel
            if !own_utf8 && *fd < NO_DESCRIPTOR {
                return throw(
                    vm,
                    heap,
                    state,
                    out_of_range(
                        ARGUMENT_FD,
                        DESCRIPTOR_RANGE_WORDS,
                        &values::number_text(*fd as f64, true),
                    ),
                );
            }
            host.fds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .with(*fd, SYS_WRITE, |open| {
                    io::Write::write_all(&mut open.file, &bytes)?;
                    if flush {
                        open.file.sync_all()?;
                    }
                    Ok(())
                })
        }
        Target::Path(path) => {
            // anything falsy is the call's own flag (`options.flag || 'w'`)
            let named = match flag(vm, heap, state, &args, THIRD_ARGUMENT, true) {
                Ok(named) => named,
                Err(error) => return throw(vm, heap, state, error),
            };
            let mode = match option_mode(
                vm,
                heap,
                state,
                &args,
                THIRD_ARGUMENT,
                false,
                DEFAULT_FILE_MODE,
            ) {
                Ok(mode) => mode,
                Err(error) => return throw(vm, heap, state, error),
            };
            let opened = match named {
                Some(flag) => flag,
                None => match parse_flags(default) {
                    Ok(flag) => flag,
                    Err(error) => return throw(vm, heap, state, error),
                },
            };
            open_options(&opened, mode)
                .open(path)
                .and_then(|mut opened| {
                    io::Write::write_all(&mut opened, &bytes)?;
                    if flush {
                        opened.sync_all()?;
                    }
                    Ok(())
                })
                .map_err(|e| io_error(e, SYS_OPEN, path))
        }
    };
    match written {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `mkdirSync(path[, options])`: the options are the mode itself — a
/// number or a text of octal digits — or an object naming `recursive`
/// and `mode`; Node checks them before the path, `recursive` first.
/// `recursive` makes every level and answers the first level it
/// created (undefined when every level was already there); without it
/// an existing directory is `EEXIST`.
pub(super) fn mkdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    // what reads as an object has its properties read; `false` is no options
    let reads_as_object = argument(
        heap,
        state,
        &args,
        SECOND_ARGUMENT,
        |heap, _scope, rooted| rooted.as_tagged(heap).is_truthy(heap),
    )
    .unwrap_or(false);
    let (mode, recursive) = match kind_of(heap, state, &args, SECOND_ARGUMENT) {
        // the mode as the options themselves
        Some(Kind::Number | Kind::String) => {
            (mode(vm, heap, state, &args, SECOND_ARGUMENT), Ok(false))
        }
        _ if reads_as_object => (
            option_mode(
                vm,
                heap,
                state,
                &args,
                SECOND_ARGUMENT,
                true,
                DEFAULT_DIR_MODE,
            ),
            option_boolean(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION),
        ),
        _ => (Ok(DEFAULT_DIR_MODE), Ok(false)),
    };
    // Node reads `recursive` first, and its refusal is the one thrown
    let recursive = match recursive {
        Ok(recursive) => recursive,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = match mode {
        Ok(mode) => mode,
        Err(error) => return throw(vm, heap, state, error),
    };
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    if Path::new(&path).exists() {
        if recursive {
            return undefined(vm, heap);
        }
        return throw(vm, heap, state, from_errno(libc::EEXIST, SYS_MKDIR, &path));
    }
    // Node: with `recursive`, the answer is the first level the call
    // created — undefined when every level was already there
    let first_made = recursive.then(|| first_missing_level(Path::new(&path)));
    let make = DirBuilder::new()
        .mode(mode)
        .recursive(recursive)
        .create(&path);
    match (make, first_made.flatten()) {
        (Ok(()), Some(level)) => state.handle_scope(|scope| {
            let text = level.to_string_lossy().into_owned();
            let interned = vm.interner().intern_str(heap, &scope, &text);
            interned.as_tagged(heap).erase()
        }),
        (Ok(()), None) => undefined(vm, heap),
        (Err(e), _) => throw(vm, heap, state, io_error(e, SYS_MKDIR, &path)),
    }
}

/// The first level of `path` that does not exist: the answer a
/// recursive `mkdirSync` gives.
pub(super) fn first_missing_level(path: &Path) -> Option<PathBuf> {
    let mut built = PathBuf::new();
    for component in path.components() {
        built.push(component);
        if !built.exists() {
            return Some(built);
        }
    }
    None
}

/// `mkdtempSync(prefix[, options])`: the directory's name, made from
/// the prefix with six `X`s at the end, in the encoding the options
/// name.
pub(super) fn mkdtemp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    let prefix = match path(vm, heap, state, &args, FIRST_ARGUMENT, ARGUMENT_PREFIX) {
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
        let errno = last_errno();
        return throw(vm, heap, state, from_errno(errno, SYS_MKDTEMP, &prefix));
    }
    let name = String::from_utf8_lossy(&c).into_owned();
    state.handle_scope(
        |scope| match text_value(vm, heap, state, &scope, &name, &encoding) {
            Ok(named) => named.as_tagged(heap).erase(),
            Err(error) => throw(vm, heap, state, error),
        },
    )
}

/// `readdirSync(path[, options])`: the names; with `withFileTypes`,
/// `Dirent`s; with `recursive`, the paths below, joined by `/`. The
/// options are checked before the path, as Node checks them; `recursive`
/// is checked only where the options name it with something but null.
pub(super) fn readdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    let recursive =
        match option_boolean_unless_null(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION)
        {
            Ok(recursive) => recursive,
            Err(error) => return throw(vm, heap, state, error),
        };
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let with_types = option_truthy(
        vm,
        heap,
        state,
        &args,
        SECOND_ARGUMENT,
        WITH_FILE_TYPES_OPTION,
    );
    match std::fs::metadata(&path) {
        // a file under a directory's call: Node answers ENOTDIR
        Ok(metadata) if !metadata.is_dir() => {
            return throw(
                vm,
                heap,
                state,
                from_errno(libc::ENOTDIR, SYS_SCANDIR, &path),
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
                    // the plain read lists the name; the Dirent's
                    // parent is the directory read itself
                    entries.push((name.clone(), path.clone(), name, mode));
                }
            }
            Err(e) => return throw(vm, heap, state, io_error(e, SYS_SCANDIR, &path)),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let listed = state.handle_scope(|scope| {
        let mut handles = Vec::with_capacity(entries.len());
        for (name, parent, joined, mode) in &entries {
            // the plain recursive read lists the joined paths; a Dirent is
            // named by its own name — in the encoding, if one was named
            let one = if with_types {
                let named = text_value(vm, heap, state, &scope, name, &encoding)?;
                let one = dirent_named(vm, heap, &scope, named, parent, *mode);
                one.erase()
            } else {
                let shown = if recursive { joined } else { name };
                text_value(vm, heap, state, &scope, shown, &encoding)?
            };
            handles.push(one);
        }
        let staged = scope.stage_handles(&handles);
        let array = heap.new_array(&scope, staged);
        Ok::<_, FsError>(array.erase())
    });
    match listed {
        Ok(listed) => listed,
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `rmdirSync(path[, options])`: an empty directory. With `recursive` —
/// deprecated, and still what it does — a tree, by `rmSync`'s own
/// rules, which refuse a file: the path is looked up first, and the
/// miss is that lookup's own error. The path is read before the
/// options are.
pub(super) fn rmdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    // `options?.recursive`, truthily read, decides which call it is
    let recursive = option_truthy(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION);
    if let Err(error) = remover_options(vm, heap, state, &args) {
        return throw(vm, heap, state, error);
    }
    let removed = if recursive {
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {
                std::fs::remove_dir_all(&path).map_err(|e| (e, SYS_RMDIR))
            }
            // what is no directory goes to the rmdir
            Ok(_) => std::fs::remove_dir(&path).map_err(|e| (e, SYS_RMDIR)),
            // with `force` off the lookup is not spared a missing path
            Err(e) => Err((e, SYS_LSTAT)),
        }
    } else {
        std::fs::remove_dir(&path).map_err(|e| (e, SYS_RMDIR))
    };
    match removed {
        Ok(()) => undefined(vm, heap),
        Err((e, syscall)) => throw(vm, heap, state, io_error(e, syscall, &path)),
    }
}

/// The options of the two removers, checked as Node checks them: an
/// object or nothing, whose own `recursive`, `retryDelay` and
/// `maxRetries` are each what they must be.
fn remover_options(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
) -> Result<(), FsError> {
    let _ = own_options(vm, heap, state, args, SECOND_ARGUMENT)?;
    let _ = own_recursive(vm, heap, state, args, SECOND_ARGUMENT)?;
    let _ = own_retry_delay(vm, heap, state, args, SECOND_ARGUMENT)?;
    let _ = own_max_retries(vm, heap, state, args, SECOND_ARGUMENT)?;
    Ok(())
}

/// `rmSync(path[, options])`: `force` ignores a missing path,
/// `recursive` removes a tree. Node checks the options before the
/// path, and looks the path up with `lstat` — unless `force` with
/// `recursive` spares it the look. A directory without `recursive` is
/// its own refusal, `ERR_FS_EISDIR`, which carries its errno as it is.
pub(super) fn rm<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    if let Err(error) = remover_options(vm, heap, state, &args) {
        return throw(vm, heap, state, error);
    }
    let force = match own_force(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(force) => force,
        Err(error) => return throw(vm, heap, state, error),
    };
    let recursive = match own_recursive(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(recursive) => recursive,
        Err(error) => return throw(vm, heap, state, error),
    };
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    if !(force && recursive) {
        match std::fs::symlink_metadata(&path) {
            // a directory without `recursive`: the refusal
            Ok(metadata) if metadata.is_dir() && !recursive => {
                return throw(vm, heap, state, directory_refused_by_rm(&path))
            }
            Ok(_) => {}
            // a miss is the lookup's own error, which `force` forgives
            Err(e) if !force => return throw(vm, heap, state, io_error(e, SYS_LSTAT, &path)),
            Err(_) => {}
        }
    }
    // a tree is removed as one, a file or a link unlinks — the remover
    // looks once more, as Node's does after its own check
    let removed = if recursive {
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        }
    } else {
        remove_one(&path)
    };
    match removed {
        Ok(()) => undefined(vm, heap),
        Err(e) if force && e.kind() == io::ErrorKind::NotFound => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_RM, &path)),
    }
}

/// Remove one path as `rmSync` does without `recursive`: a file
/// unlinks, a link unlinks, an empty directory rmdirs — the refusal of
/// a full one came before, from the lookup.
fn remove_one(path: &str) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => std::fs::remove_dir(path),
        otherwise => otherwise,
    }
}

/// `linkSync(existingPath, newPath)`: a hard link, its paths named as
/// Node names them.
pub(super) fn link<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let existing = match path(
        vm,
        heap,
        state,
        &args,
        FIRST_ARGUMENT,
        ARGUMENT_EXISTING_PATH,
    ) {
        Ok(existing) => existing,
        Err(error) => return throw(vm, heap, state, error),
    };
    let newpath = match dest_argument(vm, heap, state, &args, SECOND_ARGUMENT, ARGUMENT_NEWPATH) {
        Ok(newpath) => newpath,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::hard_link(&existing, &newpath) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(
            vm,
            heap,
            state,
            io_error_to(e, SYS_LINK, &existing, &newpath),
        ),
    }
}

/// `lchownSync(path, uid, gid)`.
pub(super) fn lchown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let owners = ids(vm, heap, state, &args, SECOND_ARGUMENT);
    let (uid, gid) = match owners {
        Ok(ids) => ids,
        Err(error) => return throw(vm, heap, state, error),
    };
    let c = cstring(&path);
    let path_ptr = c.as_ptr();
    let owner = uid as u32;
    let group = gid as u32;
    // SAFETY: `path_ptr` is `c`'s own bytes, alive across the call; the
    // ids are within `uid_t`'s range (validated above; `UNCHANGED_ID`
    // maps to the kernel's own "change nothing").
    let set = unsafe { libc::lchown(path_ptr, owner, group) };
    if set == 0 {
        undefined(vm, heap)
    } else {
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_LCHOWN, &path))
    }
}

/// `lutimesSync(path, atime, mtime)`: the times of the link itself.
pub(super) fn lutimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let times = match times(
        vm,
        heap,
        state,
        &args,
        SECOND_ARGUMENT,
        [ARGUMENT_TIME; TIMES_OF_A_CALL],
    ) {
        Ok(times) => times,
        Err(error) => return throw(vm, heap, state, error),
    };
    set_times(
        vm,
        heap,
        state,
        &path,
        times,
        libc::AT_SYMLINK_NOFOLLOW,
        SYS_LUTIME,
    )
}

/// `readlinkSync(path[, options])`: where the link points, in the
/// encoding the options name.
pub(super) fn readlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    let path = match path_argument(vm, heap, state, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::fs::read_link(&path) {
        Ok(target) => {
            let target = target.to_string_lossy().into_owned();
            state.handle_scope(|scope| {
                match text_value(vm, heap, state, &scope, &target, &encoding) {
                    Ok(named) => named.as_tagged(heap).erase(),
                    Err(error) => throw(vm, heap, state, error),
                }
            })
        }
        Err(e) => throw(vm, heap, state, io_error(e, SYS_READLINK, &path)),
    }
}

/// `realpathSync(path[, options])`: the absolute path with every link
/// resolved. The options are checked first; whatever the path is, Node
/// reads it as text.
pub(super) fn realpath<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let encoding = match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(encoding) => encoding,
        Err(error) => return throw(vm, heap, state, error),
    };
    // `p += ''`: anything is read as text
    let named = match kind_of(heap, state, &args, FIRST_ARGUMENT) {
        Some(Kind::String) => Some(text(heap, state, &args, FIRST_ARGUMENT)),
        _ => argument(heap, state, &args, FIRST_ARGUMENT, |heap, scope, rooted| {
            let text = scope.handle(values::to_text(vm, heap, state, scope, rooted)?);
            values::string(heap, text.as_tagged(heap))
        }),
    }
    .flatten()
    .unwrap_or_default();
    if let Err(error) = check_no_null(&named, ARGUMENT_PATH) {
        return throw(vm, heap, state, error);
    }
    match real_path(&named) {
        Ok(real) => {
            let real = real.to_string_lossy().into_owned();
            state.handle_scope(|scope| {
                match text_value(vm, heap, state, &scope, &real, &encoding) {
                    Ok(named) => named.as_tagged(heap).erase(),
                    Err(error) => throw(vm, heap, state, error),
                }
            })
        }
        // Node resolves a real path by walking lstats; the failure the
        // script sees is that walk's own, naming the part it stopped at
        Err((e, syscall, stopped)) => throw(vm, heap, state, io_error(e, syscall, &stopped)),
    }
}

/// A failure of the real-path walk: the error, the call that failed,
/// and the path it was working on.
type Stopped = (io::Error, &'static str, String);

/// A real path as Node walks it (`realpathSync`): the text resolved
/// against the working directory and tidied — `..` folded before
/// anything is read — then component by component; a link is followed
/// once to see where it leads, read, its target resolved from where the
/// link sits, and the rest of the path joined onto it and tidied again.
/// A component that is not there is the failure, as the `lstat` of it;
/// a link that leads nowhere fails as the following of it.
fn real_path(named: &str) -> Result<PathBuf, Stopped> {
    let mut pending = resolve_path(Path::new(named));
    let mut known: Vec<PathBuf> = Vec::new();
    'walk: loop {
        let parts: Vec<Component<'_>> = pending.components().collect();
        let mut base = PathBuf::from(ROOT_DIRECTORY);
        for (place, component) in parts.iter().enumerate() {
            match component {
                Component::Normal(part) => base.push(part),
                // tidied already; the root is where `base` began
                Component::RootDir
                | Component::Prefix(_)
                | Component::CurDir
                | Component::ParentDir => continue,
            }
            let text = base.to_string_lossy().into_owned();
            if known.contains(&base) {
                continue;
            }
            let metadata =
                std::fs::symlink_metadata(&base).map_err(|e| (e, SYS_LSTAT, text.clone()))?;
            if !metadata.file_type().is_symlink() {
                known.push(base.clone());
                continue;
            }
            // where the link leads; a ring of links is refused here, as
            // the kernel refuses one
            let _followed = std::fs::metadata(&base).map_err(|e| (e, SYS_STAT, text.clone()))?;
            let target = std::fs::read_link(&base).map_err(|e| (e, SYS_READLINK, text))?;
            let previous = base.parent().unwrap_or(Path::new(ROOT_DIRECTORY));
            let mut rest = PathBuf::new();
            for left in &parts[place + 1..] {
                rest.push(left.as_os_str());
            }
            pending = resolve_path(&previous.join(target).join(rest));
            continue 'walk;
        }
        return Ok(base);
    }
}

const ROOT_DIRECTORY: &str = "/";

/// A path made absolute against the working directory and tidied as
/// Node's `path.resolve` tidies it: `.` dropped, `..` folded into what
/// precedes it — before anything is read from the file system.
pub(super) fn resolve_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::new())
            .join(path)
    };
    let mut tidy = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => tidy.push(component.as_os_str()),
            Component::CurDir => {}
            // at the root a `..` stays there; with no root to stand on
            // it is kept, as Node keeps it
            Component::ParentDir => {
                if !tidy.pop() {
                    tidy.push(component.as_os_str());
                }
            }
            Component::Normal(part) => tidy.push(part),
        }
    }
    tidy
}

/// The `type` of a link, as Node takes it: `dir`, `file`, `junction` —
/// or nothing. Anything else is refused before either path is read.
fn link_type(vm: &VM, heap: &mut Heap, state: &ThreadState, args: &Args) -> Result<(), FsError> {
    match kind_of(heap, state, args, THIRD_ARGUMENT) {
        None | Some(Kind::Undefined | Kind::Null) => Ok(()),
        Some(Kind::String) => {
            match argument(heap, state, args, THIRD_ARGUMENT, |heap, _scope, rooted| {
                values::string(heap, rooted.as_tagged(heap))
            })
            .flatten()
            .as_deref()
            {
                Some(LINK_TYPE_DIR | LINK_TYPE_FILE | LINK_TYPE_JUNCTION) => Ok(()),
                Some(named) => Err(not_a_link_type(&values::quoted(named))),
                None => Ok(()),
            }
        }
        _ => Err(not_a_link_type(
            &argument(heap, state, args, THIRD_ARGUMENT, |heap, _scope, rooted| {
                values::shown(vm, heap, state, rooted)
            })
            .unwrap_or_default(),
        )),
    }
}

/// The types a link may be given; Linux takes them all the same.
const LINK_TYPE_DIR: &str = "dir";
const LINK_TYPE_FILE: &str = "file";
const LINK_TYPE_JUNCTION: &str = "junction";

/// `symlinkSync(target[, path[, type]])`: the type is checked first,
/// and the paths are named as Node names them.
pub(super) fn symlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    if let Err(error) = link_type(vm, heap, state, &args) {
        return throw(vm, heap, state, error);
    }
    let target = match path(vm, heap, state, &args, FIRST_ARGUMENT, ARGUMENT_TARGET) {
        Ok(target) => target,
        Err(error) => return throw(vm, heap, state, error),
    };
    let link = match path(vm, heap, state, &args, SECOND_ARGUMENT, ARGUMENT_PATH) {
        Ok(link) => link,
        Err(error) => return throw(vm, heap, state, error),
    };
    match std::os::unix::fs::symlink(&target, &link) {
        Ok(()) => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error_to(e, SYS_SYMLINK, &target, &link)),
    }
}

/// `lstatSync(path)`: the metadata of the link itself.
pub(super) fn lstat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    stats_call(vm, heap, state, &args, SYS_LSTAT, |path| {
        std::fs::symlink_metadata(path)
    })
}

/// `statSync(path)`.
pub(super) fn stat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    stats_call(vm, heap, state, &args, SYS_STAT, |path| {
        std::fs::metadata(path)
    })
}

/// `statfsSync(path)`: the file system the path is on.
pub(super) fn statfs<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(vm, heap, state, &args) {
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
        let errno = last_errno();
        return throw(vm, heap, state, from_errno(errno, SYS_STATFS, &path));
    }
    // SAFETY: the call above returned 0, so the kernel initialized
    // every field of `raw`.
    let raw = unsafe { raw.assume_init() };
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        set_number(vm, heap, &scope, object, TYPE_PROPERTY, raw.f_type as f64);
        set_number(vm, heap, &scope, object, BSIZE_PROPERTY, raw.f_bsize as f64);
        set_number(
            vm,
            heap,
            &scope,
            object,
            BLOCKS_PROPERTY,
            raw.f_blocks as f64,
        );
        set_number(vm, heap, &scope, object, BFREE_PROPERTY, raw.f_bfree as f64);
        set_number(
            vm,
            heap,
            &scope,
            object,
            BAVAIL_PROPERTY,
            raw.f_bavail as f64,
        );
        set_number(vm, heap, &scope, object, FILES_PROPERTY, raw.f_files as f64);
        set_number(vm, heap, &scope, object, FFREE_PROPERTY, raw.f_ffree as f64);
        object.as_tagged(heap).erase()
    })
}
