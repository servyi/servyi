//! The tree walks: what a recursive `readdirSync` lists, and what a
//! recursive `cpSync` copies.

use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use super::objects::mode_of;
use super::*;

/// Walk a directory tree, collecting the entries below `root`: each
/// one's name, the directory it sits in (Node's Dirent `path`), the
/// path as the plain recursive read lists it (relative, joined by
/// `/`), and its mode.
pub(super) fn walk(root: &Path, relative: &str, entries: &mut Vec<(String, String, String, u32)>) {
    let Ok(children) = std::fs::read_dir(root) else {
        return;
    };
    for child in children.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let below = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        let parent = root.to_string_lossy().into_owned();
        let mode = mode_of(&child.path());
        entries.push((name, parent, below.clone(), mode));
        if (mode & MODE_TYPE_MASK) == MODE_DIRECTORY {
            walk(&child.path(), &below, entries);
        }
    }
}

/// Copy a tree: every entry below, the directories with their source's
/// mode (Node's own answer; the intermediates above stay default), the
/// links as links, the files with the mode riding along.
/// Copy one path: a symlink as the link itself (Node's default), a
/// directory as a tree with `recursive`, a file's bytes with the mode
/// riding along.
pub(super) fn copy_one(src: &Path, dest: &Path, recursive: bool) -> io::Result<()> {
    let kind = std::fs::symlink_metadata(src)?;
    if kind.file_type().is_symlink() {
        // the link itself, not what it points at
        let target = std::fs::read_link(src)?;
        return std::os::unix::fs::symlink(&target, dest);
    }
    if kind.is_dir() {
        if !recursive {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        return copy_tree(src, dest);
    }
    let _copied = std::fs::copy(src, dest)?;
    Ok(())
}

pub(super) fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dest)?;
    let mode = std::fs::metadata(src)?.mode();
    let mut permissions = std::fs::metadata(dest)?.permissions();
    permissions.set_mode(mode);
    std::fs::set_permissions(dest, permissions)?;
    for child in std::fs::read_dir(src)? {
        let child = child?;
        let name = child.file_name();
        let from = child.path();
        let to = dest.join(&name);
        copy_one(&from, &to, true)?;
    }
    Ok(())
}
