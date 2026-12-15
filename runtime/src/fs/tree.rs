//! The tree walk: what a recursive `readdirSync` lists.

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
        let below = Path::new(relative)
            .join(&name)
            .to_string_lossy()
            .into_owned();
        let parent = root.to_string_lossy().into_owned();
        let mode = mode_of(&child.path());
        entries.push((name, parent, below.clone(), mode));
        if (mode & MODE_TYPE_MASK) == MODE_DIRECTORY {
            walk(&child.path(), &below, entries);
        }
    }
}
