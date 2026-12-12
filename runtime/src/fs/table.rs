//! The descriptor table: what `openSync` handed out and not yet
//! given back. It lives in the host, one per engine. A freed slot is
//! lent out again — the table is small and the numbering is its own.

use std::fs::File;
use std::io;

use super::errors::*;
use super::*;

/// One open file of the descriptor table.
#[derive(Debug)]
pub(super) struct OpenFile {
    pub(super) file: File,
    /// The path it was opened by, as the script named it — for errors.
    pub(super) path: String,
}

/// The descriptor table: what `openSync` handed out and not yet given
/// back. It lives in the host, one per engine. A freed slot is lent
/// out again — the table is small and the numbering is its own.
#[derive(Default, Debug)]
pub(crate) struct FdTable {
    slots: Vec<Option<OpenFile>>,
}

/// The first descriptor `openSync` hands out: 0, 1 and 2 are the
/// standard streams, as in Node.
const FIRST_DESCRIPTOR: u32 = 3;

impl FdTable {
    pub(super) fn open(&mut self, file: File, path: String) -> u32 {
        let taken = OpenFile { file, path };
        if let Some(slot) = self.slots.iter().position(Option::is_none) {
            self.slots[slot] = Some(taken);
            return FIRST_DESCRIPTOR + slot as u32;
        }
        self.slots.push(Some(taken));
        FIRST_DESCRIPTOR + (self.slots.len() as u32 - 1)
    }

    pub(super) fn take(&mut self, fd: i64) -> Result<OpenFile, FsError> {
        let slot = self.slot(fd, SYS_CLOSE)?;
        self.slots[slot].take().ok_or_else(|| bad_fd(fd, SYS_CLOSE))
    }

    pub(super) fn with<R>(
        &mut self,
        fd: i64,
        syscall: &'static str,
        work: impl FnOnce(&mut OpenFile) -> io::Result<R>,
    ) -> Result<R, FsError> {
        let slot = self.slot(fd, syscall)?;
        let open = self.slots[slot]
            .as_mut()
            .ok_or_else(|| bad_fd(fd, syscall))?;
        work(open).map_err(|e| io_error(e, syscall, &open.path))
    }

    /// The table's own slot for a descriptor's number.
    pub(super) fn slot(&self, fd: i64, syscall: &'static str) -> Result<usize, FsError> {
        let fd = u32::try_from(fd).map_err(|_| bad_fd(fd, syscall))?;
        let slot = usize::try_from(fd.saturating_sub(FIRST_DESCRIPTOR)).unwrap_or(usize::MAX);
        if slot >= self.slots.len() {
            return Err(bad_fd(i64::from(fd), syscall));
        }
        Ok(slot)
    }
}
