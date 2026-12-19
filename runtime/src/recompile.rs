//! The patch mechanics of a recompile (`docs/design.md`, 2.7).
//!
//! The script names a patch — what `git format-patch` makes, a diff with
//! its commit message and its author — and the patch's application is
//! the version check: a patch that applies cleanly matches the code as
//! it is; one that fails, because the code moved on from the base it
//! was made against, is shared with the asking thread and rejected.
//!
//! The swap is the maintainer's loop (ruled 2026-12-20, the review of
//! PR #33): apply the patch, try to compile, and only when it compiles,
//! commit and replace the code — nothing is committed that does not
//! compile, and after the commit there is no automated rollback; a
//! throw at run is a fault for the normal fixing loop. The application
//! before the commit happens to a copy of the agent's tree, so the tree
//! itself holds nothing uncommitted at any point: the commit — `git am`,
//! the patch's own message, its own author, committed by
//! `servyi-runtime` — is the first and only change to it.
//!
//! The agent directory is a git repository (2.10); until the binary
//! ensures that itself (#27), a directory that is not one is a swap
//! failure to the asking thread, not a silent skip.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The name the swap commits under — the committer, for the patch
/// carries its own author.
const COMMITTER_NAME: &str = "servyi-runtime";
/// The mail address the swap commits under.
const COMMITTER_MAIL: &str = "servyi-runtime@agent";
/// The command that works the agent's repository.
const REPOSITORY_TOOL: &str = "git";
/// git's word for the repository to work in.
const GIT_IN: &str = "-C";
/// git's word for applying a patch.
const GIT_APPLY: &str = "apply";
/// git's word for applying without touching anything.
const GIT_CHECK: &str = "--check";
/// git's word for applying a mailed patch as a commit.
const GIT_AM: &str = "am";
/// git's word for a one-shot configuration.
const GIT_CONFIG_FLAG: &str = "-c";
/// The tool that copies the agent's tree to the scratch.
const TREE_COPY_TOOL: &str = "cp";
/// Its word for a recursive copy.
const TREE_COPY_RECURSIVE: &str = "-a";

/// Run `git` in `agent` with `args`, answering its output or its
/// failure — stderr included, for it is the message a rejected patch
/// shares.
fn git(agent: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(REPOSITORY_TOOL)
        .arg(GIT_IN)
        .arg(agent)
        .args(args)
        .output()
        .map_err(|e| format!("git could not be run: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).to_string())
    }
}

/// The patch `path` as the script names it — relative, under the agent's
/// tree: the code the agent installs lives in its own repository. A path
/// that leaves the tree is not refused for safety (the agent may read and
/// write every file of its container) but for convention: the commit the
/// swap makes is of this tree.
pub(crate) fn patch_path(agent: &Path, path: &str) -> Result<PathBuf, String> {
    let named = Path::new(path);
    if named.is_absolute() {
        return Err(format!(
            "the patch is named as an absolute path: {path} — name it under the agent's tree"
        ));
    }
    if named
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(format!(
            "the patch is named outside the agent's tree: {path}"
        ));
    }
    Ok(agent.join(named))
}

/// Whether the patch applies cleanly to the code as it is. `git apply
/// --check` reads the tree and changes nothing, so a concurrent setup's
/// read cannot meet a half-applied file.
pub(crate) fn checks(agent: &Path, patch: &Path) -> Result<(), String> {
    git(agent, &[GIT_APPLY, GIT_CHECK, &patch.to_string_lossy()]).map(|_ok| ())
}

/// Apply the patch as a commit: its own message and author, committed
/// by `servyi-runtime`.
fn am(agent: &Path, patch: &Path) -> Result<(), String> {
    git(
        agent,
        &[
            GIT_CONFIG_FLAG,
            &format!("user.name={COMMITTER_NAME}"),
            GIT_CONFIG_FLAG,
            &format!("user.email={COMMITTER_MAIL}"),
            GIT_AM,
            &patch.to_string_lossy(),
        ],
    )
    .map(|_ok| ())
}

/// The swap of one recompile, in the agent's repository: apply the
/// patch as a commit — its own message, its own author, committed by
/// `servyi-runtime` — and answer the new code to compile and run. The
/// commit is undone when the patched code does not compile: the old
/// code back, nothing committed, the failure the asking thread's to
/// read. It all happens under the setup lock at the boundary, so no
/// drive meets the commit that is about to be undone.
pub(crate) struct Swap {
    agent: PathBuf,
    patch: PathBuf,
}

impl Swap {
    /// One swap: the patch `patch` (already named under the agent's
    /// tree).
    pub(crate) fn new(agent: &Path, patch: &Path) -> Self {
        Self {
            agent: agent.to_path_buf(),
            patch: patch.to_path_buf(),
        }
    }

    /// The patched code, nothing yet applied to the agent's tree: the
    /// tree is copied to a scratch and the patch applied to the copy,
    /// and the patched `code.ts` read back — the text the compile runs
    /// against before anything is committed (the maintainer's loop:
    /// apply, try to compile, commit). The base may have moved since
    /// the request: the application is the check, and it runs again
    /// here, where every drive stands at the boundary.
    pub(crate) fn code(&self) -> Result<String, String> {
        // one scratch per swap: the setup lock serializes the swaps of
        // one engine, but each engine has its own, and more than one
        // agent can be swapping at once
        let held = SCRATCH_NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let scratch =
            std::env::temp_dir().join(format!("servyi-recompile-{}-{held}", std::process::id()));
        let _gone = Scratch::held(&scratch);
        let _existing = std::fs::remove_dir_all(&scratch);
        copy_tree(&self.agent, &scratch)?;
        let applied = git(&scratch, &[GIT_APPLY, &self.patch.to_string_lossy()]);
        let code = applied.and_then(|_applied| {
            std::fs::read_to_string(scratch.join(crate::context::CODE_FILE))
                .map_err(|e| format!("the patched code cannot be read: {e}"))
        });
        code
    }

    /// The commit, after the compile: `git am` — the patch's own
    /// message, its own author, committed by `servyi-runtime` — the
    /// first and only change to the agent's tree. Done after this: no
    /// automated rollback, a throw at run is a fault for the normal
    /// fixing loop.
    pub(crate) fn commit(&self) -> Result<(), String> {
        am(&self.agent, &self.patch)
    }
}

/// The scratch counter: one scratch per swap, whatever engines are
/// swapping at once.
static SCRATCH_NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A scratch directory, removed when the swap is done with it.
struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn held(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Copy a directory tree — the agent's, with its repository, to the
/// scratch the patch is applied to.
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let copied = std::process::Command::new(TREE_COPY_TOOL)
        .args([TREE_COPY_RECURSIVE])
        .arg(from)
        .arg(to)
        .output()
        .map_err(|e| format!("the tree could not be copied: {e}"))?;
    if copied.status.success() {
        Ok(())
    } else {
        Err(format!(
            "the tree could not be copied: {}",
            String::from_utf8_lossy(&copied.stderr)
        ))
    }
}
