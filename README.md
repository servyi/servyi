# servyi

An agent whose transitions are script functions and whose state is a script object. It runs on an embeddable engine ([KetteVM](https://github.com/TriedAngle/KetteVM)) and is driven by Rust threads. Its code lives in `agent/code.ts` and its memory under `agent/`; the whole agent is a git repository.

The design is [`docs/design.md`](docs/design.md): what is specified, what is assumed, and what is still open.

| directory         | what it is                                                              |
|-------------------|-------------------------------------------------------------------------|
| `runtime/`        | the host — threads, contexts and states on the engine (`servyi-runtime`) |
| `keyfile/`        | a key by the file URL of the file that holds it: never an argument (`servyi-keyfile`) |
| `spike/kette-vm/` | the engine measurements behind the design — a workspace of its own      |

## Status

The runtime is built in increments. There so far: the context store and its views, the host functions the script sees (all but `recompile()`), the LLM client, and the loop of one thread with its recovery. Not yet: `recompile()`, and commits to the agent's repository. The design doc's last section says exactly what is implemented and what is not.

## Development

- Build: `cargo build --workspace`
- Test: `cargo test --workspace`
- Lint: the shared Servyi policy — clippy under its flag list, the `servyi-lint` driver, and `cargo doc` with `-D rustdoc::broken_intra_doc_links`, on `nightly-2026-09-21`.

CI runs the tests, that lint policy, and the negative-control gate: every test a PR touches must fail on a fault branch the PR declares.
