# KetteVM spike

Measurements behind the "Measured" rows of [`docs/design.md`](../../docs/design.md),
taken against [KetteVM](https://github.com/TriedAngle/KetteVM) at commit `c856ff7`.
Every experiment prints `[En] PASS`, `[En] FAIL: ..`, or — for the stall
experiments — what it observed. A name the program does not know is an
error (exit 2), never a silent success.

```
cargo run -- all        E1..E5, E7, E9, E10
cargo run -- e7         one experiment (e1..e5, e7, e9, e10)
cargo run -- e6         the stall: an explicit collection waits for an attached thread idle outside enter_syscall
cargo run -- e8         the stall: allocation alone waits for it
cargo run -- e11a       a thread waits inside one enter_syscall while another only collects  (e11b: script only; e11c: both)
cargo run -- e11a-slices   the same, the wait in slices that each end in enter_syscall  (e11b-slices, e11c-slices)
cargo run -- e11a-parks   the wait: park_for_collection again and again            (e11b-parks, e11c-parks)
cargo run -- e11f-one    a worker with no handshake at all: script then an explicit collection each round
cargo run -- e11g-one    a worker with no handshake at all: script only — the design's own case
                        (…-parks, …-slices: the other ways of waiting)
E11_WATCHDOG_SECS=600 cargo run --features vm/stress-minor-gc -- e11b        the same, collecting on every allocation
cargo test --doc        a Handle cannot be sent to another thread (compile_fail)
cargo run --features vm/stress-minor-gc -- all   the same, collecting on every allocation
```

| experiment | question |
|---|---|
| E1 | two OS threads, one heap |
| E2 | a state held by the host as a handle, across collections forced elsewhere |
| E3 | a child's result reaching the parent by reference |
| E4 | the JSON round trip, and the mismatch report in the design's format |
| E5 | replacing the code while a thread waits at a safepoint |
| E6, E8 | what an attached thread idle outside `enter_syscall` does to others |
| E7 | which JavaScript the front end accepts — one engine per snippet, so that no snippet's top-level `const` or `class` clashes with the next one's |
| E9 | a handle sent to another thread in a `Send` newtype, with the handshake that keeps the sender's scope open |
| E10 | a host function the script calls; its state in a runtime's per-VM state |
| E11 | how a thread waits while another runs; which of those combinations stall when every allocation collects |

In E2, E5 and E9 the host takes an object **by name**: the script leaves
it in a global, and the host reads that global with a property read
(`Object::get_property`) and roots the result at once. The host never
promotes the word `eval` or `execute` returns. The spike's only `unsafe`
is E9's own subject, the lifetime cast behind the `Send` newtype.
