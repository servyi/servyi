//! The patch mechanics of a recompile (`docs/design.md`, 2.7).
//!
//! The script names a patch — what `git format-patch` makes, a diff with
//! its commit message and its author — and the patch's application is
//! the version check: a patch that applies cleanly matches the code as
//! it is; one that fails, because the code moved on from the base it
//! was made against, is shared with the asking thread and rejected. The
//! swap applies the patch as a commit — its own message, its own author,
//! committed by `servyi-runtime` — and runs the compiled program.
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
/// git's word for rewinding the branch.
const GIT_RESET: &str = "reset";
/// git's word for a hard reset — the worktree with it.
const GIT_HARD: &str = "--hard";
/// How far the undo rewinds: the swap's commit, one back.
const GIT_HEAD_TO_PARENT: &str = "HEAD~1";
/// git's word for a one-shot configuration.
const GIT_CONFIG_FLAG: &str = "-c";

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

/// Rewind the branch by the swap's commit, the worktree with it: the
/// escape when the patched code does not compile — the old code back,
/// nothing committed.
fn undo(agent: &Path) {
    let _ = git(
        agent,
        &[
            GIT_CONFIG_FLAG,
            &format!("user.name={COMMITTER_NAME}"),
            GIT_CONFIG_FLAG,
            &format!("user.email={COMMITTER_MAIL}"),
            GIT_RESET,
            GIT_HARD,
            GIT_HEAD_TO_PARENT,
        ],
    );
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

    /// Apply the patch as a commit, and answer the new code to compile.
    /// The base may have moved since the request: the check runs again
    /// here, where every drive stands at the boundary.
    pub(crate) fn apply(&self) -> Result<String, String> {
        checks(&self.agent, &self.patch)?;
        am(&self.agent, &self.patch)?;
        match std::fs::read_to_string(self.agent.join(crate::context::CODE_FILE)) {
            Ok(code) => Ok(code),
            Err(e) => {
                undo(&self.agent);
                Err(format!("the patched code cannot be read: {e}"))
            }
        }
    }

    /// Rewind the swap's commit, the worktree with it: the escape when
    /// the patched code does not compile — the old code back, nothing
    /// committed.
    pub(crate) fn undo(&self) {
        undo(&self.agent);
    }
}
