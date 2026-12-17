//! `cpSync` as Node 24 does it: read off its own `cp-sync.js` and the
//! bindings under it, and measured (node 24.22.3). The options are
//! validated first, each as Node validates it. Where a filter is given
//! it is asked before anything is read, and again for everything below
//! a directory; the paths are then checked against each other, the
//! destination's missing parents are made, and each entry is taken as
//! it is: a file's bytes with the source's mode, a directory as a tree,
//! a link as a link — its target made absolute unless the options ask
//! for it as it stands. A destination that is already there is
//! overwritten, for `force` is on unless turned off; what cannot be
//! overwritten is refused in Node's own words.

use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use vm::{
    Args, CallInfo, ErasedRuntimeState, Handle, HandleScope, Heap, HostCtx, Object, Tagged,
    ThreadState, Value, VM,
};

use super::args::{dest_argument, option, own_flag, own_flag_or, own_options, path, Place};
use super::clone;
use super::errors::{
    cannot_copy_pipe, cannot_copy_socket, cannot_overwrite_directory, cannot_overwrite_file,
    copy_into_itself, copy_link_onto_own_subtree, copy_same, copy_target_exists,
    directory_without_recursive, filter_not_a_function, incompatible_options, io_error,
    io_error_to, not_a, not_whole, out_of_range, throw, FsError,
};
use super::natives::resolve_path;
use super::values::{self, Kind};
use super::*;

/// The options of a `cpSync`, as Node validated them. `force` is on
/// unless the script turns it off.
pub(super) struct CopyOptions<'s> {
    dereference: bool,
    error_on_exist: bool,
    force: bool,
    preserve_timestamps: bool,
    recursive: bool,
    verbatim_symlinks: bool,
    /// The `COPYFILE_*` bits the script gave.
    mode: i32,
    /// The filter the script gave, rooted for as long as the copy runs.
    filter: Option<Handle<'s, Object>>,
}

/// How a copy stopped.
enum Stopped {
    /// An error Node names by its own code.
    Named(FsError),
    /// A failure of the system: the call that failed, and the path it
    /// names.
    System {
        error: io::Error,
        syscall: &'static str,
        path: String,
    },
    /// A failure that names two paths: a copy, or a link.
    Between {
        error: io::Error,
        syscall: &'static str,
        path: String,
        dest: String,
    },
    /// The filter threw: its exception is the thread's already, and
    /// there is nothing left to say.
    Filter,
}

impl From<FsError> for Stopped {
    fn from(error: FsError) -> Self {
        Stopped::Named(error)
    }
}

/// A failure of the system.
fn system(error: io::Error, syscall: &'static str, path: &str) -> Stopped {
    Stopped::System {
        error,
        syscall,
        path: path.to_string(),
    }
}

/// A failure that names two paths.
fn between(error: io::Error, syscall: &'static str, path: &str, dest: &str) -> Stopped {
    Stopped::Between {
        error,
        syscall,
        path: path.to_string(),
        dest: dest.to_string(),
    }
}

/// The copy's own tools: the engine, the thread, and the scope the
/// filter is rooted in — `'h` for what the call handed the native,
/// `'s` for the scope's own handles.
struct Tools<'h, 's> {
    vm: &'h VM,
    runtime: &'h dyn ErasedRuntimeState,
    heap: &'h mut Heap,
    state: &'h ThreadState,
    scope: &'h HandleScope<'s>,
}

/// `cpSync(src, dest[, options])`: a file, a link, or a tree with
/// `recursive`.
pub(super) fn cp<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let HostCtx {
        vm,
        runtime,
        heap,
        state,
    } = ctx;
    state.handle_scope(|scope| {
        let copied = options(vm, heap, state, &scope, &args).and_then(|mut options| {
            // rooted again, now that no nested scope is open: a handle taken
            // while one was is not kept past it
            options.filter = options
                .filter
                .map(|filter| scope.handle(filter.as_tagged(heap)));
            let src = path(vm, heap, state, &args, FIRST_ARGUMENT, ARGUMENT_SRC)?;
            let dest = dest_argument(vm, heap, state, &args, SECOND_ARGUMENT, ARGUMENT_DEST)?;
            copy(
                Tools {
                    vm,
                    runtime,
                    heap: &mut *heap,
                    state,
                    scope: &scope,
                },
                &src,
                &dest,
                &options,
            )
        });
        match copied {
            Ok(()) => undefined(vm, heap),
            Err(Stopped::Named(error)) => throw(vm, heap, state, error),
            Err(Stopped::System {
                error,
                syscall,
                path,
            }) => throw(vm, heap, state, io_error(error, syscall, &path)),
            Err(Stopped::Between {
                error,
                syscall,
                path,
                dest,
            }) => throw(vm, heap, state, io_error_to(error, syscall, &path, &dest)),
            // the filter's exception is pending already: the sentinel hands it on
            Err(Stopped::Filter) => vm.known().exception.get(heap).erase(),
        }
    })
}

