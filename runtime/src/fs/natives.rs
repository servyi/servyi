//! The host functions the script calls by path: files, directories,
//! links, metadata. Each one reads its arguments, does its work, and
//! answers or throws — the two shared shapes first.

use std::fs::{DirBuilder, Metadata, OpenOptions};
use std::io;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use vm::{Args, CallInfo, Heap, HostCtx, Tagged, ThreadState, Value, VM};

use crate::engine::Host;

use super::args::{
    content, decode, dest_argument, encode, encoding_name, number, option_flag, option_number,
    option_string, path_argument, text, Content,
};
use super::errors::{
    both_paths, errno_of, from_errno, from_errno_without_path, id_error, io_error, io_error_to,
    last_errno, not_a_number, not_a_path, throw, FsError,
};
use super::flags::{open_flags, open_options, parse_flags, OpenFlags};
use super::objects::{dirent, mode_of, plain_object, set_number, stats_object};
use super::tree::{copy_one, walk};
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
    match path_argument(heap, args) {
        Ok(path) => match work(&path) {
            Ok(()) => undefined(vm, heap),
            Err(e) => throw(vm, heap, state, io_error(e, syscall, &path)),
        },
        Err(error) => throw(vm, heap, state, error),
    }
}

/// The shared shape of a stat call: read the path, take the metadata
/// the call wants, answer the `Stats` of it.
pub(super) fn stats_call<'a>(
    vm: &VM,
    heap: &'a mut Heap,
    state: &ThreadState,
    args: &Args,
    syscall: &'static str,
    read: impl Fn(&Path) -> io::Result<Metadata>,
) -> Tagged<'a, Value> {
    match path_argument(heap, args) {
        Ok(path) => match read(Path::new(&path)) {
            Ok(metadata) => stats_object(vm, heap, state, &metadata),
            Err(e) => throw(vm, heap, state, io_error(e, syscall, &path)),
        },
        Err(error) => throw(vm, heap, state, error),
    }
}
// Each one reads its arguments, does its file-system work, and answers
// or throws.

/// `accessSync(path[, mode])`: undefined, or an error if the mode is
/// refused.
pub(super) fn access<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_ACCESS, &path))
    }
}

/// `chmodSync(path, mode)`.
pub(super) fn chmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let mode = match number(heap, &args, SECOND_ARGUMENT) {
        Some(mode) => mode,
        None => return throw(vm, heap, state, not_a_number(ARGUMENT_MODE)),
    };
    effect_call(vm, heap, state, &args, SYS_CHMOD, |path| {
        let metadata = std::fs::metadata(path)?;
        let mut permissions = metadata.permissions();
        permissions.set_mode(mode as u32);
        std::fs::set_permissions(path, permissions)
    })
}

/// `chownSync(path, uid, gid)`.
pub(super) fn chown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    if let Some(error) = id_error(ARGUMENT_UID, uid) {
        return throw(vm, heap, state, error);
    }
    if let Some(error) = id_error(ARGUMENT_GID, gid) {
        return throw(vm, heap, state, error);
    }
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
/// overwrite.
pub(super) fn copy_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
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
        Err(e) => throw(vm, heap, state, io_error_to(e, SYS_COPYFILE, &src, &dest)),
    }
}

/// `existsSync(path)`: a boolean, never an error.
pub(super) fn exists<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx { vm, heap, .. } = ctx;
    let path = text(heap, &args, 0).unwrap_or_default();
    boolean(vm, heap, Path::new(&path).exists())
}

/// `openSync(path, flags[, mode])`: a descriptor.
pub(super) fn open<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let flags = match open_flags(vm, heap, &args, SECOND_ARGUMENT) {
        Ok(flags) => flags,
        Err(error) => return throw(vm, heap, state, error),
    };
    let mode = number(heap, &args, THIRD_ARGUMENT)
        .map(|mode| mode as u32)
        .unwrap_or(DEFAULT_FILE_MODE);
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
/// encoding and the flag the file opens with.
pub(super) fn read_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let flag = option_string(vm, heap, state, &args, SECOND_ARGUMENT, FLAG_OPTION);
    // a flag that is not one of Node's spellings is refused before
    // anything is opened
    let flag = match flag.as_deref() {
        Some(flag) => match parse_flags(flag) {
            Ok(flag) => Some(flag),
            Err(error) => return throw(vm, heap, state, error),
        },
        None => None,
    };
    let bytes = match read_by_flag(&path, flag) {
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
        Err(e) => return throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
    };
    match encoding_name(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(None) => state.handle_scope(|scope| {
            let values: Vec<Tagged<'static, Value>> = bytes
                .iter()
                .map(|byte| Smi::new(i64::from(*byte)).into_tagged())
                .collect();
            let staged = scope.stage(&values);
            let array = heap.new_array(&scope, staged);
            array.erase()
        }),
        Ok(Some(name)) => match decode(&bytes, &name) {
            Ok(text) => state.handle_scope(|scope| {
                let interned = vm.interner().intern_str(heap, &scope, &text);
                interned.as_tagged(heap).erase()
            }),
            Err(error) => throw(vm, heap, state, error),
        },
        Err(error) => throw(vm, heap, state, error),
    }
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
/// Node's do.
pub(super) fn rename<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let old_path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let new_path = match dest_argument(heap, &args, SECOND_ARGUMENT, ARGUMENT_NEWPATH) {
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

/// `truncateSync(path, len)`.
pub(super) fn truncate<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let len = number(heap, &args, SECOND_ARGUMENT).unwrap_or(NO_SIZE);
    // Node: the open's failure names the open, the set's the truncate
    match OpenOptions::new().write(true).open(&path) {
        Ok(file) => match file.set_len(len as u64) {
            Ok(()) => undefined(vm, heap),
            Err(e) => throw(vm, heap, state, io_error(e, SYS_TRUNCATE, &path)),
        },
        Err(e) => throw(vm, heap, state, io_error(e, SYS_OPEN, &path)),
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

/// `utimesSync(path, atime, mtime)`: whole seconds.
pub(super) fn utimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_UTIMES, &path))
    }
}

