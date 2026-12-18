# Agents

## Commands

Use the toolchain CI pins, `nightly-2026-09-21`, for everything that is checked there.

- Build: `cargo +nightly-2026-09-21 build --workspace`
- Test: `cargo +nightly-2026-09-21 test --workspace`
- Lint: CI runs the shared Servyi policy from servyi/lints (`.github/actions/lint-policy/action.yml`): clippy under its flag list, the servyi-lint driver, and `cargo doc` with `-D rustdoc::broken_intra_doc_links`.
- Format: `cargo +nightly-2026-09-21 fmt -p servyi-runtime`. The crate is rustfmt-formatted; keep it so.
- Live tests: `cargo +nightly-2026-09-21 test -p servyi-runtime --test live -- --ignored`. They are skipped unless asked for: they ask the real provider. Inside a container they need `SERVYI_LLM_BASE` and `SERVYI_LLM_MODEL`, and hold no key (`runtime/live/main.rs`).
- Engine measurements: `spike/kette-vm` — its own workspace, so that the repository's build, test and lint commands leave it out; see its README.

## Layout

- `docs/design.md` is the design and the specification. Read it before working on anything new.
- `runtime/` is the crate `servyi-runtime`: the host of the design. Each module names the section it implements — `context.rs` (the messages, 2.5), `engine.rs` (the engine and the host functions, 2.1 and 2.6), `script.rs` (how a value leaves the script, 2.3), `llm.rs` (the LLM a thread asks, 2.2 and 2.9), `task.rs` (the loop of one thread, 3) — and `context_id.rs` holds `ContextId`, carried over from the earlier repository.
- `spike/kette-vm/` holds the engine measurements the design cites, at the commit the design was written against.
- The root holds the workspace: its manifest, the lock file, `clippy.toml`, this file, and CI.

## Direction

This is the design in `docs/design.md`: a task's transitions are script functions and its state is a script object, running in an embeddable engine (KetteVM/OVM) and driven by a Rust thread. The agent's code lives in `agent/code.ts`, and the whole agent — its code and its memory — is a git repository.

- The design doc keeps three kinds of statement apart: **specified**, *assumed*, and **[Qn]** open. Never resolve an open question or an assumption by guessing. Ask, then record the answer in the doc.
- The design doc marks each engine fact as read from its source or as measured by `spike/kette-vm/`, both at commit `c856ff7`, and each fact about the real provider as measured. Do not present a fact as measured unless a test or the spike measures it.
- This repository is the new direction alone. The two-piece Rust checkpointing/handle library it replaces is not here: it stays in `servyi/states`, the record of the earlier direction. Do not port from it.

## Working rules for the design