/// The options of a `cpSync`, as Node validates them: an object or
/// nothing; six booleans, each where the options own it — a spread
/// copies own properties only, so an `undefined` one is refused; a
/// `mode` of the `COPYFILE_*` bits; a `filter` that is a function; and
/// `dereference` with `verbatimSymlinks`, which go not together.
fn options<'f, 's>(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &'f HandleScope<'s>,
    args: &Args,
) -> Result<CopyOptions<'f>, Stopped> {
    let _ = own_options(vm, heap, state, args, THIRD_ARGUMENT)?;
    let dereference = own_flag(vm, heap, state, args, THIRD_ARGUMENT, DEREFERENCE_OPTION)?;
    let verbatim_symlinks = own_flag(
        vm,
        heap,
        state,
        args,
        THIRD_ARGUMENT,
        VERBATIM_SYMLINKS_OPTION,
    )?;
    let error_on_exist = own_flag(vm, heap, state, args, THIRD_ARGUMENT, ERROR_ON_EXIST_OPTION)?;
    let force = own_flag_or(vm, heap, state, args, THIRD_ARGUMENT, FORCE_OPTION, true)?;
    let preserve_timestamps = own_flag(
        vm,
        heap,
        state,
        args,
        THIRD_ARGUMENT,
        PRESERVE_TIMESTAMPS_OPTION,
    )?;
    let recursive = own_flag(vm, heap, state, args, THIRD_ARGUMENT, RECURSIVE_OPTION)?;
    let mode = mode_option(vm, heap, state, args, THIRD_ARGUMENT)?;
    if dereference && verbatim_symlinks {
        return Err(incompatible_options(DEREFERENCE_OPTION, VERBATIM_SYMLINKS_OPTION).into());
    }
    let filter = filter_option(vm, heap, state, scope, args, THIRD_ARGUMENT)?;
    Ok(CopyOptions {
        dereference,
        error_on_exist,
        force,
        preserve_timestamps,
        recursive,
        verbatim_symlinks,
        mode,
        filter,
    })
}

/// The `mode` of a `cpSync`: a whole number of the `COPYFILE_*` bits,
/// named as the argument in an error, as Node names it. Nothing named
/// is none of them.
fn mode_option(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    args: &Args,
    index: usize,
) -> Result<i32, Stopped> {
    option(
        vm,
        heap,
        state,
        args,
        Place::own(index, MODE_OPTION),
        |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
            // nothing named is the default
            Kind::Undefined | Kind::Null => Ok(None),
            Kind::Number => {
                let number = rooted.as_tagged(heap).as_number(heap).unwrap_or_default();
                let shown = values::number_text(number, true);
                if !number.is_finite() || number.fract() != 0.0 {
                    return Err(not_whole(ARGUMENT_MODE, &shown));
                }
                if !BINDING_MODE_RANGE.contains(&(number as i32)) {
                    return Err(out_of_range(
                        ARGUMENT_MODE,
                        BINDING_MODE_RANGE_WORDS,
                        &shown,
                    ));
                }
                Ok(Some(number as i32))
            }
            _ => Err(not_a(
                ARGUMENT_MODE,
                NUMBER_TYPE,
                &values::received(vm, heap, state, rooted),
            )),
        },
    )?
    .transpose()
    .map(|found| found.flatten().unwrap_or(NO_MODE))
    .map_err(Stopped::from)
}