/// `writeFileSync(path, data[, options])`: the options carry the flag
/// the file opens with (Node's default `w`) and the mode a create
/// makes it with.
pub(super) fn write_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let bytes = match write_bytes(vm, heap, state, &args, content) {
        Ok(bytes) => bytes,
        Err(error) => return throw(vm, heap, state, error),
    };
    let opened = match write_opened(vm, heap, state, &args, WRITE_FLAG) {
        Ok(opened) => opened,
        Err(error) => return throw(vm, heap, state, error),
    };
    effect_call(vm, heap, state, &args, SYS_OPEN, |path| {
        let mut opened = opened.open(path)?;
        io::Write::write_all(&mut opened, &bytes)
    })
}

/// `appendFileSync(path, data[, options])`: the options carry the flag
/// (Node's default `a`) and the mode a create makes the file with.
pub(super) fn append_file<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let content = match content(vm, heap, state, &args, SECOND_ARGUMENT) {
        Ok(content) => content,
        Err(error) => return throw(vm, heap, state, error),
    };
    let bytes = match write_bytes(vm, heap, state, &args, content) {
        Ok(bytes) => bytes,
        Err(error) => return throw(vm, heap, state, error),
    };
    let opened = match write_opened(vm, heap, state, &args, APPEND_FLAG) {
        Ok(opened) => opened,
        Err(error) => return throw(vm, heap, state, error),
    };
    effect_call(vm, heap, state, &args, SYS_OPEN, |path| {
        let mut opened = opened.open(path)?;
        io::Write::write_all(&mut opened, &bytes)
    })
}

/// The flags of a write: the caller's, or the default the call names.
const WRITE_FLAG: &str = "w";
const APPEND_FLAG: &str = "a";

/// The bytes a write call sends: the content in the encoding its third
/// argument names — a string is the encoding, as Node reads it, and an
/// object's `encoding` is it.
fn write_bytes(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    content: Content,
) -> Result<Vec<u8>, FsError> {
    let encoding = encoding_name(vm, heap, state, args, THIRD_ARGUMENT)?;
    encode(content, encoding)
}

/// How a write call opens its file: the flag its third argument's
/// object names, or the call's own default; and the mode a create makes
/// the file with.
fn write_opened(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    default: &'static str,
) -> Result<OpenOptions, FsError> {
    let flag = option_string(vm, heap, state, args, THIRD_ARGUMENT, FLAG_OPTION);
    let mode = option_number(vm, heap, state, args, THIRD_ARGUMENT, MODE_OPTION)
        .map(|mode| mode as u32)
        .unwrap_or(DEFAULT_FILE_MODE);
    write_options(flag.as_deref(), default, mode)
}

/// The `OpenOptions` of a write call: the flag the script named, or
/// the default. A flag that is not one of Node's spellings is refused.
fn write_options(flag: Option<&str>, default: &str, mode: u32) -> Result<OpenOptions, FsError> {
    Ok(open_options(&parse_flags(flag.unwrap_or(default))?, mode))
}

/// `mkdirSync(path[, options])`: `recursive` makes every level and
/// answers the first level it created (undefined when every level was
/// already there); without it an existing directory is `EEXIST`.
pub(super) fn mkdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    let mode = option_number(vm, heap, state, &args, SECOND_ARGUMENT, MODE_OPTION)
        .map(|mode| mode as u32)
        .unwrap_or(DEFAULT_DIR_MODE);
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

