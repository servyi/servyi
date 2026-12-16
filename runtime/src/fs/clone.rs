//! A copy that shares its data with its source, as `copyFileSync` makes
//! one where its mode says `COPYFILE_FICLONE` or
//! `COPYFILE_FICLONE_FORCE`: Linux's `FICLONE`. Where the filesystem
//! cannot clone, the first falls back to a copy of its own and the
//! second fails `ENOTSUP`; across filesystems both fail `EXDEV`. An
//! existing destination is refused first where `COPYFILE_EXCL` is set,
//! and removed first where it is not — so a forced clone that fails
//! leaves nothing there *that this copy made*: a destination that is a
//! link is neither written through nor removed on failure, where node
//! empties the file it points at and takes the link away (measured on
//! node 24.22.3, on a filesystem that cannot clone; node's own doing,
//! not carried — M33). Read off libuv's `uv__fs_copyfile` and
//! measured on node 24.22.3, on tmpfs and on a filesystem that clones.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

/// The bit of a copy's mode that asks for a clone, and lets a copy
/// stand in where the filesystem cannot.
pub(super) const COPYFILE_FICLONE: i32 = 2;
/// The bit that asks for a clone and refuses anything else.
pub(super) const COPYFILE_FICLONE_FORCE: i32 = 4;
/// Both bits: a copy that asks for a clone, one way or the other.
pub(super) const CLONE_BITS: i32 = COPYFILE_FICLONE | COPYFILE_FICLONE_FORCE;

/// What a copy with a clone bit made.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Shared {
    /// The data blocks are the source's own.
    Cloned,
    /// A copy of the bytes: the filesystem does not clone, and the mode
    /// let one stand in.
    Copied,
}

/// Copy `src` onto `dest` as the clone bits of `mode` ask. `exclusive`
/// refuses a destination that is there; `force` is the
/// `COPYFILE_FICLONE_FORCE` bit.
pub(super) fn copy(src: &str, dest: &str, exclusive: bool, force: bool) -> io::Result<Shared> {
    let from = File::open(src)?;
    let permissions = from.metadata()?.permissions();
    // what is there: refused where the copy is exclusive, removed
    // where it is a file — as libuv does before it makes anything. A
    // link is neither: the copy goes through it, and a failure must
    // leave it and what it points at as they stood
    let found = std::fs::symlink_metadata(dest);
    if let Ok(found) = &found {
        if exclusive {
            return Err(io::Error::from_raw_os_error(libc::EEXIST));
        }
        if found.is_file() {
            std::fs::remove_file(dest)?;
        }
    }
    // no truncation: a clone replaces the whole of the destination,
    // and a failed one must not have emptied it through a link first
    let to = OpenOptions::new()
        .write(true)
        .create(true)
        .mode(permissions.mode())
        .open(dest)?;
    // whatever goes wrong from here leaves nothing behind that this
    // copy made, as libuv leaves nothing: the destination it made is
    // removed — a link that was there already is left as it stood, its
    // target never written (M33; node empties and removes it)
    let shared = share(&from, &to, src, dest, force);
    if shared.is_err() {
        drop(to);
        let still = std::fs::symlink_metadata(dest);
        let was_a_link = found
            .as_ref()
            .is_ok_and(|found| found.file_type().is_symlink());
        if !was_a_link && still.is_ok() {
            let _removed = std::fs::remove_file(dest);
        }
    }
    shared
}

/// The clone itself, on two open files; where the filesystem cannot and
/// the mode lets one, a copy of the bytes stands in.
fn share(from: &File, to: &File, src: &str, dest: &str, force: bool) -> io::Result<Shared> {
    let to_fd = to.as_raw_fd();
    let from_fd = from.as_raw_fd();
    let request = libc::FICLONE as libc::c_ulong;
    // SAFETY: a plain ioctl on two descriptors the caller opened and
    // keeps open across the call; the kernel refuses what it cannot do.
    let answer = unsafe { libc::ioctl(to_fd, request, from_fd) };
    let cloned = answer == 0;
    if cloned {
        return Ok(Shared::Cloned);
    }
    let refused = io::Error::last_os_error();
    match refused.raw_os_error() {
        // the filesystem does not clone: the forced copy fails as node
        // reports it, the other is made as a copy of the bytes
        Some(errno) if cannot_clone(errno) && force => {
            Err(io::Error::from_raw_os_error(libc::ENOTSUP))
        }
        Some(errno) if cannot_clone(errno) => {
            let _copied = std::fs::copy(src, dest)?;
            Ok(Shared::Copied)
        }
        _ => Err(refused),
    }
}

/// Whether an errno says the filesystem does not clone — the cases
/// libuv lets a copy stand in for. Anything else is the failure itself.
fn cannot_clone(errno: i32) -> bool {
    matches!(
        errno,
        libc::ENOTSUP | libc::ENOTTY | libc::EINVAL | libc::EBADF | libc::ENOSYS
    )
}