/// The `filter` of a `cpSync`: a function, where the options name one —
/// rooted in `scope` for the copy.
fn filter_option<'f, 's>(
    vm: &VM,
    heap: &mut Heap,
    state: &ThreadState,
    scope: &'f HandleScope<'s>,
    args: &Args,
    index: usize,
) -> Result<Option<Handle<'f, Object>>, FsError> {
    option(
        vm,
        heap,
        state,
        args,
        Place::own(index, FILTER_OPTION),
        // `move`: the scope's reference is the copy's own, and a handle
        // read through it is rooted as long
        move |heap, state, rooted| match values::kind(heap, rooted.as_tagged(heap)) {
            Kind::Undefined => Ok(None),
            Kind::Function => Ok(scope
                .cast::<Object>(heap, rooted.as_tagged(heap))
                .map(|filter| scope.handle(filter.as_tagged(heap)))),
            _ => Err(filter_not_a_function(&values::received(
                vm, heap, state, rooted,
            ))),
        },
    )?
    .transpose()
    .map(|found| found.flatten())
}

/// The copy itself: the filter is asked first, then the paths are
/// checked, the destination's missing parents made, and the source
/// taken as what it is.
fn copy(
    mut tools: Tools<'_, '_>,
    src: &str,
    dest: &str,
    options: &CopyOptions<'_>,
) -> Result<(), Stopped> {
    if !permits(&mut tools, options, src, dest)? {
        return Ok(());
    }
    check_paths(src, dest, options)?;
    let dest_there =
        look(dest, options.dereference).map_err(|(error, syscall)| system(error, syscall, dest))?;
    make_parents(dest, dest_there.is_none())?;
    // the source as the options see it: followed, with `dereference`
    let followed = options.dereference;
    take(
        &mut tools,
        src,
        dest,
        options,
        dest_there,
        followed,
        options.mode,
    )
}

/// Whether the filter lets `src` be copied onto `dest`. With no filter,
/// always.
fn permits(
    tools: &mut Tools<'_, '_>,
    options: &CopyOptions<'_>,
    src: &str,
    dest: &str,
) -> Result<bool, Stopped> {
    let Some(filter) = &options.filter else {
        return Ok(true);
    };
    let Tools {
        vm,
        runtime,
        heap,
        state,
        scope,
    } = tools;
    let heap = &mut **heap;
    let undefined = scope.handle(heap.known().undefined.get(heap).erase());
    let mut named = |text: &str| {
        scope.handle(
            vm.interner()
                .intern_str(heap, scope, text)
                .as_tagged(heap)
                .erase(),
        )
    };
    let src = named(src);
    let dest = named(dest);
    // the call's window: the receiver, then the two paths
    let window = scope.stage_handles(&[undefined, src, dest]);
    let answered = HostCtx::enter(
        vm,
        *runtime,
        &mut *heap,
        state,
        filter.erase(),
        window,
        None,
    );
    match answered {
        // rooted at once, as the engine's own access does: the heap is
        // used again to read the answer
        Ok(answer) => {
            let answer = scope.handle(answer);
            Ok(answer.as_tagged(heap).is_truthy(heap))
        }
        Err(_thrown) => Err(Stopped::Filter),
    }
}

