//! The host functions the script calls by descriptor: the reads and
//! writes, the metadata and modes and times of an open file, and the
//! sync calls — all lent from the host's table.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, PermissionsExt};

use vm::{Args, CallInfo, HostCtx, Tagged, Value};

use crate::engine::Host;

use super::args::{content, encode, encoding_name, number};
use super::errors::{id_error, not_a_number, throw};
use super::objects::stats_object;
use super::*;

/// `closeSync(fd)`.
pub(super) fn close<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
pub(super) fn fchmod<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
pub(super) fn fchown<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    if let Some(error) = id_error(ARGUMENT_UID, uid) {
        return throw(vm, heap, state, error);
    }
    if let Some(error) = id_error(ARGUMENT_GID, gid) {
        return throw(vm, heap, state, error);
    }
    let raw = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_FCHOWN, |open| {
            let raw = open.file.as_raw_fd();
            let owner = uid as u32;
            let group = gid as u32;
            // SAFETY: `raw` is the descriptor the table lent; the ids
            // are within `uid_t`'s range (validated before the table
            // was lent; `UNCHANGED_ID` maps to "change nothing").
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
pub(super) fn fdatasync<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
    descriptor_sync(ctx, args, SYS_FDATASYNC, |file| file.sync_data())
}

/// `fsyncSync(fd)`.
pub(super) fn fsync<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    descriptor_sync(ctx, args, SYS_FSYNC, |file| file.sync_all())
}

/// `fstatSync(fd)`.
pub(super) fn fstat<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
pub(super) fn ftruncate<'a>(
    ctx: HostCtx<'a>,
    _call: CallInfo<'_>,
    args: Args,
) -> Tagged<'a, Value> {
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
pub(super) fn futimes<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
pub(super) fn write<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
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
    // the encoding of a string is the fourth argument, after the position
    let bytes = match encoding_name(vm, heap, state, &args, FOURTH_ARGUMENT)
        .and_then(|encoding| encode(content, encoding))
    {
        Ok(bytes) => bytes,
        Err(error) => return throw(vm, heap, state, error),
    };
    let position = number(heap, &args, THIRD_ARGUMENT);
    let written = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_WRITE, |open| {
            if let Some(position) = position {
                // a named position writes there without moving the
                // file's own offset, as Node's does
                let at = position as u64;
                let mut written = 0;
                while written < bytes.len() {
                    let more = open.file.write_at(&bytes[written..], at + written as u64)?;
                    written += more;
                }
                Ok(written)
            } else {
                io::Write::write_all(&mut open.file, &bytes)?;
                Ok(bytes.len())
            }
        });
    match written {
        Ok(written) => state.handle_scope(|scope| {
            let value = scope.handle(Smi::new(written as i64).into_tagged());
            value.as_tagged(heap).erase()
        }),
        Err(error) => throw(vm, heap, state, error),
    }
}

/// `readSync(fd, len[, position])`: the bytes as an array — the
/// engine has no Buffer to read into, so the subset takes the length
/// and answers the bytes (2.6). The count is the array's length.
pub(super) fn read_fd<'a>(ctx: HostCtx<'a>, _call: CallInfo<'_>, args: Args) -> Tagged<'a, Value> {
    let host = ctx.runtime::<Host>();
    let HostCtx {
        vm, heap, state, ..
    } = ctx;
    let (fd, len) = match (number(heap, &args, 0), number(heap, &args, SECOND_ARGUMENT)) {
        (Some(fd), Some(len)) => (fd, len),
        _ => return throw(vm, heap, state, not_a_number(ARGUMENT_FD)),
    };
    let position = number(heap, &args, THIRD_ARGUMENT);
    let read = host
        .fds
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .with(fd, SYS_READ, |open| {
            let wanted = usize::try_from(len).unwrap_or(usize::MAX);
            let mut bytes = vec![0_u8; wanted];
            let mut filled = 0;
            if let Some(position) = position {
                // a named position reads there without moving the
                // file's own offset, as Node's does
                while filled < bytes.len() {
                    let at = position as u64 + filled as u64;
                    match open.file.read_at(&mut bytes[filled..], at)? {
                        0 => break,
                        more => filled += more,
                    }
                }
            } else {
                while filled < bytes.len() {
                    match open.file.read(&mut bytes[filled..])? {
                        0 => break,
                        more => filled += more,
                    }
                }
            }
            bytes.truncate(filled);
            Ok(bytes)
        });
    match read {
        Ok(bytes) => state.handle_scope(|scope| {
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

/// The shared shape of `fsyncSync` and `fdatasyncSync`.
pub(super) fn descriptor_sync<'a>(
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