- Design decisions belong to the maintainers. Implement what is specified; for what is only assumed or open, ask first.
- Facts about the engine come from its documentation, its source, or a measurement, never from assumption. If a claim about the engine is needed and none of these is at hand, say so.
- The state object is plain data: it has to survive a JSON round trip unchanged.
- Runtime soundness checks belong to the engine. Do not reimplement them here.
- **Every thread of an engine has the same global object** (design, M19). A transition defined on it reaches every thread at once — and whatever a thread keeps in a global is every thread's to overwrite.
- **A value leaves the script by name.** The host reads a property with `Object::get_property` under a handle scope and roots the result at once. Never promote the word that `eval` or `execute` returns with `from_value_unchecked`; such a word is read only as a small integer (design, M12). What is one thread's — its state, the report the host reads back — is to be held by the Rust thread as a handle and passed to the script, not put on the global.
- **One thread's own never touches the global.** The state and the report object are arguments of the shim functions; the state a transition returns leaves on the report; a thread's own context is `get_current_context()` with no argument, its id `context_id()` (2.6, M19 fixed). A test runs two threads at once on one engine — no test may put one thread's data on the global object.
- **The engine's shape machinery races when two threads add properties to one object at once** (design, M20): every script evaluation that adds to the global object — the code, the shim, a thread's report, a repair, a recompile's swap — runs under the Runner's one lock, waited for inside `enter_syscall` (I8). Do not add script that writes the global object outside that lock. A drive reads `agent/code.ts` under the same hold, so a swap and a drive's setup never interleave.
- **A concurrent test is deterministic by construction, never by the scheduler's grace** (said by a maintainer, 2026-12-11, on PR #26): a shared gate that no thread passes before every sharing drive has asked once, so every drive has begun and read the code it began with; a loop the thread cannot leave before the code changes, so its Result can only come from the new code; a bound on the loop, so a recompile that never comes fails the test instead of hanging it. The first round only asks — a drive parked at the recompile boundary before the gate opens would wait for an asker that waits for it.
- **A recompile is a patch, swapped at a boundary, never mid-transition** (design, 2.7, I4, M22): `recompile(patch)` names what `git format-patch` makes — the diff carries its own commit message and author, so there is no message argument. Applying it is the version check — at the asking site, an unappliable patch shares git's message and is rejected; the first ask wins, a second is refused. Every drive stands at its boundary inside `enter_syscall`; the last to arrive applies the patch as a commit (its own message and author, committed by `servyi-runtime`), compiles it — failure undoes the commit, the code back, nothing committed — and runs it. Nothing caches a transition across the swap (I9). The agent directory must be a git repository (#27); until the binary ensures it, a directory without one is an error to the asking thread.
- **The script's `fs` is Node's `fs` on the container's `/` — no jail** (design 2.6, M23, the maintainer's word 2026-12-11): the global `fs` carries the synchronous surface, and paths resolve exactly as Node's do — absolute as given, relative to the process's working directory. Never add path resolution, jailing, or an "agent root" to it: the container itself is the bound (nothing outside it is reachable, so no secret is). A failed call throws a Node-shaped error object — `code`, `errno`, `syscall`, `path`, `message`; a type error carries only `code` and `message`. A test that asserts a syscall failure reads the error's properties; a test of the surface binds **absolute** paths to its own temporary directory — a relative path lands in the process's working directory, where a previous run's leftovers turn `mkdirSync` into `EEXIST` (seen, 2026-12-12).
- **Register every native before the first `attach()`.** Afterwards the VM is shared and `register_native` panics.
- **The engine's tools are not the script's.** The engine installs `KetteTools` on the global object, and its `evalFile` reads a file of the host's for whoever calls it, outside any root (design, M21). `Host::setup` takes the object away before any script runs. Never give it back, and never let script reach the file system except through a host function that bounds what it may touch.
- **One engine per case in a survey.** Snippets sharing an engine inherit each other's top-level `const` and `class` names, and fail for that reason alone (design, M7).
- **An observed difference between KetteVM and Node/v8 is an upstream issue, not a local fact to keep** (said by a maintainer, 2026-12-13): file it in [`TriedAngle/KetteVM`](https://github.com/TriedAngle/KetteVM) with a snippet that shows the difference — the issue's JS code is executed in both engines by their CI, and every snippet in an issue becomes a test case for the patch that fixes it, so keep each snippet minimal, self-contained, and free of this repository's surface (plain JS and `console.log` only; show the expected answer in a comment). The comparison suite (`runtime/tests/fs_conformance.rs`) is where such differences surface; record the workaround's reason here while the issue is open, and drop the workaround when the fix lands.
- **Node is the `fs` module's spec, one to one; an abort is the only divergence** (ruled 2026-12-17): mirror every Node behavior exactly, the inconsistent ones included — an uncoded `TypeError`, an empty string for a closed descriptor's read, data destroyed by a failed copy — and never invent a "kinder" answer. The single exception: **a Node that aborts is a defect, and this runtime must never abort** — on an aborting path, answer in a defined, reasonable way and say so in the design. Every divergence from Node, kept or fixed, is pinned by a test that runs Node first and compares: Node crashes — no comparison, assert only that this runtime does not; Node answers — the answer must be the same, so a Node change turns the pin red and the runtime follows. The comparison suite is the pin for the paths Node runs; the divergence pins are it for the paths Node can die on. Where Node's generations disagree (18 against 24 — same-target file links, the directory-level `errorOnExist`, the `dereference` link's `EISDIR`), the runtime mirrors the generation the comparison case pins and the case's version gate carries the stable part: that gate is load-bearing, not leniency — do not "clean it up" into a red suite. Read Node's own source before guessing at its checks (M36: the link refusals' codes were crossed, the same-path refusal was lexical where Node's is inode identity, and a forced copy removes the destination before copying — all read off `cp-sync.js` and measured). Where the generations disagree, **the most up-to-date node is the spec** (ruled 2026-12-18): the same-file refusal counts a link to the file (the newest's `equivalent` follows both paths), the link-into-its-own-subtree refusal answers the newest's `ERR_FS_CP_DIR_TO_NON_DIR`, and the closed-descriptor read's spec is the newest node's abort — a pin declares its spec's floor (`requires-node-24+` in its source), compares only where the node at hand is at it, and below the floor asserts this runtime's survival alone (M37).
- **The KetteVM gaps we print around, each with its issue** (measured 2026-12-16; every one open upstream): `String.prototype` carries no methods at all ([#118](https://github.com/TriedAngle/KetteVM/issues/118)); an unpaired surrogate in a literal reads as five characters ([#119](https://github.com/TriedAngle/KetteVM/issues/119)); `Array.prototype` lacks `concat`, `filter`, `splice`, `every`, `some`, `find`, `flat`, `flatMap`, `entries`, `keys` ([#121](https://github.com/TriedAngle/KetteVM/issues/121)); the constructor statics `String.fromCharCode`/`fromCodePoint`/`raw`, `Object.keys`/`entries`/`values`/`assign`, `Array.from`, `Math.hypot` and the global `encodeURIComponent` are absent ([#122](https://github.com/TriedAngle/KetteVM/issues/122)); `new` on a host-registered native throws `TypeError: invalid operand type` ([#123](https://github.com/TriedAngle/KetteVM/issues/123)) — which is why `fs.Stats()`/`fs.Dirent()` answer blanks on plain calls and Node's `new`-shape cannot be given. The comparison cases use only the measured-present set; when a fix lands, its issue leaves this list and the printing-around goes.
  - *Recorded workaround* — [`TriedAngle/KetteVM#119`](https://github.com/TriedAngle/KetteVM/issues/119), open since 2026-12-15: an unpaired surrogate written as a `\uXXXX` literal is read as five characters (`'\ud800'.length` is 5), so no case writes one as a literal; `encodings_names.js` builds the string from bytes (`fs.readFileSync(path, 'ucs2')` of `61 00 00 d8 7a 00`), which both engines read the same. Drop this line and the case's comment when the fix lands.
- No claim without evidence. Report what was run (compiler output, test, measurement), and do not call something verified that was only reasoned about.

## Key Rules

- **Inside a container, hold no key at all.** The key files live under `/fuse`, a mount called `gatekeeper`: a read is granted, denied, or held open without end — none of it is a bug to work around. Never try to read one here, and never put a key on a command line, in a variable, in a log, or in anything handed to an agent.
- **The LLM service runs on the host**, where it is permitted to see the keys. It is a crate of the `servex` workspace, [`servyi/servex`](https://github.com/servyi/servex); this repository only tests against it, by git dependency. Who runs outside starts it there, with its configuration as text and the keys in it as text:
  - outside, in a clone of that repository: `cargo build --release`, then
    `llm-service --listen 0.0.0.0:8787 --config '{"provider":"zai","url":"https://api.z.ai/api/coding/paas/v4","keys":["…","…"]}'`
  - inside: the runtime's client with no key, its base URL `http://host.docker.internal:8787` (`SERVYI_LLM_BASE`, `SERVYI_LLM_MODEL`). With several providers configured, the model names one as `zai/glm-5.3-flash`.
- **The runtime has no way to get a key, and must never get one.** Its client takes an address and nothing else: no key file, no variable, no authorization of its own. Nothing in this repository reads a key file.
- **Never hand a test a key file — not a dummy one.** A test of the client goes through the real service, started in front of a scripted provider (`runtime/tests/llm.rs`); the provider sees the service's key, and the client has none to leak. A test that reads a file is one fault away from reading a real one: a test given a dummy key file opened a real key's path under a fault branch (2026-12-08). The same goes for a fault branch: before running one, ask what a fault could make a test open.

## ContextId Rules

- **`ContextId` Clone is illegal.** Cloning resets `child_counter`, producing duplicate child IDs. There is no `Clone` impl and there must never be one.
- The `ContextId` `Display` output is the dotted name (e.g., `1.2.3`), not the raw `u64` id.
- Context ids come from one counter for the whole process, so threads of tests that run in parallel never share a name.

## Live tests

- The live tests are a test target of their own at `runtime/live/main.rs`, not under `runtime/tests/`. They are skipped unless asked for and need the real provider, so they cannot fail in CI — and the negative-control gate, which rules on everything under a crate's `tests/` and `src/`, requires every changed test to fail on a fault branch. Outside those directories a file is the gate's "review-covered".
- They are still tests, and a change to them is still reviewed by a human. Say in the PR body when the live tests changed, and what was run by hand.

## PRs and the negative-control gate

- Every test a PR touches must fail on a fault branch the PR declares, in its body, under `Negative Control:`. Each fault branch is the PR's head plus a fault in production code only: no test region may differ from the head's.
- **Write the body before pushing a changed head.** The gate reads the declared branches from the push event, so a body edited after the push is not seen until the next push.
- **Push the fault branches before the head.** The head's push is the event that starts the gate; everything the gate reads — branches and body alike — must already be there. Pushing the head first and the branches after is not a race to blame on CI: it is the wrong order, and it has cost three red rounds relearning it (2026-12-16/17). Order: fault branches, then the head, and never the other way.
- Commit before making fault branches: a fault branch is built from the committed head, and an uncommitted change would end up inside the branches instead. `/tmp` scripts come and go; the rule stays.
- The gate has half an hour, and every declared branch is built and run in it: count the branches accordingly.
- **Verify a fault branch before declaring it**: run the tests on it and check what fails. It must fail the tests it is for, and only those — a fault an old test already catches is rejected (the fault proves nothing about the new tests), and a fault that only sometimes fails is no control at all: a report name shared between two threads was defeated by the host rooting its handle, and the test met the race too rarely to fail. A negative control fails deterministically, or it is not one.
- The gate reads the PR body as it stood when the push event fired (`pull_request` default types carry no `edited`): the body's branches are the ones it fetches. Write the body before the push — a body edited after it is seen only at the next push.

## Code Quality

- Never bypass compiler warnings with `#[allow(...)]` or similar suppression attributes.
- No code duplication. Use good abstractions and put common code into logically self-contained submodules.
- Tests must never document or assert known buggy behavior. If a test reveals a bug, fix the code rather than encoding the buggy behavior as an expected result.