/// What is at `path`, following it or not; `None` when nothing is. The
/// pair handed back on failure is the error and the call Node names.
fn look(path: &str, follow: bool) -> Result<Option<Metadata>, (io::Error, &'static str)> {
    let looked = if follow {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    };
    match looked {
        Ok(metadata) => Ok(Some(metadata)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err((e, if follow { SYS_STAT } else { SYS_LSTAT })),
    }
}

/// Node's checks of the two paths against each other, before anything
/// is copied: the source must be there; a path cannot be copied onto
/// itself or into its own subtree; what the destination is may refuse
/// the copy outright; and a directory needs `recursive` — as does a
/// link that is to be followed.
fn check_paths(src: &str, dest: &str, options: &CopyOptions<'_>) -> Result<(), Stopped> {
    // what leads nowhere is not there, as far as a look that follows
    // can tell: the failure is named as the look the options did not ask for
    let followed =
        std::fs::metadata(src).map_err(|error| match (options.dereference, options.recursive) {
            (false, _) => system(error, SYS_LSTAT, src),
            (true, false) => Stopped::Named(directory_without_recursive(src)),
            (true, true) => system(error, SYS_STAT, src),
        })?;
    let own = std::fs::symlink_metadata(src).map_err(|error| system(error, SYS_LSTAT, src))?;
    let src_is_link = own.file_type().is_symlink();
    // a directory, as Node counts one here: what the source leads to
    let src_is_dir = followed.is_dir();
    let from = resolve_path(Path::new(src));
    let onto = resolve_path(Path::new(dest));
    // what the destination is: nothing, or one of the two looks
    let dest_own = std::fs::symlink_metadata(dest);
    let dest_own = match dest_own {
        Ok(metadata) => Some(metadata),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(system(e, SYS_LSTAT, dest)),
    };
    // what the destination leads to, when it leads anywhere at all
    let dest_followed = match &dest_own {
        Some(dest_metadata) if dest_metadata.file_type().is_symlink() => {
            // a link that leads nowhere, or one whose look the kernel
            // refused: nothing there, as far as a look that follows
            // can tell
            std::fs::metadata(dest).ok()
        }
        other => other.clone(),
    };
    // the source as the options count it, and the destination the same
    // way: the pair node compares when it refuses the same file twice
    // over — by its inode, so a hardlink of the source refuses too
    let (counted_src, counted_dest) = if options.dereference {
        (&followed, dest_followed.as_ref())
    } else {
        (&own, dest_own.as_ref())
    };
    if let Some(counted_dest) = counted_dest {
        if identical(counted_src, counted_dest) {
            return Err(Stopped::Named(copy_same(dest)));
        }
    }
    if let Some(dest_metadata) = &dest_own {
        let dest_lstat_is_dir = dest_metadata.is_dir();
        let dest_lstat_is_link = dest_metadata.file_type().is_symlink();
        // a directory onto what is no directory: node 18 counts the
        // destination as lstat sees it — a link is no directory — and
        // node 24 as what it leads to; each refusal stands
        if src_is_dir
            && ((!src_is_link && !dest_lstat_is_dir)
                || dest_followed
                    .as_ref()
                    .is_some_and(|metadata| !metadata.is_dir()))
        {
            return Err(Stopped::Named(cannot_overwrite_file(dest, src)));
        }
        // what is no directory onto a directory: both refuse; a link
        // onto a link is left to the link's own checks, which name the
        // refusal as node 18 does
        if !own.is_dir() && dest_lstat_is_dir && !(src_is_link && dest_lstat_is_link) {
            return Err(Stopped::Named(cannot_overwrite_directory(dest, src)));
        }
    }
    if src_is_dir && is_under(&from, &onto) {
        return Err(Stopped::Named(copy_into_itself(src, dest, dest)));
    }
    // the destination's parents, walked: any one of them the same file
    // as the source is a copy into the source's own subtree, whatever
    // the spelling of the path says
    check_parent_paths(src, counted_src, dest)?;
    // last, the one check the options can answer: a directory needs
    // `recursive` — and so does a link that is to be followed
    if !options.recursive && (src_is_dir || (options.dereference && src_is_link)) {
        return Err(Stopped::Named(directory_without_recursive(src)));
    }
    Ok(())
}

/// Whether two metadata describe the same file, as node counts two
/// paths the same: the device and the inode, both of them.
fn identical(one: &Metadata, other: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    one.ino() != 0 && one.ino() == other.ino() && one.dev() == other.dev()
}

/// Node's walk of the destination's parents: the source, counted as
/// the options count it, against each of them — a link in the
/// destination's own spelling hides the subtree the same way.
fn check_parent_paths(src: &str, counted_src: &Metadata, dest: &str) -> Result<(), Stopped> {
    let src_parent = resolve_path(Path::new(src).parent().unwrap_or(Path::new("")));
    let mut dest_parent = resolve_path(Path::new(dest).parent().unwrap_or(Path::new("")));
    loop {
        if dest_parent == src_parent || dest_parent.as_path() == Path::new(ROOT_DIRECTORY) {
            return Ok(());
        }
        match std::fs::metadata(&dest_parent) {
            // a parent that leads nowhere ends the walk
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(system(e, SYS_STAT, &dest_parent.to_string_lossy()));
            }
            Ok(parent_metadata) => {
                if identical(counted_src, &parent_metadata) {
                    return Err(Stopped::Named(copy_into_itself(src, dest, dest)));
                }
            }
        }
        let Some(up) = dest_parent.parent() else {
            return Ok(());
        };
        let up = resolve_path(up);
        if up == dest_parent {
            return Ok(());
        }
        dest_parent = up;
    }
}

