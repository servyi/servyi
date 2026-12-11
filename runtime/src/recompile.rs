//! The patch mechanics of a recompile (`docs/design.md`, 2.7).
//!
//! The script names a patch — a git diff against the committed code —
//! and the patch's application is the version check: a patch that
//! applies cleanly matches the code as it is; one that fails, because
//! the code moved on from the base it was made against, is shared with
//! the asking thread and rejected. The swap applies the patch, commits
//! the result (`servyi-runtime` is the author), and runs the compiled
//! program.
//!
//! The agent directory is a git repository (2.10); until the binary
//! ensures that itself (#27), a directory that is not one is a swap
//! failure to the asking thread, not a silent skip.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The name the swap's commits carry.
const COMMIT_AUTHOR_NAME: &str = "servyi-runtime";
/// The mail address the swap's commits carry.
const COMMIT_AUTHOR_MAIL: &str = "servyi-runtime@agent";
/// The command that works the agent's repository.
const REPOSITORY_TOOL: &str = "git";
/// git's word for the repository to work in.
const GIT_IN: &str = "-C";
/// git's word for applying a patch.
const GIT_APPLY: &str = "apply";
/// git's word for applying without touching anything.
const GIT_CHECK: &str = "--check";
/// git's word for putting a file back as committed.
const GIT_CHECKOUT: &str = "checkout";
/// git's word for separating paths from options.
const GIT_PATHS_AFTER: &str = "--";
/// git's word for committing.
const GIT_COMMIT: &str = "commit";
/// git's word for the commit message flag.
const GIT_MESSAGE_FLAG: &str = "-m";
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

/// Apply the patch for real.
fn apply(agent: &Path, patch: &Path) -> Result<(), String> {
    git(agent, &[GIT_APPLY, &patch.to_string_lossy()]).map(|_ok| ())
}

/// Put the code back as it was committed: the escape when the patched
/// code does not compile, or the commit fails — the old code stays.
fn revert(agent: &Path) -> Result<(), String> {
    git(
        agent,
        &[GIT_CHECKOUT, GIT_PATHS_AFTER, crate::context::CODE_FILE],
    )
    .map(|_ok| ())
}

/// Commit the applied code, as `servyi-runtime`, with the message the
/// asking thread chose (or the patch's name). The commit is the record:
/// the patch's diff, against the base it applied to.
pub(crate) fn commit(agent: &Path, message: &str) -> Result<String, String> {
    git(
        agent,
        &[
            GIT_CONFIG_FLAG,
            &format!("user.name={COMMIT_AUTHOR_NAME}"),
            GIT_CONFIG_FLAG,
            &format!("user.email={COMMIT_AUTHOR_MAIL}"),
            GIT_COMMIT,
            GIT_MESSAGE_FLAG,
            message,
            GIT_PATHS_AFTER,
            crate::context::CODE_FILE,
        ],
    )
}

/// The swap of one recompile, in the agent's repository — in the order
/// the design rules (2.7): apply the patch, check that the patched code
/// compiles, commit it, and only then let it run. The phases are
/// separate so the compile failure comes before the commit: the old
/// code is put back, nothing is committed, and the failure is the
/// asking thread's to read.
pub(crate) struct Swap {
    agent: PathBuf,
    patch: PathBuf,
    message: String,
}

impl Swap {
    /// One swap: the patch `patch` (already named under the agent's
    /// tree), committed with `message`.
    pub(crate) fn new(agent: &Path, patch: &Path, message: &str) -> Self {
        Self {
            agent: agent.to_path_buf(),
            patch: patch.to_path_buf(),
            message: message.to_string(),
        }
    }

    /// Apply the patch, and answer the new code to compile. On failure
    /// the code is left as it was — the patch never applied, or applied
    /// and reverted.
    pub(crate) fn apply(&self) -> Result<String, String> {
        // the base may have moved since the request: the check runs
        // again here, where every drive stands at the boundary
        checks(&self.agent, &self.patch)?;
        apply(&self.agent, &self.patch)?;
        match std::fs::read_to_string(self.agent.join(crate::context::CODE_FILE)) {
            Ok(code) => Ok(code),
            Err(e) => {
                let _ = revert(&self.agent);
                Err(format!("the patched code cannot be read: {e}"))
            }
        }
    }

    /// Put the code back as it was committed: the escape when the
    /// patched code does not compile, or the commit fails — the old code
    /// stays, nothing is committed.
    pub(crate) fn revert(&self) {
        let _ = revert(&self.agent);
    }

    /// Commit the applied code, as `servyi-runtime`, with the message.
    /// Only for code that applied and compiled: the commit is the record
    /// of a swap that happened.
    pub(crate) fn commit(&self) -> Result<String, String> {
        commit(&self.agent, &self.message)
    }
}