/// `mkdtempSync(prefix)`: the directory's name, made from the prefix
/// with six `X`s at the end.
pub(super) fn mkdtemp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
        let errno = last_errno();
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
pub(super) fn readdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    state.handle_scope(|scope| {
        let handles: Vec<Handle<'_, Value>> = entries
            .iter()
            .map(|(name, parent, joined, mode)| {
                if with_types {
                    let one = dirent(vm, heap, &scope, name, parent, *mode);
                    scope.handle(one.as_tagged(heap).erase())
                } else {
                    // the plain recursive read lists the joined paths;
                    // the plain read, the names
                    let listed = if recursive { joined } else { name };
                    let interned = vm.interner().intern_str(heap, &scope, listed);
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
pub(super) fn rmdir<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    effect_call(vm, heap, state, &args, SYS_RMDIR, |path| {
        std::fs::remove_dir(path)
    })
}

/// `rmSync(path[, options])`: `force` ignores a missing path,
/// `recursive` removes a tree.
pub(super) fn rm<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let path = match path_argument(heap, &args) {
        Ok(path) => path,
        Err(error) => return throw(vm, heap, state, error),
    };
    let force = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, FORCE_OPTION);
    let recursive = option_flag(vm, heap, state, &args, SECOND_ARGUMENT, RECURSIVE_OPTION);
    // `Ok(false)` is the refusal a full directory without `recursive`
    // answers
    let removed = if recursive {
        std::fs::remove_dir_all(&path).map(|_removed| true)
    } else {
        remove_one(Path::new(&path))
    };
    match removed {
        Ok(true) => undefined(vm, heap),
        Ok(false) => throw(vm, heap, state, full_directory_refused(&path)),
        Err(e) if force && e.kind() == io::ErrorKind::NotFound => undefined(vm, heap),
        Err(e) => throw(vm, heap, state, io_error(e, SYS_RM, &path)),
    }
}

/// An `rmSync` of a full directory without `recursive`, Node's own
/// error (Node gives it an errno of its own numbering; ours carries
/// none, as with `cpSync`'s refusal).
fn full_directory_refused(path: &str) -> FsError {
    FsError::new(
        DIRECTORY_IS_A_DIRECTORY_CODE,
        format!("Path is a directory: rm returned EISDIR (is a directory) {path}"),
    )
    .syscall(SYS_RM)
    .path(path)
}

/// Remove one path as `rmSync` does without `recursive`: a file
/// unlinks, an empty directory rmdirs, a full directory is refused
/// with Node's own `ERR_FS_EISDIR` — Node's own line (an earlier
/// round had `ENOTEMPTY` here, which is `rmdirSync`'s refusal, not
/// `rm`'s; measured straight). `Ok(false)` is the refusal.
pub(super) fn remove_one(path: &Path) -> Result<bool, io::Error> {
    if let Err(e) = std::fs::remove_file(path) {
        if e.raw_os_error() != Some(libc::EISDIR) {
            return Err(e);
        }
        let full = std::fs::read_dir(path)?.next().is_some();
        if full {
            return Ok(false);
        }
        std::fs::remove_dir(path)?;
    }
    Ok(true)
}

/// `cpSync(src, dest[, options])`: a file, or a tree with `recursive`.
pub(super) fn cp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    // a directory without `recursive` is Node's own refusal, with
    // Node's own code for it
    let copied = if src_path.is_dir() && !recursive {
        Err(directory_without_recursive(&src))
    } else {
        copy_one(&src_path, Path::new(&dest), recursive)
            .map_err(|e| io_error_to(e, SYS_CP, &src, &dest))
    };
    match copied {
        Ok(()) => undefined(vm, heap),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// A `cpSync` of a directory without `recursive`, Node's own error.
fn directory_without_recursive(path: &str) -> FsError {
    FsError::new(
        DIRECTORY_IS_A_DIRECTORY_CODE,
        format!(
            "Path is a directory: cp returned EISDIR ({path} is a directory (not copied)) {path}"
        ),
    )
    .syscall(SYS_CP)
    .path(path)
}

/// `linkSync(existing, newpath)`: a hard link.
pub(super) fn link<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    if let Some(error) = id_error(ARGUMENT_UID, uid) {
        return throw(vm, heap, state, error);
    }
    if let Some(error) = id_error(ARGUMENT_GID, gid) {
        return throw(vm, heap, state, error);
    }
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
        let errno = last_errno();
        throw(vm, heap, state, from_errno(errno, SYS_LUTIMES, &path))
    }
}

/// `readlinkSync(path)`: where the link points.
pub(super) fn readlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
pub(super) fn realpath<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
        // Node resolves a real path by walking lstats; the failure the
        // script sees is that walk's own
        Err(e) => throw(vm, heap, state, io_error(e, SYS_LSTAT, &path)),
    }
}

/// `symlinkSync(target, path)`.
pub(super) fn symlink<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
        Err(e) => throw(vm, heap, state, io_error_to(e, SYS_SYMLINK, &target, &path)),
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
        let errno = last_errno();
        return throw(vm, heap, state, from_errno(errno, SYS_STATFS, &path));
    }
    // SAFETY: the call above returned 0, so the kernel initialized
    // every field of `raw`.
    let raw = unsafe { raw.assume_init() };
    state.handle_scope(|scope| {
        let object = plain_object(vm, heap, &scope);
        set_number(vm, heap, &scope, object, TYPE_PROPERTY, raw.f_type);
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