/// The destination's missing parents, made as Node makes them.
fn make_parents(dest: &str, dest_is_missing: bool) -> Result<(), Stopped> {
    if !dest_is_missing {
        return Ok(());
    }
    let Some(parent) = Path::new(dest).parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)
        .map_err(|error| system(error, SYS_MKDIR, &parent.to_string_lossy()))
}

/// One entry — the source itself, or anything below it — copied onto
/// `dest`. `follow` says whether a link is taken as what it leads to;
/// the top of the copy follows the options, and so does everything
/// below when a filter is given, but without one the entries below are
/// taken as they stand, a link as a link. `mode` is the copy's mode for
/// the entry, as far as node makes anything of it.
fn take(
    tools: &mut Tools<'_, '_>,
    src: &str,
    dest: &str,
    options: &CopyOptions<'_>,
    dest_there: Option<Metadata>,
    follow: bool,
    mode: i32,
) -> Result<(), Stopped> {
    let src_there = look(src, follow).map_err(|(error, syscall)| system(error, syscall, src))?;
    let Some(src_metadata) = src_there else {
        return Err(system(
            io::Error::from_raw_os_error(libc::ENOENT),
            if follow { SYS_STAT } else { SYS_LSTAT },
            src,
        ));
    };
    // node copies a device as it copies a file
    use std::os::unix::fs::FileTypeExt as _;
    let file_type = src_metadata.file_type();
    if src_metadata.is_dir() {
        return directory(tools, src, dest, options, &src_metadata, dest_there);
    }
    if file_type.is_symlink() {
        return link(src, dest, options, dest_there);
    }
    if src_metadata.is_file() || file_type.is_char_device() || file_type.is_block_device() {
        return file(src, dest, options, dest_there, mode);
    }
    // what is neither: a socket refuses as its own, a pipe as its own
    if file_type.is_socket() {
        return Err(Stopped::Named(cannot_copy_socket(dest)));
    }
    Err(Stopped::Named(cannot_copy_pipe(dest)))
}

/// Whether `src` is a device node, as node copies one: its bytes read
/// and written, whatever reading it yields.
fn is_device(src: &str) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    std::fs::metadata(src).is_ok_and(|metadata| {
        let file_type = metadata.file_type();
        file_type.is_char_device() || file_type.is_block_device()
    })
}

/// A device, copied as node copies one: the bytes it reads, written to
/// a file made with the device's own mode.
fn copy_device(src: &str, dest: &str) -> Result<(), Stopped> {
    use std::io::Read as _;
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::os::unix::fs::PermissionsExt as _;

    let mode = std::fs::metadata(src)
        .map(|metadata| metadata.permissions().mode() & DEVICE_MODE_MASK)
        .map_err(|error| system(error, SYS_STAT, src))?;
    let mut source = std::fs::File::open(src).map_err(|error| system(error, SYS_OPEN, src))?;
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(dest)
        .map_err(|error| system(error, SYS_OPEN, dest))?;
    let mut buffer = [DEVICE_COPY_ZERO; DEVICE_COPY_CHUNK];
    loop {
        let read = source
            .read(&mut buffer)
            .map_err(|error| system(error, SYS_READ, src))?;
        if read == 0 {
            break;
        }
        target
            .write_all(&buffer[..read])
            .map_err(|error| system(error, SYS_WRITE, dest))?;
    }
    // the mode is set, not left to the umask: node chmods the copy
    // to the device's own
    std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode))
        .map_err(|error| system(error, SYS_CHMOD, dest))
}

