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
//! compile (the try is `git apply` on the agent's tree itself, undone by
//! a restore of the one file when the compile fails — the code alone,
//! never the tree, whose other files are not the swap's to touch), and
//! after the commit there is no automated rollback; a throw at run is a
//! fault for the normal fixing loop. The commit is `git am` — the patch's own message, its own
//! author, committed by `servyi-runtime` — which applies the patch
//! itself, so the try is undone first: what was compiled is exactly
//! what is committed, for the try was applied on the committed truth,
//! any uncommitted change to the code wiped before it (a bare write is
//! never loaded and never trusted, 2.7).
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
/// git's word for restoring a file.
const GIT_CHECKOUT: &str = "checkout";
/// What the restores go back to: the committed truth.
const GIT_HEAD: &str = "HEAD";
/// git's word for what follows the paths, not the options.
const GIT_PATHS: &str = "--";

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

    /// The patched code, applied to the agent's tree itself (the
    /// maintainer's loop: `git apply` is the try): any uncommitted
    /// change to the code is wiped first — a bare write is never loaded
    /// and never trusted (2.7), and the wipe is what makes it so — the
    /// patch applied on the committed truth, and the patched `code.ts`
    /// read back. The tree holds the try uncommitted; the setup lock
    /// covers the window, and the startup reset (#35) the crash. The
    /// base may have moved since the request: the application is the
    /// check, run again here, where every drive stands at the boundary.
    ///
    /// The wipe and the undo are of the ONE file — the code — for the
    /// tree holds more than the code: the states, soon committed per
    /// the design (2.10, #17), whose uncommitted writes are not the
    /// swap's to touch (ruled 2026-12-20: only the one file).
    pub(crate) fn code(&self) -> Result<String, String> {
        restore(&self.agent)?;
        git(&self.agent, &[GIT_APPLY, &self.patch.to_string_lossy()]).map(|_applied| ())?;
        std::fs::read_to_string(self.agent.join(crate::context::CODE_FILE))
            .map_err(|e| format!("the patched code cannot be read: {e}"))
    }

    /// The try, undone: the one file back to its committed truth,
    /// nothing applied — the escape when the patched code does not
    /// compile. Nothing is committed that does not compile (the
    /// maintainer's loop, M40). The undo's own failure is answered,
    /// never swallowed — it joins the report.
    pub(crate) fn revert(&self) -> Result<(), String> {
        restore(&self.agent)
    }

    /// The commit, after the compile: the try undone and the patch
    /// applied again as the commit — `git am`, the patch's own message,
    /// its own author, committed by `servyi-runtime`. What was compiled
    /// is exactly what is committed, for the try was applied on the
    /// committed truth. Done after this (M40): no automated rollback, a
    /// throw at run is a fault for the normal fixing loop.
    pub(crate) fn commit(&self) -> Result<(), String> {
        restore(&self.agent)?;
        am(&self.agent, &self.patch)
    }
}

/// The one file back to its committed truth — the code alone, never
/// the tree: the states that will live in the repository (2.10, #17)
/// are not the swap's to touch. Its own failure is answered, never
/// swallowed: the failure is the asking thread's to read wherever it
/// lands (M45).
fn restore(agent: &Path) -> Result<(), String> {
    git(
        agent,
        &[GIT_CHECKOUT, GIT_HEAD, GIT_PATHS, crate::context::CODE_FILE],
    )
    .map(|_restored| ())
}