/// A file onto `dest`: its bytes with its mode. A `dest` that is there
/// is overwritten — `force` is on by default — unless it is a
/// directory, which is refused; with `force` off, it is left alone, or
/// refused when `errorOnExist` is on.
fn file(
    src: &str,
    dest: &str,
    options: &CopyOptions<'_>,
    dest_there: Option<Metadata>,
    mode: i32,
) -> Result<(), Stopped> {
    if let Some(dest_metadata) = &dest_there {
        if dest_metadata.is_dir() {
            return Err(Stopped::Named(cannot_overwrite_directory(dest, src)));
        }
        if !options.force {
            if options.error_on_exist {
                return Err(Stopped::Named(copy_target_exists(dest)));
            }
            return Ok(());
        }
        // node removes what is there before copying over it: the copy
        // is a new file, not a write through whatever the destination
        // was — a link is replaced, not followed (measured on both
        // generations)
        std::fs::remove_file(dest).map_err(|error| system(error, SYS_UNLINK, dest))?;
    }
    // node copies a device as it copies a file: the bytes it reads,
    // with the device's own mode (measured: `/dev/null` copies as an
    // empty 0666 file, both generations)
    if is_device(src) {
        copy_device(src, dest)?;
    } else if mode & clone::CLONE_BITS != 0 {
        // the exclusive bit is nothing here: node's copy of one file onto
        // another writes over what is there, whatever it says. A
        // destination that was there is written over by the path that
        // names `cp`; a new one by `copyFileSync`
        clone::copy(src, dest, false, mode & clone::COPYFILE_FICLONE_FORCE != 0).map_err(
            |error| {
                between(
                    error,
                    if dest_there.is_some() {
                        SYS_CP
                    } else {
                        SYS_COPYFILE
                    },
                    src,
                    dest,
                )
            },
        )?;
    } else {
        std::fs::copy(src, dest)
            .map(|_copied| ())
            .map_err(|error| between(error, SYS_COPYFILE, src, dest))?;
    }
    if options.preserve_timestamps {
        keep_times(src, dest)?;
    }
    Ok(())
}

/// A directory onto `dest`, as a tree: made when nothing is there —
/// with the source's mode — and merged into otherwise. A `dest` that is
/// no directory is refused, whatever `force` says; with `force` off and
/// `errorOnExist` on, an existing one is too.
fn directory(
    tools: &mut Tools<'_, '_>,
    src: &str,
    dest: &str,
    options: &CopyOptions<'_>,
    src_metadata: &Metadata,
    dest_there: Option<Metadata>,
) -> Result<(), Stopped> {
    let mut made = false;
    match &dest_there {
        None => {
            std::fs::create_dir(dest).map_err(|error| system(error, SYS_MKDIR, dest))?;
            made = true;
        }
        Some(dest_metadata) => {
            if !dest_metadata.is_dir() {
                return Err(Stopped::Named(cannot_overwrite_file(dest, src)));
            }
            if !options.force && options.error_on_exist {
                return Err(Stopped::Named(copy_target_exists(dest)));
            }
        }
    }
    let children = std::fs::read_dir(src).map_err(|error| system(error, SYS_SCANDIR, src))?;
    for child in children {
        let child = child.map_err(|error| system(error, SYS_SCANDIR, src))?;
        let name = child.file_name();
        let from = Path::new(src).join(&name);
        let onto = Path::new(dest).join(&name);
        let (from, onto) = (
            from.to_string_lossy().into_owned(),
            onto.to_string_lossy().into_owned(),
        );
        // with a filter, everything below is asked and taken as the
        // options see it; without one, as it stands
        if options.filter.is_some() {
            if !permits(tools, options, &from, &onto)? {
                continue;
            }
            let below = look(&onto, options.dereference)
                .map_err(|(error, syscall)| system(error, syscall, &onto))?;
            take(
                tools,
                &from,
                &onto,
                options,
                below,
                options.dereference,
                options.mode,
            )?;
        } else {
            let below =
                look(&onto, false).map_err(|(error, syscall)| system(error, syscall, &onto))?;
            // without a filter node copies a tree by its own fast path,
            // which makes nothing of the mode
            take(tools, &from, &onto, options, below, false, NO_MODE)?;
        }
    }
    // on the slow path a directory's own times are kept too; the fast
    // one keeps only the files'
    if options.preserve_timestamps && options.filter.is_some() {
        keep_times(src, dest)?;
    }
    if made {
        set_mode(dest, src_metadata)?;
    }
    Ok(())
}

/// A link onto `dest`: as a link, its target made absolute unless the
/// options ask for it as it stands. A `dest` that is there and no link
/// is never overwritten: the kernel's own `EEXIST`. A link is replaced.
fn link(
    src: &str,
    dest: &str,
    options: &CopyOptions<'_>,
    dest_there: Option<Metadata>,
) -> Result<(), Stopped> {
    let target = std::fs::read_link(src).map_err(|error| system(error, SYS_READLINK, src))?;
    let target = target.to_string_lossy().into_owned();
    let resolved = if options.verbatim_symlinks || Path::new(&target).is_absolute() {
        target
    } else {
        resolve_path(&parent_of(src).join(&target))
            .to_string_lossy()
            .into_owned()
    };
    match dest_there {
        None => make_link(&resolved, dest),
        Some(_) => {
            // what `dest` leads to, if it is a link at all
            let onto = std::fs::read_link(dest);
            match onto {
                Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
                    make_link(&resolved, dest)
                }
                Err(error) => Err(system(error, SYS_READLINK, dest)),
                Ok(onto) => {
                    let onto = onto.to_string_lossy().into_owned();
                    let resolved_onto = if Path::new(&onto).is_absolute() {
                        onto
                    } else {
                        resolve_path(&parent_of(dest).join(&onto))
                            .to_string_lossy()
                            .into_owned()
                    };
                    // the destination's target inside the source's
                    // target — or the two the same — refuses the copy
                    if is_under(Path::new(&resolved), Path::new(&resolved_onto)) {
                        return Err(Stopped::Named(copy_into_itself(
                            &resolved,
                            &resolved_onto,
                            dest,
                        )));
                    }
                    // where the destination leads, if anywhere: a link
                    // that leads nowhere fails here
                    let onto_metadata =
                        std::fs::metadata(dest).map_err(|error| system(error, SYS_STAT, dest))?;
                    // the source's target inside the destination's
                    // target: refusing is what keeps the copy from
                    // unlinking its own source
                    if onto_metadata.is_dir()
                        && is_under(Path::new(&resolved_onto), Path::new(&resolved))
                    {
                        return Err(Stopped::Named(copy_link_onto_own_subtree(
                            &resolved_onto,
                            &resolved,
                            dest,
                        )));
                    }
                    std::fs::remove_file(dest).map_err(|error| system(error, SYS_UNLINK, dest))?;
                    make_link(&resolved, dest)
                }
            }
        }
    }
}

/// A link `dest` to `target`.
fn make_link(target: &str, dest: &str) -> Result<(), Stopped> {
    std::os::unix::fs::symlink(target, dest)
        .map_err(|error| between(error, SYS_SYMLINK, target, dest))
}

/// A file's times, kept from its source — read again after the copy,
/// for the read of the copy has touched the source's access time.
fn keep_times(src: &str, dest: &str) -> Result<(), Stopped> {
    let metadata = std::fs::metadata(src).map_err(|error| system(error, SYS_STAT, src))?;
    let times = [
        libc::timespec {
            tv_sec: metadata.atime(),
            tv_nsec: metadata.atime_nsec(),
        },
        libc::timespec {
            tv_sec: metadata.mtime(),
            tv_nsec: metadata.mtime_nsec(),
        },
    ];
    let c = cstring(dest);
    let path_ptr = c.as_ptr();
    let times_ptr = times.as_ptr();
    // SAFETY: `path_ptr` is `c`'s own bytes and `times_ptr` is `times`', both
    // alive across the call.
    let set = unsafe { libc::utimensat(libc::AT_FDCWD, path_ptr, times_ptr, TIMES_OF_THE_PATH) };
    if set == 0 {
        Ok(())
    } else {
        Err(system(io::Error::last_os_error(), SYS_UTIME, dest))
    }
}

/// A made path's mode, as its source's.
fn set_mode(dest: &str, src_metadata: &Metadata) -> Result<(), Stopped> {
    let mut permissions = std::fs::metadata(dest)
        .map_err(|error| system(error, SYS_STAT, dest))?
        .permissions();
    permissions.set_mode(src_metadata.mode());
    std::fs::set_permissions(dest, permissions).map_err(|error| system(error, SYS_CHMOD, dest))
}

/// The directory a path is in.
fn parent_of(path: &str) -> PathBuf {
    Path::new(path)
        .parent()
        .unwrap_or(Path::new(ROOT_DIRECTORY))
        .to_path_buf()
}

/// Whether `path` is `base` itself or below it, component by component.
fn is_under(base: &Path, path: &Path) -> bool {
    path.strip_prefix(base).is_ok()
}

const ROOT_DIRECTORY: &str = "/";
/// The device copy reads in these.
const DEVICE_COPY_CHUNK: usize = 64 * 1024;
/// A device's mode, as the copy keeps it: the permission bits.
const DEVICE_MODE_MASK: u32 = 0o7777;
/// The buffer starts empty.
const DEVICE_COPY_ZERO: u8 = 0;
/// `utimensat` without a flag: the times of what the path names.
const TIMES_OF_THE_PATH: libc::c_int = 0;
