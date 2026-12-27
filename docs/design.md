# Design: script-encoded transitions, script-object states

Status: proposal. Everything here is one of three kinds of statement:

- **Specified** — decided by the maintainers.
- *Assumed* — my reading of a gap; confirm or correct.
- **[Qn]** — open question; see [Open questions](#open-questions).

## 1. Goal

Replace the Rust checkpointing/handle library with a design in which the
*transitions* of a task are script functions and its *state* is a script
object. The script can be replaced while the system runs. This is the
direction agreed by the maintainers; the two-piece Rust design (PRs #21
and #23, issue #19) is dropped.

Non-goal: implementing runtime type checks ourselves. They come from the
embeddable engine.

## 2. Pieces

| Piece | Where | Role |
|---|---|---|
| Engine | embedded (KetteVM) | runs the script; several JS threads over **one shared heap** |
| The code | one shared TypeScript source | declares the `State` types and the `TRANSITIONS` table |
| Rust task threads | host | one per task; each owns one state object and drives it in a loop |
| Context store | host | the messages, and what each thread may see of them |
| Subtasks and results | host | child threads; a child's result goes to the thread that spawned it |
| Persistence | host | `states/<contextid>.json`, guarded by a store/restore check |
| LLM | external | answers transition prompts; repairs states and code |

### 2.1 Engine

**Specified.** The engine is KetteVM
(<https://github.com/TriedAngle/KetteVM>): embeddable, several JS
threads over **one shared heap**. It currently supports only plain JS:
there are no casts, so there is nothing yet for runtime checks to
check.

The runtime checks that make script code sound (at casts and other
places that could introduce unsoundness) are the engine's job, not ours.

**Read from the engine's source**, at commit `c856ff7` (2026-12-03).

| Fact | Where |
|---|---|
| A `VM` is an `Arc<SharedVM>`. `SharedVM` owns one `GlobalHeap` and the registry of live thread states ("id allocation, and the per-OS-thread attach cache"). One heap, a state per thread. | `vm_core/src/lib.rs` (`SharedVM`, `VM`) |
| A Rust thread takes part with `vm.attach()`, which returns a `Thread`. Code runs through `Thread::execute(callable, args, runtime)` or `Thread::eval(source)`. | `vm_core/src/lib.rs` (`attach`, `Thread`) |
| A guest platform thread is a real OS thread running on a clone of the same `VM`. | `vm_core/src/threading.rs` (`thread_start`) |
| The script sees `thread` and `atomic` primitives: platform and virtual threads with start, join, park, unpark, interrupt, sleep and yield; atomic `i64` and reference cells. | `vm_core/src/threading.rs` |
| The GC is a moving GC with safepoints. Its rendezvous knows three kinds of mutator: linked, host-blocked ("it must not touch the heap") and detached. `stop_the_world` runs its work only once all are stopped. | `collectors/heap_utils/src/sync.rs`; the engine's `AGENTS.md` |
| The JS front end parses `SourceType::script()`: plain JavaScript. TypeScript syntax is a syntax error. | `js/js_compiler/src/lib.rs` (`compile_js`) |
| `JSON.parse` and `JSON.stringify` are built in. | `vm_core/src/json/mod.rs` |
| A `Value` — what `Thread::eval` and `Thread::execute` return — is a bare word. Of it the source says: "there is no safe way to promote it back into a `Tagged` — a pointer word is only guaranteed valid directly after a load under a `&Heap` borrow". | `vm_core/src/value.rs` (`Value`) |
| `Object::get_property` is `[[Get]]`. It returns a `Tagged` anchored to the heap borrow it ran under; the engine's own call sites root that value at once with `scope.handle(..)` and then use the heap again. | `vm_core/src/access.rs` (`get_property`); `vm_core/src/errors.rs`, `vm_core/src/objects/descriptor.rs` |
| An `Err` from a VM operation is the marker `Thrown`: "the exception value itself lives in the thread's rooted pending-exception register, not in this marker". `take_pending_exception_tagged(heap)` reads that register, anchored to the borrow. `ScriptError`'s text for a thrown guest exception is `uncaught exception`. | `vm_core/src/lib.rs` (`Thrown`, `take_pending_exception_tagged`, `Display for ScriptError`); `vm_core/src/errors.rs` |
| `register_native` needs the VM to be unshared (`Arc::get_mut`, else it panics with "cannot register natives on a shared VM"), and an attached thread's state holds a clone of the `VM`. | `vm_core/src/lib.rs` (`register_native`, `attach_with_state`) |
| `VM::attach()` looks the calling **OS thread's** cached state up and reuses it; only without one does it make a new `ThreadState`. A state stays in the registry until removed. Engine thread ids come from a counter (`fetch_add(1)`), so they never repeat. | `vm_core/src/lib.rs` (`attach`); `vm_core/src/threading.rs` (`ThreadRegistry`) |
| A dropped `Thread` takes its local heap with it, and a dropped local heap detaches from the safepoint. Only a `Thread` that is still held counts as a mutator. | `collectors/mark_sweep/src/heap.rs` (`Drop for MarkSweepLocal`) |
| The engine has three string representations — dense, UTF-8 and external. `StringRef::try_from` reads any of them. | `vm_core/src/objects/string.rs` (`StringRef`) |
| The global object is not a thread's. It is one of a **realm's** "per-language roots: the global object, object/array prototypes, literal maps, and primitive trait objects"; a `ThreadState` holds handles, a stack, registers and an id — no realm. | `vm_core/src/realm.rs` (`Realm`); `vm_core/src/lib.rs` (`ThreadState`) |
| Code can be compiled without being run: `Compiler::compile(vm, source, mode, source_info)` parses and lowers to a `Program`, or reports a `FrontendError`. `Thread::eval` is that, then `run_program(program, runtime)`; its failures are `ScriptError::{Parse, Compile, Vm}`. | `vm_core/src/lib.rs` (`Compiler`, `Thread::eval`, `run_program`, `ScriptError`) |
| The core runtime (`VmCore`) installs `KetteTools` on the global object, for every script — and an embedder that adds `VmCore`, which the JS front end requires, cannot opt out. Its members are not enumerable, and callable: `forceMinorGC`, `forceMajorGC`, `shutdown`, `eval`, `evalFile`, `bytecode`, `readFeedbackVector`, `evalRepl`, `setSourceInfo`, `sendTarget`, `unitText`, `unitNames`, `unitHash`. `evalFile` takes a path — relative to the working directory of the process, or absolute — and reads the file with `std::fs::read_to_string` **before** it looks at the file's name. A native throws into the script with `Errors::raise_with`, which returns the exception sentinel. | `vm_core/src/tools.rs` (`KetteTools::install`, `evalFile`); `vm_core/src/errors.rs` (`raise_with`) |

**Specified.** "OVM" is the community name for this VM, which supports
two front ends, Kette and JS. That agrees with the source: the `vm`
crate pairs a `JSRuntime` with a `JavascriptCompiler` and a
`KetteRuntime` with a `KetteCompiler` (`vm/src/lib.rs`).

**Measured**, by the spike in `spike/kette-vm/`, against the same commit.
E1–E5, E7, E9 and E10 also pass in a build that collects on every
allocation (`--features vm/stress-minor-gc`). E11 does not pass in every
one of its variants there; see M11.

| # | Measurement | Experiment |
|---|---|---|
| M1 | Two OS threads attach to one VM. An object one thread created is read and changed by the other, and the first thread reads the change back. | E1 |
| M2 | The host holds a state as a handle, taken by reading a global by name (M12). Five full collections, forced by another thread while the owner waited in `enter_syscall`, left the handle valid: the state was stepped from 7 to 12 and read back through the same handle each time. | E2 |
| M3 | A thread that is attached but idle in host code **outside** `enter_syscall` stalls garbage collection for the whole VM. Another thread's explicit collection did not complete within 8 s — and neither did plain allocation, once a collection fell due. | E6, E8 |
| M4 | A child's result reaches its parent as a reference into the shared heap, by the mechanism in 2.4. It survived two full collections after the child's thread had ended, and two names still denote one object. An engine `Handle` itself cannot be put in a channel: the program that would does not compile. | E3; the `compile_fail` doctest |
| M5 | Code was replaced while a thread waited at a safepoint. A function looked up after the swap runs the new code; a function **handle taken before** the swap still runs the old code. Source with a syntax error is reported as an error. | E5 |
| M6 | The round trip and the mismatch report, on an object holding a function, an `undefined` array element and `NaN`:<br>`.f: in original object <function> in restored object <missing>`<br>`.items[1]: in original object undefined in restored object null`<br>`.tmp: in original object NaN in restored object null` | E4 |
| M7 | The JS front end accepts 38 of the 65 constructs probed, each in an engine of its own. **Accepted:** `var` and functions, `let`/`const`, arrow functions, `for..in`, **destructuring**, rest and default parameters, shorthand methods, computed properties, `class`, **`class extends` with `super`**, the JSON round trip, `Array.prototype.map`, `reduce`, `join`, `indexOf`, `push`, `pop` and `sort`, `Array.isArray`, `parseInt`, `Number`, `String(x)`, `isNaN`, `Number.prototype.toFixed`, `Math`, `throw` with `try..catch`, an `Error`'s `message`, `typeof`, `instanceof`, `hasOwnProperty`, `Object.getPrototypeOf`, `Function.prototype.call` and `apply`, a closure, `Date`, `console.log`, `print`; on strings only `+`, `.length` and access by index. **Rejected as syntax:** template literals, `for..of`, spread in array literals, generators, optional chaining, nullish coalescing, regular expression literals. **Failing at run time:** `Map`, `Set`, `Object.keys`, `Object.assign`, `Array.prototype.filter`; **no `String.prototype` method at all** (`indexOf`, `includes`, `startsWith`, `slice`, `substring`, `charAt`, `charCodeAt`, `toUpperCase`, `trim`, `split`, `replace` and `repeat` were probed; filed upstream as
[`TriedAngle/KetteVM#118`](https://github.com/TriedAngle/KetteVM/issues/118)) and no `String.fromCharCode`; `Promise` and `async`/`await` parse but are not provided.<br>*Correction.* An earlier run of E7 listed destructuring and `class extends` as failing. That run put every snippet into one engine, where an earlier snippet's top-level `const` made a later snippet's `var` throw. With one engine per snippet both are accepted. | E7 |
| M8 | The argument window a host hands to `Thread::execute` starts with the receiver; the parameters follow it. | E2–E5; the engine's `interpreter/src/slow.rs` |
| M9 | The review's proposal: a newtype around `Handle`, marked `Send`, carries a handle over a Rust channel. With the handshake that keeps the sender's scope open until the receiver has rooted a copy, the receiver read the slot after a full collection had run in between and stored the reference; the object survived the sender's exit and another collection. | E9 |
| M10 | A host function is a plain function pointer, installed on the global object at setup. Its state lives in a runtime's per-VM state, fetched back through `HostCtx::runtime`. A string went in and a string built by the host came back; the host counted the calls. | E10 |
| M11 | A thread waited, while another ran 30 rounds of allocating script, of explicit collections, or of both. Three ways of waiting — one `enter_syscall` around the wait, `park_for_collection` entered again and again, or plain sleeping between slices of `enter_syscall` — and two kinds of worker: one that enters `enter_syscall` between its rounds, and one that runs back to back. **Default build:** all pass. **Collecting on every allocation:** the worker that enters `enter_syscall` between rounds passes with the first two ways of waiting; every variant with the back-to-back worker stalls, and so does the sliced wait with an allocating worker. | E11a–c, `-slices`, `-parks`, `e11f-*`, `e11g-*` |
| M12 | A value leaves the script **by name**. The host reads a global with `Object::get_property` and roots the result at once. The state of E2, the functions of E5 and the objects of E9 were all taken that way, in the default build and in the build that collects on every allocation. The spike holds no `unsafe` outside E9's `Send` newtype. An earlier version of these experiments promoted the word `eval` returns with `from_value_unchecked`, under a comment calling that "the condition the engine documents"; the engine documents no such condition (2.1). | E2, E5, E9 |
| M13 | `delete(x)` is the unary operator, not a call. With a function installed as `globalThis.delete`, `globalThis.delete()` called it, while `delete('a')` returned a boolean and did not enter it. No host function can be reached under that name by a plain call. | E7 |
| M14 | The host's shim runs on the engine: `try` with `catch`, `Array.isArray`, `Object.getPrototypeOf`, `delete state.f`, and a JSON round trip inside a running loop. | `runtime/tests/loop.rs` — the runtime crate's tests, not the spike |
| M15 | A string literal the host builds for the script — with the escapes `\n`, `\t`, `\\`, `\'`, `\u0001` and `\u2028` — is read back exactly; text outside Latin-1 included. | `runtime/tests/loop.rs`, `context_api.rs` — as M14 |
| M16 | Against the real provider (Z.AI, `glm-5.3-flash`), inside the container and holding no key — through the LLM service on the host (`runtime/live/main.rs`, run by hand): the client got `pong` and two sums; a thread ran the whole loop, the transition's prompt, the reply `[2, 3, 5]` as its first message, the next transition returning it. **A recovery on the real model, twice:** the state named a transition the code did not have; asked to repair, the model both times *defined the missing transition* — `TRANSITIONS.nope = function (s) { return s; }`, after looking for an "equivalent" one to alias among names it guessed — rather than point the state at the one that exists (`use`). The thread then ran `nope`, got its state back, and that was its Result: the fault was gone, the thread finished (I7), its data intact. It took 36 s and 106 s. An earlier reading of this run as unexplained was wrong: the log had not been captured, and a key order that looked new was the test's printer sorting. | `runtime/live/main.rs` |
| M17 | The LLM service, against a scripted provider (`llm-service/tests/service.rs`): a request reaches the provider with the service's key in place of whatever the client sent, path, body and content type as they came; the provider's refusal comes back as it is (`429` with its body); a provider that cannot be reached is `502`; `GET /health` answers without asking. **A reply is passed on as it arrives**: the provider held the second part of a reply back until the test had read the first, and the first arrived on its own. **A provider is chosen by the model**: with two configured, `other/its-own-model` reached the second as `its-own-model`, and a name that is nobody's was refused with a list of the providers. **Random keys**: with one key rate-limited and the other not, whichever was tried first, the client got the reply and never the refusal; with every key refused the refusal came on after each had been tried once; a key just refused for use was not the first one tried again. **The command itself** (`tests/binary.rs`), started with its configuration as text: it came up, answered, and its output held no key. And the runtime's client, with no key, talked through it (`runtime/tests/llm.rs`). *Rejected on the way:* a server library with an output buffer of its own (`tiny_http` 0.12) was measured holding a reply back — headers included — until its whole body was there. | `llm-service/src/http.rs`; the tests named |
| M18 | Through the LLM service on the host, from inside the container and holding no key (run by hand, 2026-12-08): **twelve small requests at once** were answered 8 and 9 times over two bursts, and refused 4 and 3 times — each refusal the provider's `1302`, "rate limit reached for requests", back within 0.3–1.0 s; every answered request was complete within 1.6 s. So `1302` is what the provider says when too much is asked at once, and a thread that meets it gets the refusal at once: it has to ask again later, as the runtime's client does with its backoff. A reply streamed through whole — reasoning deltas, `finish_reason`, usage, the end marker. The provider's refusal of a model it does not have (`1211`) came back as it was. | run by hand against `servyi/servex` |
| M19 | **Every thread of an engine has the same global object.** Two threads attached to one engine of the runtime (engine ids 1 and 2). The first set `globalThis.state` and defined a transition in `TRANSITIONS`; the second read that global and found the transition, `typeof` it `function`. Then the second set `globalThis.state` to its own — and the first read the second's value. So a transition defined in place reaches every thread at once, with no recompile; and what the runtime keeps in a global as one thread's own — its state, the report the host reads, its context id — is in fact every thread's. No test runs two threads at once on one engine, so none has met it. A first probe of this read an object through a reader of strings and was discarded. | run by hand: a throwaway test in the runtime crate, removed after the run |
| M20 | **Two threads adding properties to the shared global object at once race the engine's shape machinery.** The first two-thread test, run before the fix, panicked in the engine — `transition recorded above` — the hidden-class lookup of a property one thread was recording while another recorded its own. The runtime answers on its side: every script evaluation that adds properties to the global object — the code, the shim, a thread's report object, a repair's wrapper and the repair's own code — runs under one lock, waited for inside `enter_syscall` (I8; a thread waiting outside would hold the collection, M3). What the agent's own code adds to the global object while two threads run is the code's to answer; M19's warning stands. | the two-thread test's run before the lock (2026-12-09); the lock is in `runtime/src/task.rs` |
| M21 | **The script reached the engine's tools.** In the runtime's engine, `typeof KetteTools` was `object`. `KetteTools.evalFile('./no-such-file.js')` threw `cannot read /workspace/servyi/runtime/./no-such-file.js: No such file or directory (os error 2)`: the read was attempted, against the working directory of the process. A text file at an absolute path: `evalFile expects a .ktt or .js file: …` — refused, after the read. A `.js` file at an absolute path outside the agent's directory: `unknown eval language 'js'` — read, and not run. So what reached the script was whether a file can be read, for any path the process can reach; the content did not come back, in any of the three runs. **The fix, measured:** after `delete globalThis.KetteTools`, `typeof KetteTools` is `undefined` for that thread and for one attached later; `eval('40 + 2')` is `42`, and `JSON.stringify` still answers. **Also measured there:** the script has `eval`, `Function`, `Proxy`, `Symbol`, `Date`, `console` and `print`; it has no `require`, `process`, `Buffer`, `Uint8Array`, `TextEncoder`, `Promise`, `setTimeout` or `Reflect`. | run by hand: a throwaway test in the runtime crate, removed after the run; since the fix, `runtime/tests/context_api.rs` |
| M22 | **A recompile asked for is a patch, swapped at a boundary, and every drive goes on with the new code.** The script calls `recompile(patch)` with what `git format-patch` makes — a diff carrying its own commit message and author — named under the agent's tree. The patch's application is the version check: at the asking site, `git apply --check` — a patch that fails, because the code moved on from the base it was made against, shares git's message with the asking thread and is rejected, nothing taken. The first ask wins; a second, while one waits for its swap, is refused with the same report. The transition that asked runs to completion; every drive then stands at its boundary, outside the VM, inside `enter_syscall`, and the last to arrive swaps under the setup lock (M20): applies the patch as a commit — its own message, its own author, committed by `servyi-runtime` — compiles the patched code, and undoes the commit when it does not compile (the old code back, nothing committed), then runs the compiled program. Measured with one thread; with two and with three running at once, every Result coming from the new code; with the asking drive finishing its own Result before the swap is served; with a code that does not compile, an unappliable patch, a missing patch, an agent without a repository, and a second ask while one is in progress — each reported to the asking thread, the old code running on; with the commit carrying the patch's own author and subject, committed by `servyi-runtime`. | `runtime/tests/loop.rs` — the nine recompile tests |
| M23 | **Node's `fs` answers what a real Node answers.** Every case of the comparison suite — scripts in the subset both engines share, run verbatim under node and under this engine (node 18.19.1 at first; node 24.22.3, the version CI runs, since 2026-12-15) — prints the same lines on both sides: twenty cases — the encodings over 213 files of bytes (2,343 answers), reads and writes, descriptors, links, directory shapes, the fields of the error objects, and, since 2026-12-15, every argument's check (M27–M29), the encodings by name, and `cpSync`'s options (M31). | `runtime/tests/fs_conformance.rs`, over the cases in `runtime/tests/fs_conformance_cases/` |
| M24 | **A script's `true` is the engine's boolean object, not a small integer.** A host function reads a boolean argument by identity with the engine's known `true`; read as a number it is nothing. Every host function that takes a flag from the script reads it so. | `runtime/src/fs/args.rs` (`truthy`); the options tests of `runtime/tests/fs.rs` |
| M25 | **What Node puts on an error, and what it leaves off.** A type error and a value error — `ERR_INVALID_ARG_TYPE`, `ERR_INVALID_ARG_VALUE`, `ERR_OUT_OF_RANGE` — carry `code` and `message` only: no `errno`, no `syscall`, no path. A bad descriptor's message names the syscall and no number: `EBADF: bad file descriptor, close`. A directory read: `EISDIR`, the syscall `read`, no path. **The empty path differs by version:** node 24.22.3 reports it — for `fs.readFileSync('')`, `ENOENT`, the syscall `open`, `path: ''`, and the message `ENOENT: no such file or directory, open ''` — and node 18.19.1 left it off the object and out of the message. This runtime answers as node 24 does: an empty string is the empty path, not the absence of one. | the comparison suite's `errors_shapes.js` (on CI, node 24; here, node 18); `runtime/tests/fs.rs` for the empty path |
| M26 | **Node's flags, and its decoders on the way in** (node 18.19.1). It takes exactly `r`, `rs`, `sr`, `r+`, `rs+`, `sr+`, `w`, `wx`, `xw`, `w+`, `wx+`, `xw+`, `a`, `ax`, `xa`, `a+`, `ax+`, `xa+`, `as`, `sa`, `as+`, `sa+`, and answers every other string with `ERR_INVALID_ARG_VALUE` — `The argument 'flags' is invalid. Received 'zz'`. A number of bits must fit an int32 (`ERR_OUT_OF_RANGE`); null and undefined are `r`; a boolean or an object is refused. A string written with an encoding is encoded: `latin1`, `binary` and `ascii` keep each character's low byte; hex takes the leading run of digits and drops an odd last one; base64 skips what is not a digit of it, takes either alphabet, and stops at `=`. A string third argument is the encoding, never a flag; an explicitly passed `undefined` is nothing named. | the comparison suite's `flags.js` and `encodings_write.js` |
| M27 | **Every argument is checked as node 24 checks it, and in its order.** Read off node 24.22.3's own `lib/fs.js` and `lib/internal/fs/` (`getOptions`, `parseFileMode`, `stringToFlags`, `toUnixTimestamp`, `validateRmOptionsSync`, `cp-sync.js`) and compared line for line: the options before the path for a read (`readFileSync({}, 42)` is the options' error), the path before the flag and the mode for an open, `truncateSync` opening the file before it looks at the length, `symlinkSync` checking its `type` before either path, `fchmodSync`/`fchownSync`/`futimesSync` their other arguments before the descriptor, `rmSync` its options before the path and `rmdirSync` the other way round. A mode is a number or a string of octal digits — `644`, never `0o644` — and nothing named is not a number where no default stands. A time is seconds, a `Date` or a numeric text; a negative number is now, a negative text the time it spells. A length is a safe integer. `realpathSync` reads whatever it is given as text. `rmSync`'s refusal of a directory carries `errno: 21`, un-negated. | the comparison suite's `arguments.js`, `arguments_order.js` |
| M28 | **A number in a range message is separated only past an unsigned int's width.** The range errors node makes in its JavaScript put `_` between every third *character* of a number beyond 2^32 — `68_719_476_735`, `4_294_967_400`, `1e_+21`, `1_.5e_+21` — and never within one (`4294967296`); its type and value errors never do, and neither do the messages it builds in C++ — a descriptor's range (`closeSync(1e21)` → `Received 1e+21`), against a `uid`'s (`chownSync(f, 68719476735, 0)` → `Received 68_719_476_735`). An earlier rule of this runtime, "round multiples of 1000", was wrong; so was checking a range after narrowing the number to an integer, which showed the clamped value. | `arguments_order.js`; `runtime/tests/fs.rs` |
| M29 | **A descriptor stands in a path's place** for `readFileSync`, `writeFileSync` and `appendFileSync`: an int32's integer names an open file, read or written where it sits and left after. A read names `fstat` for a number that is no file's and `read` with `utf8`; a negative one is out of range off that path and reaches the kernel on it. The flag and the mode are not looked at through a descriptor — save on Node's `utf8` path, which checks them and uses neither; a write with no encoding named is on it, for `utf8` is its default. **Two behaviours of node are not carried:** on a closed descriptor its `utf8` path answers `''` and leaves the number open again — and under some earlier state aborts the process on an assertion in `ReadFileUtf8` (seen twice, 2026-12-15) — and `openSync` aborts on a mode at or past 2^31. This runtime answers `EBADF` and takes the mode. | `descriptor_path.js`; `runtime/tests/fs.rs` |
| M30 | **A `Stats` number is a double, made by the engine.** A small integer in the engine is 63 bits wide (`Smi::MAX`, `vm_core/src/value.rs`), and a time far in the future is more milliseconds than that: on the filesystem of the machine this was found on, `utimesSync(f, 1e17, 1e17)` then `statSync(f)` asserted in the engine — the field was a `Smi::new` of a cast that saturates. (What a filesystem keeps of so far a time is the filesystem's: another clamps it, and the suite compares that answer rather than expecting one.) Every number field of a `Stats`, a `StatFs` and an error now goes through `Heap::new_number`, a small integer where it is one and a boxed float otherwise; the milliseconds keep the fraction node keeps, `sec * 1000 + nsec / 1e6`. | the unit test of `runtime/src/fs/objects.rs`, at the number itself; `runtime/tests/fs.rs` for the fraction; the engine's `vm_core/src/value.rs`, `heap.rs` |
| M31 | **`cpSync` takes all of node's options, as its `cp-sync.js` has them.** `force` is on unless turned off, so a destination that is there is overwritten; a directory by a file, or a file by a directory, is refused in node's own codes (`ERR_FS_CP_NON_DIR_TO_DIR`, `ERR_FS_CP_DIR_TO_NON_DIR`); `errorOnExist` with `force` off is `ERR_FS_CP_EEXIST`, whose errno is 17, un-negated; a path onto itself or into its own subtree is `ERR_FS_CP_EINVAL`. The destination's missing parents are made. A link's target is made absolute unless `verbatimSymlinks`; a link is never overwritten by another link's copy where the destination is no link (the kernel's `EEXIST`) and is replaced where it is. `dereference` follows at the top of the copy and, with a `filter`, below it — without one, the links below a directory stay links. `preserveTimestamps` keeps the files' times and, with a filter, the directories' own. A `filter` is asked for the source and for everything below a directory, before anything is read; what it throws is what the script catches. | `copy_options.js`; `runtime/src/fs/copy.rs`; `runtime/tests/fs.rs` |
| M32 | **A copy's mode is honoured: the clone bits.** `copyFileSync`'s mode is `COPYFILE_EXCL` (1), `COPYFILE_FICLONE` (2), `COPYFILE_FICLONE_FORCE` (4), and the three constants are installed. With a clone bit the copy is Linux's `FICLONE` (`runtime/src/fs/clone.rs`); where the filesystem cannot clone — tmpfs, and the runner CI uses — the forced one fails `ENOTSUP` (`syscall: 'copyfile'`, both paths on the error) and the other is made as a copy of the bytes; across filesystems both fail `EXDEV`. An existing destination is refused first where the mode is exclusive and removed first where it is not, so a forced clone that fails leaves nothing there. `cpSync` carries the mode to one file's copy, naming `cp` where the destination was there and `copyfile` where it was not, makes nothing of the exclusive bit, and nothing of the mode below a directory unless a filter is given — node's own two paths. Found by CI: the case said `ok` where CI's filesystem had answered node `ENOTSUP`. | `copy_options.js`, compared on tmpfs and on a filesystem that clones, 186 lines each; `runtime/tests/fs.rs` |
| M33 | **A failed forced clone leaves a link and its target as they stood.** Node, failing a `COPYFILE_FICLONE_FORCE` copy onto a destination that is a link, removes the link and empties the file it pointed at (measured on node 24.22.3, on a filesystem that cannot clone). The runtime had copied node's doing. Now the destination is opened without truncating — a clone replaces the whole of it, a failed one writes nothing — and on failure only what the copy itself made is removed: a link that was there already is left as it stood, its target never emptied. A plain copy still goes through a link, as it always did. Measured with a unit test on tmpfs (a forced clone fails `ENOTSUP` there wherever the sources sit) and a second that the plain copy still writes through; the comparison suite prints around the after-state, which is the deliberate divergence. | `runtime/tests/fs.rs` — the clone tests; `runtime/tests/fs_conformance_cases/copy_options.js` |
| M34 | **A review of the whole surface found one defect and two dead things.** The defect: the descriptor table's slot arithmetic took a `saturating_sub`, so the numbers 0, 1 and 2 — the standard streams, which the table never lends — aliased its first slot once any file was open: `fstatSync(0)` answered the first open file's stats, `closeSync(0)` closed it (measured; Node answers its own streams there, which this runtime does not hold — they are refused `EBADF` now, the table's own numbering saying so). The dead: `bits_flags` carried its own range check, unreachable behind `open_flags`' — and the fault branch that removed it proved nothing, for the check it removed could never run; the fault now removes the live check, and a unit test pins the refusal (with Node's own unseparated wording of the number — measured: node separates only past an unsigned int's width). And the `Shared` enum of a clone-mode copy — `Cloned` or `Copied` — was answered to two callers that both threw it away. | `runtime/tests/fs.rs` — the stream-number and flag-range tests |
| M35 | **The mirroring law, ruled: Node is the spec, one to one; an abort is the only divergence.** Every behavior is mirrored exactly, the inconsistent ones included — `statSync(path, null)` throws Node's own uncoded `TypeError` (reading `bigint` off null) rather than taking null for no options; the synthetic errors carry Node's own un-negated errnos (`ERR_FS_EISDIR` 21, `ERR_FS_CP_EEXIST` 17, `ERR_FS_CP_NON_DIR_TO_DIR` 20, `ERR_FS_CP_EINVAL` 22, `ERR_FS_CP_DIR_TO_NON_DIR` 21) where they carried none; and M33's kindness is **reverted** — a failed `COPYFILE_FICLONE_FORCE` onto a link destination removes the link and empties the file it pointed at, exactly as Node does (measured on node 18: `ENOTSUP`, the link gone, the target `""`; on node 24.22.3 the same, recorded at M32) — for it destroys data without aborting, and data destruction that does not abort is the spec. The abort class is kept, not reproduced: `openSync` with a mode at or past 2^31 (Node asserts `IsInt32` and dies — measured on node 18 and 24.22.3), and the `utf8` read of a closed descriptor (node 24.22.3 aborted on its own assertion there, twice); each answers in a defined, reasonable way — the mode is taken for the whole `u32` it names, the read refuses `EBADF`. Every divergence, kept or fixed, is pinned: the comparison suite for the paths Node runs, the divergence pins for the paths Node can die on — Node runs first, crashes and no comparison (this runtime must not), answers and the answer must be the same. | `runtime/tests/fs_conformance.rs`, `runtime/tests/fs_divergence_pins.rs` — the pins |
| M36 | **The mirroring law read off Node's own source, and the copy surface fixed to match it.** Node 18.19.1's `internal/fs/cp/cp-sync.js` and node 24.22.3's C++ `CpSyncCheckPaths` (fetched and read, not guessed) plus measurements settled seven defects: the two link refusals had their codes **crossed** — a copied link whose target sits inside the destination link's target answered `ERR_FS_CP_EINVAL` where Node answers `ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY`, and a directory's target onto a link into that directory the reverse (both errno 22, syscall `cp`, the destination as the path; Node's conditions are pure path containment, equal counting as contained — no directory-ness to them); the same-path refusal was a lexical path comparison where Node's is **inode identity** (`areIdentical`: device and inode of the options-counted stats — a hardlink of the source refuses, a link does not); a forced file copy wrote through what was there where Node **removes it first** (both generations: v18's `unlinkSync` then copy, v24's `CpSyncOverrideFile`) — a link destination is replaced by the file, a dangling one too; every refusal's message now carries Node's exact final wording (the class prefix, `cp returned ERRNO`, Node's own inner message, the path); a device was refused as a pipe where Node **copies it** (its bytes with its own mode — `/dev/null` becomes an empty `0666` file, measured on both), and a socket now refuses as its own `ERR_FS_CP_SOCKET`; and Node's walk of the destination's **ancestors** (followed, against the source's inode) is carried — a destination spelled through a symlink into the source's own subtree refuses as a copy into itself. Where the generations disagree — the same-target file links (18 refuses, 24 replaces), the directory-level `errorOnExist` (18 throws from the child file copy naming the child, 24 at the directory naming it), the `dereference` link's `EISDIR` (24's C++ only) — the comparison case's version gate carries the stable part and the runtime mirrors the generation the case pins; that gate is load-bearing, not leniency — and the divergence pins themselves carry only what the generations agree on (a link onto a link into its own subtree: 18 answers `ERR_FS_CP_EINVAL`, 24's C++ checks answer `ERR_FS_CP_DIR_TO_NON_DIR` — mirrored as 18's, the locally measurable one, and pinned by the unit test alone). | `runtime/tests/fs.rs` — the link-refusal, inode-identity, device/socket and message tests; `runtime/tests/fs_divergence_pins.rs` — the extended pins; `runtime/tests/fs_conformance_cases/copy_options.js` |
| M37 | **The most up-to-date node is the spec where the generations disagree (ruled 2026-12-18).** The pin framework grew spec floors — `requires-node-24+` in a pin's source: below the floor the node at hand is older than the spec and is not compared with (the pin still runs this runtime, for surviving the abort class must hold everywhere); at or above it the pin compares as always. Two behaviors flipped to the newest node's answers: the same-file refusal counts both paths **followed** — the newest's `equivalent` — so a link to the file refuses where node 18 went on and replaced it (a hardlink of the source refuses on both, and node 24's own route through `equivalent` refuses the same target too), and a link whose followed target is a directory, onto a link into that directory, answers the newest's `ERR_FS_CP_DIR_TO_NON_DIR` (measured on CI: its checks stat the source followed, the destination as lstat sees it) where node 18 answered `ERR_FS_CP_EINVAL` from its JavaScript link checks. The closed-descriptor read is **pinned as the newest node's behavior — the abort**: node 24.22.3 dies on its own assertion there (measured twice on CI); node 18 answered instead with an internal corruption — the closed number then aliased the process's stdin at the kernel level (fstat of it answered the tty's own stat, and the `''` it answered was stdin at EOF). The spec is the abort, and the pin asserts the one thing that must hold everywhere: this runtime does not crash on the path — it answers `EBADF`, its defined way. | `runtime/tests/fs_divergence_pins.rs` — the floor mechanism, `closed_descriptor_read.js`, `dir_link_onto_inner_link.js`; `runtime/tests/fs.rs` — the flipped refusals |
| M38 | **The plain reload: built, then deleted on the maintainer's ruling.** `recompile()` with no patch — the file as it stands, the script able to write its own next code (the file API, #24) and ask to have it loaded — was built with the full machinery (the file's change committed as `servyi-runtime`, an unchanged file re-run with no commit and nothing to undo, a compile failure the patch form's escape, the undo rewinding only what the reload itself committed) and five pinned tests, then **ruled out (2026-12-19): the call always takes a patch** — the file as it stands has no version to check against and no author of its own, and the provenance the patch carries is the point. The API is deleted; the branch carries the record. The measurement stands: a file evaluated a second time in one engine needs the re-runnable form — top-level `var`, not `const` — for a `const` collides with its own earlier declaration, the re-run throws, the failure is reported and the code that stands runs on; a lesson the patch path shares, for it evaluates the new code in the same engine. | `runtime/tests/loop.rs` (the five reload tests, built and deleted with the API) |
| M39 | **The agent's script is updated only when the new code is successful.** A patch whose code compiles but throws when it runs — the M38 measurement's shape: the new code keeps a top-level `const`, and the second evaluation collides with its own earlier declaration — used to keep its commit: `agent/code.ts` held code that does not run, and a fresh drive would meet the same collision at its own first evaluation. The swap's escape now covers the run as well as the compile: a throw rewinds the commit exactly as a compile failure does — the old script back, nothing kept, the failure the asking thread's to read. Pinned with the const-carrying patch: the asking drive's Result stands, the file is the old script, one commit, the failure in the context. A throw **mid-evaluation** — after the new code's own declarations took effect in the globals — used to leave the running code the new one while the file held the old (measured live); the old code is now **evaluated again** at the boundary, so the running code and the script of the agent do not diverge — the code being the re-runnable form, top-level `var`, that a second evaluation in the one engine takes (M38). An old code carrying a top-level `const` cannot be re-evaluated (M7, one evaluation per engine): the divergence then stands, and the failure reports it — `the new code does not run: …; and the old code cannot be re-run: …` — measured live on both. | `runtime/tests/loop.rs` — `the_agents_script_is_updated_only_when_the_new_code_runs` |
| M40 | **The maintainer's loop, ruled in review (2026-12-20): apply, compile, commit — and done.** Nothing is committed that does not compile: the patch is applied to a **copy of the tree** (one scratch per swap — the engines' locks serialize each engine's swaps, but several agents can swap at once), the compile runs against the copy, and the commit — `git am`, the patch's own author and message, committed by `servyi-runtime` — is the first and only change to the agent's tree; the tree is never left holding an uncommitted change. After the commit there is **no automated rollback**: a throw at run is a fault for the normal fixing loop (2.9), reported to the asking thread — M39's rollback and re-evaluation were built and taken out by this ruling, and the two tests that pinned them are inverted to pin the new truth: the const-carrying patch (compiles, throws at run) **keeps its commit** — the file the new code, the patch's author and subject on it — and the mid-evaluation throw leaves the running code and the script **agreeing on the new one**. `recompile()` is ruled the ONLY sanctioned way to change the agent's code, and the startup is to stash any change to `agent/code.ts` and reset to the last committed version (#35). The gate itself rejected the fault cut for the compile gate — the old M22 test already catches a commit that lands despite a compile failure — for the restructure keeps M22's observable (nothing committed that does not compile) and only changes how it is reached; the round's one negative control is the run failure's silence. | `runtime/tests/loop.rs` — `a_patch_whose_code_throws_when_run_keeps_its_commit_and_reports`, `a_throw_mid_evaluation_leaves_the_running_code_the_committed_new_one` |
| M41 | **The fixing is the faulting thread's, not the asker's (ruled 2026-12-20).** The M40 wording said "a fault for the normal fixing loop, reported to the asking thread" — and the two were conflated. Pinned: the asker asks for the recompile and finishes its run with its own Result; the new code's `wait` throws when the *other* thread calls it, and that thread's own recovery is asked with the fault, its context carries it, its loop either fixes it or stops after every recovery — the asker's context stays clean of the fault entirely. The fault `/fault/the-fault-fans-out-to-every-thread` (the fault record in recovery fanned out to every thread's context, every other thread unaffected for the old tests are single-threaded) fails exactly this test. | `runtime/tests/loop.rs` — `the_thread_that_faults_in_the_new_code_fixes_it_not_the_asker` |
| M42 | **The copy is gone, and the boundary's pointless re-run with it (ruled 2026-12-20: "just use git apply"; "why recompile if no swap is pending — totally pointless").** The try is `git apply` on the agent's tree itself — any uncommitted change to the code wiped first by a reset, so a bare write is never loaded and never trusted (pinned: the script appends `var STRAY = 1;` to its own code mid-run and asks for the recompile; the new code's `wait` says whether the stray's variable ever ran, and it says clean, the file the patched code with no stray in it) — and the commit is `git am`, the try undone first and the patch applied again as the commit: what was compiled is exactly what is committed, for the try was on the committed truth. The compile failure's escape is a reset, nothing committed. The `else` arm of the boundary — "no recompile to swap: the code as it is, re-run" — is deleted, and with it the race that reached it: `stand()` could hand the swap to two drives (a drive ending underfoot decrements the count and wakes the waiters — two can pass the last count), so the ask is now read and `done()` called **inside the setup lock**: the first drive to take the lock serves the swap, any other the barrier also woke finds it served and stands down — exactly one swap per ask, no second drive re-applying a patch already in (the race is a window measurement, not constructed deterministically; the fix is panic-safe — a panic leaves the ask pending for the next boundary, the existing semantics). | `runtime/tests/loop.rs` — `a_stray_write_to_the_code_is_wiped_by_the_swap` |
| M43 | **The swap resets the code alone, never the tree (ruled 2026-12-20).** The M42 resets were `git reset --hard HEAD` — the whole tree — equivalent in effect while `code.ts` is the only tracked file, but wrong in shape: once the memory is committed per the design (2.10, #17), a full-tree reset would destroy the threads' uncommitted state writes at every swap. The wipe, the undo of the try, and the undo before the commit are all `git checkout HEAD -- code.ts` — the one file. Pinned: a second tracked file beside the code, with an uncommitted change of its own, keeps it through the swap while the code is replaced — the states' writes are not the swap's to touch. | `runtime/tests/loop.rs` — `the_swap_resets_only_the_code_not_the_rest_of_the_tree` |
| M44 | **Every fail path of the ask and the swap, enumerated; the reachable ones pinned.** The asks' validation arms — a patch named as an absolute path, one named outside the agent's tree, and the call with no patch at all — were reachable and untested: each is now pinned, refused in its own words with the run going on. The swap-time application failure — the patch corrupted after the ask's own check passed (the script's own hand is what can do it: the transition writes the patch file between the ask and the boundary) — is pinned too: git's own message for the corruption is the asking thread's to read, the old code running on, nothing applied, one commit. The defensive paths — the patched-code read failure, `git am` failing at the commit, the swallowed restore failures (which degrade to an application failure at worst), the caller-not-joined and the boundary's no-code — are `?`-propagated or unreachable from the script and stay unpinned, named here as the honest remainder. | `runtime/tests/loop.rs` — `the_bad_asks_are_refused_with_their_own_words`, `a_patch_corrupted_after_the_ask_is_reported_and_the_old_one_runs` |
| M45 | **No failure of the ask or the swap is silent — and M44's remainder was wrong in one part.** The `git am` failure at the commit was mis-classified as defensive: a **bare diff** with no mail headers passes the ask's own `git apply --check` and is taken, and `am` is what meets the shape at the commit — reachable and now pinned (git's own message `Patch format detection failed` the asking thread's to read, the old code standing, nothing committed, the try undone before the commit that failed). The swallowed restores report: the wipe's failure rejects the application, the revert's failure joins the compile report, the restore-before-commit's failure fails the commit — never `let _`. And no ask is made silently: a caller that has not joined, and a missing agent directory, are failures the asking thread reads, not silent no-ops. What remains of the remainder: the patched-code read failure — already reported, and unable to fire while the apply that just wrote the file succeeds. | `runtime/tests/loop.rs` — `a_bare_diff_is_taken_by_the_ask_and_refused_by_the_commit` |
| M46 | **The refactoring review — a real bug found, and the boundary simplified.** The bug: the boundary derived the agent directory from the patch's location (`patch_file.parent()`), correct only for a patch at the tree's root — every test used one. A patch named in a **subdirectory** (where it is stored is not where it applies) passed the ask's own checks and then broke the swap: the restore checked out `code.ts` in the patch's directory, and the swap failed on a file that was never there. Pinned and fixed — the agent directory is the store's, never derived. The simplification: the boundary's M22-era accumulation of `agent`/`patch_file` Options is one helper now — `patched_code`, an agent-to-try `?` chain carrying the fix — and the redundant `drop` of the setup lock's guard (the scope ended one line later) is gone. | `runtime/tests/loop.rs` — `a_patch_in_a_subdirectory_is_swapped_like_one_at_the_root` |
| M47 | **The binaries, ruled and built: servyi and servyi-chat, servatui over TCP (2.11).** The server takes no argument — its agent folder made in the cwd, `--agent` moving it, `--ip` binding (else the loopback) — and serves the root subagent's two protocols over a TCP `RawConnection` with the framework's own framing: `send` records into the root's context, `poll` answers its visible messages structured (`ContextStore::messages_of`, the context's order, the summary where the thread sees one). The startup the binary owns (#27, #35): the folder made, git ensured, the code committed where it is new — the commit gated on `git diff --cached --quiet`, for git writes `nothing to commit` to stdout with an empty stderr — and a stray change to `code.ts` stashed and reset **before** anything could commit it, so the startup itself can never make a stray permanent. The chat's `send`: the message to the root, then the tail — one command per connection (the framework serves one per connection, a closed connection taught the tail to reconnect each poll), the printed ids tracked in a set, one poll per second, each message printed once as it appears. | `crates/servyi/tests/server.rs`, `crates/servyi-chat/tests/tail.rs`, `runtime/tests/loop.rs` — the messages_of pin |
| M48 | **The container shape and the LLM the server will ask (ruled by the question 2026-12-22).** The protocol is plain TCP with the framework's framing — address-agnostic — but the loopback default serves the chat that runs *beside* the server: inside a container, `--ip 0.0.0.0` binds the address the chat reaches from outside. Pinned: the server bound to the unspecified address serves the chat that connects at the host's own address. And `--llm`/`--model` (the `SERVYI_LLM_BASE`/`SERVYI_LLM_MODEL` convention the fallback, `host.docker.internal:8787` the in-container base) hold servex's client from the start, whole-or-neither (a model without the address names nothing), built and validated at bind — a malformed address is a failed start. No key, ever: the client takes an address and nothing else. | `crates/servyi/tests/server.rs` — `the_server_serves_off_the_loopback`, `the_llm_is_held_whole_and_validated_at_the_start` |
| M49 | **The default bind is every interface (ruled 2026-12-22), and the end-to-end runs inside a real container.** The server's `--ip` default is `0.0.0.0` — a chat beside it and a chat through a container boundary both reach it — while the **chat** connects to the loopback by default (`CHAT_IP`, the address of the server that runs beside it). The E2E (`the_server_serves_inside_a_real_container`): the server's binary in a real docker container — debian with git installed, the working directory mounted, the port published — the client outside; the send and the poll round-trip through the boundary, and the agent folder the startup made *inside* (the repository, the committed code, #27) is read from the mount outside. Runs where a runtime exists — CI's runner has docker; the sandbox here has none, and the test says so and stands down rather than pass vacuously (the availability-gated tier). The wait is bounded (240s), the port a free one on the host, the container cleaned up. | `crates/servyi/tests/container.rs` — the round-trip and the mount's repository |
| M50 | **The whole stack runs inside one container (ruled 2026-12-22: "you should be able to run a real end-to-end test fully inside the container, no?").** `the_whole_stack_runs_inside_one_container`: both binaries in one container — the chat started with `docker exec` in the same container (its namespaces: the loopback it connects at is the container's own — the defaults pairing carried: the server bound every interface, the chat connected at the loopback), bounded by a `timeout` (its tail runs forever by design; the timeout's kill is the expected exit, the output is what is asserted). The message's id is pinned from the server's own poll answer — the context's own numbering, `1` for the first message, not the dotted form (the round's first finding, caught by CI on the guessed `0.1`) — and the chat's stdout must agree: `sent as <id>`, the tail's `--- <id> ---` with the message. Two clients, one answer; no output parsing anywhere (the custom-parser lint's honest answer: there is nothing to parse). The chat binary's path is found through `CARGO_TARGET_DIR` (or the workspace's `target/`), `debug` profile — a cross-crate binary has no `CARGO_BIN_EXE_`. Same availability gate: runs where a runtime exists, says so and stands down elsewhere. | `crates/servyi/tests/container.rs` — the in-container stack test |
| M51 | **The loop behind the server (ruled 2026-12-23: "just the whole context, no system message").** Where an LLM is held, a message landing in the root's context triggers the ask: the server asks with the whole context — every message's text, in order, newline-joined, as the ONE user message the client's wire already carries (a system message never enters it; over rounds the LLM sees its own earlier replies) — and records the reply into the same context, in the send's own handler, before the send answers (synchronous for now: the send waits for the loop; a mock answers in milliseconds). **`servyi-chat` gains `get_context`**: the root's whole context printed once and exit (the record of what the chat received). **The test double**: `crates/mock-llm`, a scripted recording OpenAI-compatible endpoint as a workspace binary — every request's JSON body appended to a record file, the SSE frames built as serde structs, never hand-written JSON strings. **The tests**: the unit tier (`the_llm_loop_answers_the_whole_context_over_rounds`) runs the real `Chat` client against an in-test mock endpoint over a real socket — the ruling pinned at the wire: two asks, each one user message, the second's content `"round one\nthe reply one\nround two"`; the container tier (`the_llm_loop_runs_inside_one_container`) runs ALL THREE binaries in one container — mock-llm, servyi (`--llm http://127.0.0.1:8787/v1`), servyi-chat — talking to each other at the container's own loopback, with what the LLM received (the record file, read from the mount) and what the chat received (the `get_context` output, exact) asserted from outside. A finding of the round: the message ids come from the ROOT's child counter, which lives on a process-wide singleton — in-process tests see them shifted by other tests' messages (unit tests take ids dynamically; only a fresh server process, as in a container, has deterministic ids). | `crates/servyi/src/lib.rs` — the loop in the send's handler; `crates/mock-llm` — the double; `crates/servyi/tests/server.rs`, `crates/servyi/tests/container.rs` — the two tiers |
| M52 | **The chat's commands take clap's default spelling (ruled 2026-12-23: "You should use clap's default, so get-context is fine").** The M51 round had forced the subcommand's name to the underscored `get_context` — the ruling's own words, taken as a wire contract; the maintainer's word is that the tool's own spelling wins: the variant carries no name override, the command is `get-context`, the container test asks for it that way. | `crates/servyi-chat/src/main.rs` — the variant, nameless as derived |
| M53 | **The chat has no "tail" of its own (ruled 2026-12-23: "Why do you have `send_then_tail`? … the chat should in the background periodically get_context, enumerate over all received messages, and print the unseen ones").** The M47 round had shaped the send as *send then tail* — a concept of its own beside `poll`. The ruling unifies: `send` sends; the background is `get_context` periodically — all received messages enumerated, the unseen printed — and the `get-context` command is the same `get_context`, once, printed whole. `send_then_tail` is dissolved into `send_and_watch` (the send, then `watch`) and `get_context` (one connection, one poll, the messages) shared by the command and the background. | `crates/servyi-chat/src/main.rs` — the restructure |
| M54 | **No compound where none is needed (ruled 2026-12-23: "What is send_and_watch?").** The M53 restructure had replaced one invented compound (`send_then_tail`) with another (`send_and_watch`) — the send command's run, named as if a concept. Flattened: the `send` arm states its two steps itself — one connection, the send, then `watch` (the background) — and the concepts left are the ones the ruling names: `send`, `get_context`, and the background. | `crates/servyi-chat/src/main.rs` — the flattened arm |
| M55 | **No command is the TUI (ruled 2026-12-24: "why does servyi-chat not go into TUI mode if I pass no command?" — a missing servatui feature, ruled upstream).** Three gaps, all real: the chat's crate built servatui with the `tui` feature off; the framework's TUI was a socket path's (`BuiltinTui` held `&Path`, one Unix connection per command) so an embedder speaking TCP could not use it at all; clap required the subcommand. The feature landed **upstream first** (servatui #11, `582321f2`): the TUI holds a **connector** — a closure opening one connection per command on whatever transport the embedder speaks — the path is sugar, `run_tui_with_connector` the public entry, pinned by the framework's own test (a command through a TCP connector against a real served protocol). The chat then consumes it: the rev bumped, the `tui` feature on, `command: Option<Command>` — no command enters `run_tui_with_connector` with the chat's TCP `connect_to`, the log/input/scrollbar carrying every protocol command at the prompt, Ctrl+D to leave. The e2e (`the_tui_drives_the_loop_inside_one_container`): the TUI drives the WHOLE loop in the container — keystrokes piped through a pty (`send round one`, `poll`, Ctrl+D), the log it drew asserted to carry the send's line and the reply, and the LLM's record read from the mount. The round's container findings, each caught by CI: docker refuses a piped stdin on a TTY-enabled exec, so the pty is made inside (`script` allocates it, `stty` sizes it — a sizeless terminal draws nothing); the TUI's init flushes the input queue, so the keystrokes wait for it (4s); the TUI's commands are the protocol names, so the `poll` protocol now renders its blocks in its client step — both surfaces, the TUI's log and the one-shot's console, print the same lines; and the chat binary built on the runner's glibc 2.39 runs on bookworm's 2.36 only because the missing symbol is weak — noted, a hard reference someday will break the container tier. | `crates/servyi-chat/src/main.rs` — the TUI entry; `crates/servyi/src/lib.rs` — the poll protocol's rendering; `crates/servyi/tests/container.rs` — the pty-driven e2e |
| M57 | **A scheme-less base names http (ruled 2026-12-24, #41: "Could we use the url crate differently to figure it out, and/or provide http as a default?").** `--llm 0.0.0.0:8787` was refused as "a relative URL without a base" — right to refuse, wrong to leave the user guessing. Measured before choosing: the url crate's `join` turns `0.0.0.0:8787` into a *path*, and plain `parse` takes `localhost:8787` for a URL of the *scheme* `localhost` (no host at all — construction passes, the request fails five retries later). So the `://` separator is the mark of a scheme the user wrote: a base without one gets `http://` in front (`0.0.0.0:8787`, `localhost:8787`, `host.docker.internal:8787/v1` all work), and a scheme the client does not speak (`ftp://…`) is a failed start. Pinned at the wire: the ask runs against a scheme-less base and the reply is read; the localhost trap renders as the host it means; the other-scheme and garbage refusals say their reasons. | `runtime/src/llm.rs` — the base's construction; `runtime/tests/llm.rs` — the pins |
| M58 | **The send never waits for the loop (ruled 2026-12-24, #43: "Send blocks the chat" — "it should immediately release the TUI command line — at the latest, after the message was sent to the server").** The M51 round had put the ask in the send's own handler — its answer carried the loop's completion, so a real LLM held the TUI's command line for the whole round-trip. The loop is a **worker** now: one thread for the server's whole life, signalled by every message that lands (`Ask::arrive`), asking the whole context and recording the reply into the same context; the send records the message, signals, and answers with the id at once. A message arriving mid-ask signals again — the next ask carries it. The tests follow the asynchrony honestly: the unit tier measures the send's answer against the mock's round-trip (the answer carries none of it) and *waits* for the reply, bounded; the container tier retries the `poll` until the exchange is whole, bounded; the worker's `wait` is a condvar, so an LLM never held leaves it sleeping. | `crates/servyi/src/lib.rs` — the `Ask` worker and the send's handler; `crates/servyi/tests/server.rs`, `crates/servyi/tests/container.rs` — the waits |
| M56 | **The command surface is one surface — the protocols' (ruled 2026-12-24: "Are you still using clap subcommand? Or it is not possible" — after the negative-control gate rejected the split twice).** The M51–M54 rounds had hand-rolled the chat's clap enum (`send`, `get-context`) beside the protocols (`send`, `poll`) — two names for one command, and the split showed: the gate's self-control check refused a PR whose production changes sat under existing tests' spans. The unification servatui already carried: the framework's `clap_tree` builds the CLI from the protocols' own clap patterns (`send <message>`, `poll` — the same names the TUI's prompt takes), `args_string` serializes the match to the wire, and the chat's own options (`--ip`, `--port`) ride the top. The hand-rolled enum, `run_send`, `print_context`, and the `get-context` name are gone; `run_once` runs any protocol command once with the protocol's own rendering, the `send` keeps its background (`watch`), and no command is the TUI. | `crates/servyi-chat/src/main.rs` — the tree; `crates/servyi/src/lib.rs` — the patterns and the exported wire names |

**What this means for the design.**

- The TypeScript source cannot be handed to the engine as it is. It is
  compiled in two steps: type-erased to JavaScript for the engine, and
  checked against its own declarations, which are the specification.
  *Assumed:* the second step is a TypeScript checker outside the
  engine, and it is what "compiles" means in 2.7.
- The JavaScript has to stay inside what the front end accepts (M7).
  Type-erasure alone leaves template literals, `for..of`, optional
  chaining and the rest in place; the engine provides no `Map`, `Set` or
  `Promise`; and a script has no method on a piece of text — it can
  join strings with `+`, read `.length` and index by position. So either
  the first step also lowers the
  code to that subset, or the engine grows.
  **Specified.** The subset is known and will be extended later; until
  then the type-erased code stays within it.
- A value crosses from the script to the host **by name** (M12). The
  script leaves it in a global — the outcome of a transition (2.2), the
  state — and the host reads that global with a property read under a
  scope. What `eval` and `execute` return is read only as a small
  integer. *Assumed* at first: one such global per thread. **Refuted**
  (M19): every thread of an engine has the same global object. What is one
  thread's is held by its Rust thread as a handle and passed to the script
  as an argument; a report leaves the script by name on an object of that
  thread's, not on the global.
- Every host function is registered before the first thread attaches;
  none can be added afterwards. So `recompile()` (2.7) changes code,
  never the set of host functions.
- A host function cannot be called as `delete(..)` (M13). **Specified.**
  The function is called `forget` in script.
- **The engine's tools are not the script's.** The runtime takes
  `KetteTools` off the global object at its setup, before any script runs
  (M21). Nothing else of the engine's reaches the file system; what the
  script may do to files the host gives outright (2.6): Node's `fs`, on
  the container's `/` (issue #24, decided 2026-12-11).
- A state is a rooted handle, and a handle belongs to one thread: it
  is rooted only through that thread's handle scope, and a bare one is
  not `Send` (M4). Each thread keeps its own state as a handle (2.3). A
  handle can still travel — wrapped in a newtype that is `Send`, with
  the sender keeping its scope open until the receiver has rooted a copy
  (M9); that is how a result reaches its parent (2.4).
- **A thread that holds a `Thread` and is not running script must be
  inside `enter_syscall`** (M3). Any other wait in host code — an LLM
  call, a channel, a sleep — stalls every collection and then every
  allocation in the VM. So a waiting thread keeps entering GC safepoints:
  here the wait itself is one, in a single `enter_syscall` or in slices
  that each end in one (M11).
- The LLM is asked through the client refactor-check uses — an
  OpenAI-compatible `chat/completions` endpoint, answered as a stream,
  asked again on a rate limit — ported to `runtime/src/llm.rs` behind the
  `Llm` trait, so that a test can answer from a script. **Specified.**
  **The client holds no key and has no way to get one** — no key file, no
  variable, no authorization of its own. It talks to the LLM service.
  Said by a maintainer (2026-12-08), on seeing tests that still went for
  a key: the tests use the LLM service; none accesses a key.
  *It was not always so.* Until that day the client could be given the
  `file:` URL of a key file, and eight of its nine tests gave it one —
  a dummy — to see the header it produced. That path was removed whole,
  with the crate that read the file. Every test of the client now goes
  through the real service, in front of a scripted provider, and the
  provider sees the service's key and nothing of the client's.
- **Inside a container, the runtime holds no key.** **Specified.** A small
  service, `llm-service` (a crate of the `servex` workspace, `servyi/servex`), runs
  on the
  host, where it is permitted to see the keys. It acts like an LLM that
  needs no key: the runtime's client is pointed at it with no key at all,
  and it passes what it is asked on to the real LLM, with a key (M17).
  **Specified.** Its configuration is JSON given as text, in the shape
  `{ provider, url, keys: [key1, …] }` — one provider, or several under
  `providers` — with the keys in it as text.
- **Choosing a provider; several keys.** **Specified.** When providers are
  several, the request chooses one — in its model, as `zai/glm-5.3-flash`,
  the way the repository's own tooling names models — and the service
  strips the name before passing the model on. For a provider with several
  keys, the keys are tried in a random order, and what a refusal does
  depends on what it says about the key, read from the provider's own
  code in the body: a key refused as **invalid** (`401`, `403`) is set
  aside for good, with an error logged; a **concurrency limit** (`1302`,
  `1305`) is counted, and the key stays; a **limit over time or a budget
  spent** (any other `429`) blocks the key — it moves to a second table,
  and a flush every 60 s brings every blocked key back. A request that
  finds every key blocked waits, looking every 200 ms whether the client
  gave up. (Answered 2026-12-08, with the approval of `servyi/servex`#1;
  `1302` was since measured as the code of a concurrency limit, M18. The
  wording here first described an earlier handling of refused keys, which
  the review of that pull request replaced.)
- Every function of 2.6 is a host function as in M10. State shared by
  them — the messages, the views — lives in the host runtime's per-VM
  state.
- A transition function is looked up by name for every transition. A
  handle to one, taken before a code change, still runs the old code
  (M5).
- The round trip of 2.8 runs inside the engine, on the built-in
  `JSON`, and the report of 2.8 is produced there too (M6).

### 2.2 The code

**Specified.** One big shared TypeScript source defines any number of
state types, each of the shape

```ts
interface State {
  next_transition: string;
}
```

and a table of transitions, keyed by that string:

```ts
TRANSITIONS[trans]: (State) => (LLM prompt, State) | Result
```

A transition takes the thread's state and returns one of two things:

- `(LLM prompt, State)` — an LLM prompt to ask, and the state to
  continue from;
- `Result` — the task is finished; this value goes back to the thread
  that spawned this one.

**Specified.** On a `(LLM prompt, State)` outcome the LLM is asked,
and its reply is added to the context of the thread. The reply is
visible to the next transition.

**Specified.** A `Result` is passed by reference, not copied: the object
stays in the shared heap and a reference to it goes to the parent
(2.4).

### 2.3 Threads

**Specified.** Multiple Rust threads each have their own object, of one
of the `State` types, in the big shared heap. Each Rust thread
repeatedly calls the next function on its state.

Each thread has a unique id: the `ContextId` this codebase already has
(hierarchical, displayed as a dotted name such as `1.2.3`).

**Specified.** Every state is a handle in the host: a Rust thread holds
its thread's state object as a rooted handle.

*Assumed.* It holds it in the outermost handle scope of its attached
`Thread`, which lives as long as the thread does; every transition
opens a scope nested in that one. Between transitions the thread is
inside `enter_syscall` (2.1). Measured on that shape (M2).

*Assumed.* The thread takes that handle by name: the script leaves the
state in a global of the engine, and the thread reads the global with a
property read under its outermost scope. It never reads a pointer
through the word `eval` or `execute` returns (M12). Measured in E2.

A thread is taken up again by its name: `ContextId::from_name` makes the
context a dotted name names, and `ContextId::resume_after` lets the ids it
hands out from then on come after the ones an earlier run left on disk
(I1).

### 2.4 Subtasks and results

**Specified.** There is an API for creating subtasks; a subtask is a
new thread. When a thread's transition returns a `Result`, the value is
sent over a Rust channel to the thread that spawned it, which stores it
in its own state object:

```ts
state.children[<child's context id>] = result;
```

*Assumed.* The spawning thread drains its channel at a transition
boundary, so that a transition sees the results that have arrived in
`state.children`. **[Q3]**

**Specified.** The result is passed by handle: the object stays in the
shared heap and only a reference goes to the parent, which stores it
into its own state object.

**Specified.** The reference travels as the handle itself: wrapped in a
newtype that is marked `Send`, it goes over the Rust channel.

A bare handle is not `Send`, and is rooted only through its own thread's
scope (2.1, M4), so this hand-off carries one obligation, and the spike
ran it with that obligation met (M9):

1. the child roots the result in its own scope and sends the handle;
2. the child keeps that scope open, and its thread registered, until the
   parent acknowledges;
3. the parent, a running mutator — so no collection can move the object
   under the read — reads the slot, roots a copy in its own scope, stores
   it into `state.children[<child id>]`, and acknowledges.

The channel then carries the handle and the child's context id.

Also measured, and not the design: the child puts the object into a
container reachable from the global object and only the id crosses the
channel (M4).

### 2.5 Contexts

**Specified.** There is one global store of messages:

```
messages: DashMap<context id, String>              // the full text of every message
```

and each thread has its own view of them:

```
view(thread): DashMap<context id, Option<String>>
```

What a thread sees of a message is decided by its own view:

| the message's id in this thread's view | the thread's context contains |
|---|---|
| absent | nothing — the message is not visible |
| `Some(summary)` | the summary |
| `None` | the full text |

A thread's **context** is a string consisting of all its open messages
and summaries.

**Specified.** A message is created in two ways: by an LLM call, whose
reply becomes a message; and by the script, through `record` (2.6),
which stores a string and returns its context id — so the result of an
external call can be recorded.

Both tables have a file per entry; see 2.10.

*Assumed.* Messages are listed in the order they were opened.
**[Q7]**

### 2.6 The script-facing API

**Specified.** The host exposes these functions to the script:

| function | effect |
|---|---|
| `summarize(msg ctx id, summary)` | in the calling thread's view: `Some(summary)` |
| `delete(msg ctx id)` | removes the message from the calling thread's view — no longer visible. **Called `forget` in script:** `delete(..)` is the JavaScript operator (M13) |
| `unfold(ctx id)` | in the calling thread's view: `None` — the full text is visible |
| `send(msg ctx id, thread ctx id, summary?)` | makes the message visible to that thread, as the summary if one is given, else in full |
| `get_current_context()` | the calling thread's context string — its id is not named for the script |
| `get_current_context(thread ctx id)` | that thread's context string |
| `context_id()` | the calling thread's context id, as its dotted name |
| `get_content(msg ctx id)` | the full text of the message |
| `record(string)` | stores the string as a new message; returns its context id |
| `recompile()` | asks for the code to be recompiled; see 2.7 |
| *(subtask creation)* | creates a new thread; name and arguments not decided **[Q1]** |

By their signatures, `summarize`, `delete` and `unfold` act on the view
of the thread that calls them; `send` and `get_current_context` name a
thread explicitly. In script, `delete` is called `forget` (M13).

**Specified** (2026-12-09). `get_current_context` with no argument is the
calling thread's own — its id is not named for the script — and
`context_id()` gives the calling thread's id. The script no longer finds
its id in a global: what was one thread's was every thread's (M19).

**Specified** (2026-12-12, issue #24; the mirroring law ruled
2026-12-17). The host exposes Node's `fs` as
the global `fs`: the whole synchronous surface — files
(`readFileSync`, `writeFileSync`, `appendFileSync`, `copyFileSync`,
`existsSync`, `openSync`, `renameSync`, `truncateSync`, `unlinkSync`,
`utimesSync`), directories (`mkdirSync`, `mkdtempSync`, `readdirSync`,
`rmdirSync`, `rmSync`, `cpSync`), links (`linkSync`, `lchownSync`,
`lutimesSync`, `readlinkSync`, `realpathSync`, `symlinkSync`), metadata
(`lstatSync`, `statSync`, `statfsSync`), and the descriptor calls
(`closeSync`, `fchmodSync`, `fchownSync`, `fdatasyncSync`, `fstatSync`,
`fsyncSync`, `ftruncateSync`, `futimesSync`, `readSync`, `writeSync`),
with `fs.Stats` and `fs.Dirent` objects from the stat and readdir
calls, and `fs.constants`. What Node itself does not carry on Linux is
not carried either: there is no `lchmodSync`. The Buffer-shaped
signatures are the subset's own, said plainly: `readSync(fd, len[,
position])` answers the bytes as an array and `writeSync(fd, data[,
position])` takes them — the engine has no Buffer to fill. A positioned
`readSync` or `writeSync` acts at the position and leaves the file's own
offset where it was, as `pread` and `pwrite` do; a recursive
`readdirSync` lists the joined relative paths, and its `Dirent`s carry
the basename in `name` and the directory in `path`, as Node's do. The
encodings are Node's, by name and in any capitalisation of one —
`utf8` and its spellings, `latin1`/`binary`, `ascii`, `hex`, `base64`,
`base64url`, and the two-byte `ucs2`/`ucs-2`/`utf16le`/`utf-16le`; any
other name is refused (Node 20+'s wording for a bad one — Node 18 had
it famously inverted), and `buffer` names the bytes themselves, which
a whole-file read refuses (`ERR_UNKNOWN_ENCODING`). The write and append calls
read the `flag` and `mode` options (Node's defaults `w`/`a` and
`0o666`), `mkdirSync` the `mode` option. A flag is refused unless it is
one of Node's spellings or a number of `O_*` bits in the kernel's range
— never guessed (M26). The writes take the encodings as the reads do: a
string is put in its encoding before it is written — `ascii` as
`latin1`, `hex` and `base64` decoded as Node decodes them, leniently. A
string third argument of `writeFileSync` and `appendFileSync` is the
encoding, never a flag; `writeSync` takes it after the position; an
array of bytes is written as it is, a copy's mode carries Node's clone
bits (M32), and `cpSync` takes all of Node's options (M31) — a
directory without `recursive` answers Node's own `ERR_FS_EISDIR`. The blank
`fs.Stats()`/`fs.Dirent()` answer `undefined` fields with working
methods, as Node's blanks do.

**The mirroring law** (ruled 2026-12-17): Node is this module's
specification, one to one. Every behavior is mirrored exactly —
including the ones this module's author finds inconsistent — with a
single exception: **a Node that aborts the process is a defect, and
this runtime must never abort**, so an aborting path is not
reproduced; the runtime answers it in a defined, reasonable way
instead. What Node does on a non-aborting path — throw an uncoded
`TypeError`, answer an empty string, destroy data on a failed copy —
is what this runtime does. Every divergence from Node, kept (an
abort path) or fixed (a mirrored one), is pinned by a test that runs
Node first and compares: Node crashes — no comparison, the pin
asserts only that this runtime does not; Node answers — the answer
must be the same, so a change in Node turns the pin red and this
runtime follows. The comparison suite is that pin for every path
Node runs without dying; the divergence pins are it for the paths
where Node can.

A failed call throws an error object with Node's
properties: `code`, `errno` (libuv's negative numbering), `syscall`,
`path`, and `message` — a type error carries only `code` and `message`,
and an empty path is a path on the error, as Node 24 reports it (M25). **The script's `/` is the container's `/`** (the
maintainer's word, 2026-12-11): paths are Node's own semantics —
absolute as given, relative to the process's working directory — and
the runtime resolves and jails nothing. The bound is the container
itself: no host path is reachable, so no secret is; what the script may
touch is everything the container's own processes may touch. A read
without an encoding answers a plain array of numbers — the engine has
no `Buffer` (M21) — and a write takes a string or such an array.

**Measured** (2026-12-15, node 24.22.3 — its own `lib/fs.js` and
`lib/internal/fs/` read, then every line compared). *Every argument is
checked as node 24 checks it, and in its order* (M27): the options are
refused before the path where Node reads them first, a mode is a number
or a string of octal digits, a time is seconds, a `Date` or a numeric
text, a negative number of seconds is now, and an option object is
checked property by property as Node's spread copies it — an
`undefined` property is refused where the default would be used for an
absent one. A descriptor stands in a path's place for the three
whole-file calls (M29). The digits of a `hex` or `base64` text are read
off its low bytes, as `latin1` writes them. *A number in a range
message is separated only past an unsigned int's width, and never in
one Node builds outside its JavaScript* (M28). The `Stats` fields are
doubles made by the engine (M30). *A copy's mode is honoured* (M32):
with a clone bit the copy is Linux's `FICLONE`, and where the
filesystem cannot clone the forced one fails `ENOTSUP` — what a
filesystem makes of it is the filesystem's, so the suite compares that
answer and the unit test asks the kernel. One engine defect is worked
around in the suite and filed upstream: an unpaired surrogate written as a
literal is misread
([`TriedAngle/KetteVM#119`](https://github.com/TriedAngle/KetteVM/issues/119)),
so the encodings case builds such a string from bytes.

### 2.7 Recompile

**Specified.** The script may change while the system runs. A call to
`recompile()` takes effect like this:

1. the current transition runs to completion and returns to its Rust
   thread;
2. the host waits until **every** Rust thread is at a safepoint outside
   the VM;
3. the code is recompiled and replaced;
4. if it does not compile, the error is added to the context of the
   thread that asked.

*Measured* (M19): every thread of an engine has the same global object.
So the new code is run once, and every thread's next lookup by name finds
it; and compiling it first, without running it, is what step 4 needs
(2.1). What does not change is each thread's state: the Rust thread holds
it as a handle.

A thread that holds its state as a handle keeps its `Thread` (2.3), so
for it "outside the VM" means **inside `enter_syscall`**: it runs no
script and touches no heap, and the GC does not wait for it. A thread
that is attached and merely idle does hold up the GC, and with it every
allocation in the VM (M3).

**Specified.** A waiting thread therefore keeps entering GC safepoints.
Here its wait is one: a single `enter_syscall` around the whole wait.
Parking for a collection again and again works as well; both were
measured, with other threads collecting and allocating meanwhile (M11).
Plain sleeping between short slices of `enter_syscall` is not used: it
stalled under constant collections (M11).

*Assumed.* Every thread enters `enter_syscall` between two transitions,
because the work between them — the LLM call, the store — runs inside
one. That shape passed every measurement, including the ones the
back-to-back variant failed (M11); it is to be kept that way until the
engine's authors have looked at the stalls.

**Specified.** For now the live states are *not* type-checked after a
code change. If a type error is thrown — once the engine has runtime
checks that can throw one — the thread goes into recovery (2.9), like
any other fault.

Left out for now, and to be revisited: re-evaluating every live state
against the declarations after a code change, with a transform function
from old state to new state for intended changes.

**Specified.** The code lives in `agent/code.ts` (2.10), and
`recompile()` compiles what is in that file — which is why it takes no
argument.

**Specified** (answered 2026-12-08, Q24). The agent's code lives in
`agent/code.ts`, and a change that is to last is a change to that
file. **`recompile()` is the ONLY sanctioned way to change it** (ruled
2026-12-20): the script can write the file (the file API, #24), but a
bare write is never loaded and never trusted — the startup stashes any
change to the file and resets to the last committed version, so the
committed code is what runs (#35). A transition defined or altered in
place — by a recovery, or by the agent itself (2.9) — reaches every
thread at once (M19) and is a patch for this run only: the next
`recompile()` replaces it.

**Ruled** (2026-12-19): the call **always takes a patch**. The plain
reload — `recompile()` with no argument, the file as it stands — was
built and deleted (M38): the file as it stands has no version to check
against and no author of its own, and the provenance the patch carries
— its base, its message, its author — is the point. The script can
write the file (the file API, #24), but a bare write is never loaded:
only a patch changes what runs.

**Ruled** (2026-12-20, the review of PR #33): the swap's loop is
**apply the patch, try to compile, and only when it compiles, commit
and replace the code**. Nothing is committed that does not compile —
the try is `git apply` on the agent's tree itself, undone by a restore
of the **one file** when the compile fails, and the commit (`git am`:
the patch's own message, its own author, committed by `servyi-runtime`)
applies the patch again as the first and only change to the tree, so
what was compiled is exactly what is committed. Any uncommitted change
to the code is wiped before the try — also the one file alone: a bare
write is never loaded and never trusted, and the wipe is what makes it
so. The swap resets **the code alone, never the tree** (ruled
2026-12-20): the states that will live in the repository (2.10, #17)
are not the swap's to touch, and their uncommitted writes survive it. After the commit there is
**no automated rollback**: a throw at run is a fault for the normal
fixing loop (2.9), reported to the asking thread. (M39 built the
rollback and the re-evaluation; the ruling took both out — M40; the
copy of the tree the first restructure used was taken out with it —
M42.)

**Specified** (M41, ruled 2026-12-20): the fixing itself is the
**faulting thread's**, not the asking thread's — whichever thread's
transition throws, that thread's recovery is asked with the fault and
does the work; the asker may have already finished its run, and its
context stays clean of the fault entirely. The report of a swap is one
thread's, the fixing another's.

Not said yet: who commits the source a model leaves in the file, when
no patch follows it — **[Q25]**. How new source gets into the file
beyond a patch — **[Q26]** — stays open for what the binary itself
will do (#20, #22).


### 2.8 Store and restore

**Specified.** At each transition the Rust thread must:

1. stringify the current state object;
2. parse the string again;
3. compare the two deeply.

The engine has `JSON.stringify` and `JSON.parse` built in (2.1), so the
round trip can run inside it.

If they are **not equal**, the thread goes into recovery (2.9) until the
state is store-and-restorable. Once it is, the thread stores the state
to disk:

```
agent/states/<contextid>.json
```

**[Q9]**

and only then continues.

The consequence for the script: **a state object is plain data.** It
holds nothing that does not survive a JSON round trip — no functions,
no class instances, and no references into the shared heap.

**Specified.** The report names the mismatch as a path into the object,
followed by the two values that differ:

```
.<id1>.<id2>[<idx>]…: in original object … in restored object …
```

Produced by the spike on a state that did not survive the round trip
(M6):

```
.f: in original object <function> in restored object <missing>
.items[1]: in original object undefined in restored object null
.tmp: in original object NaN in restored object null
```

### 2.9 Recovery

**Specified.** **Recovery** is one path with three triggers. In each,
the thread puts what went wrong into its own context, asks the LLM on
its own Rust thread, and runs any JavaScript the reply carries, in the
environment of the state. The thread does not continue until the fault
is gone.

| trigger | what goes into the context | what the LLM is asked to do |
|---|---|---|
| the round trip is not equal (2.8) | the serialized object and the mismatch location | repair the JS object, and fix the TS code so the state is store-and-restorable |
| `TRANSITIONS[state.next_transition]` does not exist | the state, and the missing name | fix the current state, or fix the code and call `recompile()` |
| a type error is thrown (2.7) | the error | fix the state or the code |

**Specified.** How a recovery runs:

1. what went wrong goes into the thread's own context — for a round
   trip, the serialized object and the location of the mismatch, found
   while walking the recreated object;
2. the LLM is asked. It is a subagent, and it runs on the thread's own
   Rust thread: the thread waits for it;
3. the reply may carry JavaScript — for example in a tool call whose
   fence holds arbitrary JS. That code runs in the environment of the
   state, so it can change the object;
4. the check is repeated, until it passes.

The reply may change the TS code as well; that is a code change
(2.7).

*Assumed.* The exact form of the fence that carries the code is not
decided. **[Q14]**

**Specified** (answered 2026-12-08). A repair's JavaScript may change
the code as well as the state: it may define or alter a transition, right
there in the environment. It does not have to go through the code file.
Said again by a maintainer on 2026-12-08: a recovery can change the code,
and so can the agent itself. That change reaches every thread at once
(M19); whether it is also kept in `agent/code.ts` is **[Q21]**.

*Observed* (M16). Given what the table above says goes into the context —
the state, and the missing name — the real model's stable choice is the
code: it defines the missing transition as one that returns the state
unchanged. The fault is gone; the thread ends at once, its state its
Result. Whether that is the repair wanted, or the context should also say
which transitions the code has — so that a repair can send the state on to
one of them — is **[Q23]**.

*Assumed.* Until `recompile()` exists, that is the only way a recovery
changes the code: writing `agent/code.ts` and compiling it again is not
built yet. **[Q21]**

Besides these, the LLM is involved in the ordinary run of a
transition: a `(LLM prompt, State)` outcome asks it a prompt, and the
reply joins the thread's context (2.2).

### 2.10 Files on disk

**Specified.**

```
agent/code.ts                 the shared source; recompile() compiles it (2.7)
agent/states/<ctxid>.json     the state of the thread with that context id (2.8)
agent/states/<ctxid>.ctx      that thread's view of its context, as JSON
agent/memory/<ctxid>.txt      the full text of the message with that context id
```

**Specified** (answered 2026-12-08). The `.ctx` file is the thread's
view of 2.5, stored as JSON: a list of `[ctxid, summary]` pairs, in the
order the messages were opened, with `null` where the thread sees the
message in full. A message the view does not list is not visible. A
summary may contain any text, line breaks included.

*Why JSON.* An earlier assumption stored one line per message,
`ctxid: summary`. That cannot hold a summary with a line break —
*observed:* `summarize(id, 'line one\nline two')` was accepted, and
after the store was reopened the summary's second line came back as a
message. Reading those lines was also hand parsing, which the
repository's lint policy admits only with a maintainer's approval.

*Assumed.* The `memory` files are the global store of 2.5.

**Specified** (answered 2026-12-08, Q24). The whole agent lives in a
git repository, with changes to its memory and to its code committed:
the `agent/` directory above is that repository. Who commits, when, and
under what name is **[Q25]**.

**Specified.** Both are written whenever the memory they hold changes:
a `memory` file when a message is created (2.5), a `.ctx` file when the
thread's view changes — a `summarize`, `delete`, `unfold` or `send` that
touches it (2.6).

**[Q9]**

### 2.11 The binaries

**Specified** (ruled 2026-12-22, for #20 and #22). Two binary crates,
connected by servatui: `servyi` is the server, `servyi-chat` the
client that talks to it.

**`servyi`** takes no argument. It makes its **agent folder in the
cwd** — the default is `agent/` under the working directory, the
store's root the cwd itself. `--agent <path>` overrides where the
folder sits; `--ip <ip>` binds a specific address, and otherwise the
server binds **every interface, `0.0.0.0`** (ruled 2026-12-22) — a
chat beside it and a chat through a container boundary both reach it.
The port is a fixed default of the workspace's own, `7331`, a named
constant in the crate. The **chat** connects to the loopback by
default — `127.0.0.1`, where the server it talks to runs beside it.

**The startup** is the server's first work, the two issues the binary
owns: the agent folder is created, **git is ensured and the agent's
repository created** — `git init` where there is none, and the code
committed as the first commit where the repository is fresh (#27,
said 2026-12-11: the agent must always live in a git repository, and
it is the binary's job) — and **any change to `code.ts` is stashed and
the file reset to the last committed version** (#35), so the committed
code is what the agent runs from.

**The connection** is servatui's protocol machinery over TCP: the
protocols are the same type-state chains, run by `Protocol::run_client`
on the client and served by `ServerHandle::handle_connection` on the
server — both are generic over the connection, and the binaries give
them a TCP one with the same newline-delimited JSON framing the
framework's socket connection uses.

**The protocols**, for now, serve the root subagent alone — context id
`0`, `ContextId::root()`:

- `send <text>` — the message is recorded into the root's context, and
  the server answers with the message's id.
- `poll` — the server answers with the root's visible messages, each
  its id and the text the context renders for it (the full text, or a
  summary where the thread sees one), in the context's order.

**`servyi-chat`** takes `--ip` with the same default, and its
command surface is **one surface — the protocols'** (ruled
2026-12-24): the framework's `clap_tree` builds the CLI from the
protocols themselves — `send <message>`, `poll` — the same names the
TUI's prompt carries, and each protocol renders its answer in its
own client step, so the one-shot's console and the TUI's log print
the same lines. **No command at all is the TUI**: the framework's
connection-generic TUI (servatui's `run_tui_with_connector`, the
connector seam of its #11) over the chat's own TCP connections — the
log, the input line, the scrollbar, Ctrl+D to leave. `send <text>`
sends the message to the root subagent; the chat keeps running, and
**in the background `poll` runs once a second**: all the received
messages enumerated, the unseen ones printed — each tracked, so each
prints once (ruled 2026-12-23; there is no "tail" of its own — the
background is `poll`, periodically). `poll` prints the root's whole
context once, in the context's order, and exits — the record of what
the chat received. The earlier rounds' `get-context` command is
superseded: the protocol's own name is the command.

**The container shape** (ruled 2026-12-22): the server runs inside
the container and the chat outside it — and the default bind of
every interface serves both, the chat beside it and the chat through
the boundary. The protocol is plain TCP with the framework's framing:
address-agnostic, nothing of it is loopback's own. The end-to-end
proof runs where a container runtime exists (CI's runner has docker;
the development sandbox here has none): the server's binary in a real
container — debian with git, the mounted working directory — the
client outside, through the published port; the agent folder the
startup made inside is read from the mount. A second test runs the
**whole stack inside one container** — the chat started with
`docker exec` in the same container (its own namespaces: the loopback
it connects at is the container's, which is the defaults pairing
proved — the server bound every interface, the chat connected at
the loopback), bounded by a `timeout` because its tail runs forever
by design. The message's id is pinned from the server's own poll
answer (the context's numbering: the first message is `1`), and the
chat's stdout must agree with it — two clients, one answer, and no
output parsing anywhere: the id is never scraped out of anyone's
output.

**The LLM the server asks** (the wiring ruled 2026-12-22, the loop
ruled 2026-12-23): `--llm <base url>` and `--model <model>` — the
servex service's address and the model, the same two the runtime's
client takes, held by the server from the start. The environment's
convention holds: `SERVYI_LLM_BASE` and `SERVYI_LLM_MODEL` are the
flags' fallbacks, and inside a container the base is
`http://host.docker.internal:8787` — the service on the host, where
the keys may live. The server builds and validates the client at
startup (a malformed address is a failed start); a base **without a
scheme names an http service** — `http://` is put in front of it
(ruled 2026-12-24, #41: the URL library alone cannot sort it out —
it takes `localhost:8787`, which the user means as a host and a
port, for a URL of the *scheme* `localhost` — so the `://`
separator is the mark of a scheme the user wrote, and a scheme the
client does not speak is a failed start, not a request that fails
five retries later); it holds **no key, ever** — the client takes
an address and nothing else. Where the
flags are absent the server starts without an LLM held: it asks
nothing, and the sends are records alone.

**The loop behind the server** (ruled 2026-12-23: *just the whole
context, no system message*; 2026-12-24, #43: *the send never waits
for it*): where an LLM is held, a message landing in the root's
context is not the last word. The send records the message and
answers with its id **at once** — the LLM's latency never holds a
command line — and signals the loop's worker: one thread for the
server's whole life, which asks with the whole context (every
message's text, in the context's order, as one user message — the
client's wire carries exactly one; a system message never enters
it, and over rounds the LLM sees its own earlier replies) and
records the reply into the same context, where a tail, or a
`get-context`, finds it. A message arriving mid-ask signals again;
the next ask carries it. The reply's id is the context's next.

**`servyi-chat`'s two commands**: `send <text>` (the message, then
the tail) and `get-context` — the root's whole context printed once,
in the context's order, and exit. The command's name is clap's own
spelling of it (ruled 2026-12-23: use the derive's default; the
underscored `get_context` of the earlier round was a name forced
against the tool).

**The test double** (`crates/mock-llm`): an OpenAI-compatible
`chat/completions` endpoint as a binary — scripted replies, every
request's JSON body appended to a record file, the SSE frames built
as the JSON they are (serde structs, never hand-written strings).
The whole loop is tested against the real wire with no key
anywhere: what the mock records is what the server asked.

*Left open, for the rounds that follow*: the engine behind the loop,
the default agent code and its system prompt (#22), subtasks (#16),
the TypeScript step (#21), the fence semantics of a reply (#7), and
what a future `run` prints.

## 3. The loop of one thread

My reading of the pieces above, as one procedure. Confirm it.

```
state = this thread's handle to its state object                   // 2.3

loop {
    (the thread has been waiting in enter_syscall)              // 2.7
    drain the result channel into state.children[<child id>]        // 2.4

    look up TRANSITIONS[state.next_transition] by name, every time  // 2.9
        absent  -> recovery, then retry

    call it with state                                            // 2.2
        (prompt, state') -> state = state'
        Result           -> break
        a type error     -> recovery                               // 2.9

    if a recompile was requested, wait for it here                 // 2.7
        (every thread detached, or in enter_syscall)

    round-trip check: stringify, parse, compare deeply             // 2.8
        unequal -> recovery until equal                            // 2.9

    write agent/states/<contextid>.json                            // 2.10

    ask the LLM: get_current_context() + prompt
        the reply is added to this thread's context               // 2.2
}
send the child id over the channel to the spawning thread          // 2.4
```

### What is implemented of it

In `runtime/src/task.rs` (`Runner::run`), tested in `runtime/tests/loop.rs`
against an LLM that answers from a script:

- the ordinary path, whole: the lookup by name, the call with the host's
  handle, the round trip, the store, the ask, the reply into the context;
- the three faults of 2.9, each detected and sent to recovery rather than
  to an end: a transition the code does not have, an error a transition
  threw, a state that does not survive the round trip;
- recovery as far as it goes without `recompile()`: the fault goes into
  the context, the LLM is asked on the thread, and the JavaScript of one
  `js` block in its reply runs in the environment of the state — and may
  change the code as well (2.9). A repair that does not run is reported
  in the context, and the fault is tried again;
- a thread resuming from `agent/states/<ctxid>.json`, its ids continuing
  after the ones the earlier run handed out (I1);
- two threads at once on one engine, their states, reports and contexts
  kept apart (M19 fixed; M20's lock);
- the engine's tools out of the script's reach: `KetteTools` is taken off
  the global object at setup, and `eval`, `Function` and `JSON` stay (M21);
- Node's `fs` as the global `fs` (2.6, M23): the synchronous surface on
  the container's `/`, no jail, errors thrown as Node-shaped objects,
  every argument checked as node 24 checks it (M27–M31);
- a recompile asked for (2.7, M22): the patch — what `git
  format-patch` makes, carrying its own commit message and author — has
  its application as the version check: an unappliable patch is shared
  and rejected at the asking site, the first ask wins, the transition
  that asked runs to completion, every drive stands at its boundary, and
  the last to arrive applies the patch as a commit (committed by
  `servyi-runtime`), compiles the patched code (failure: the commit
  undone, the old code back, nothing committed), and runs it; every
  drive goes on with the new code (I4).

Not yet: draining results (2.4) — left out for now, by a maintainer's
word — and a repair's change to the code reaching `agent/code.ts` (Q21).

**A defect, found with M19 — fixed.** The runtime kept each thread's
state, the report the host reads and the thread's context id in globals
(`globalThis.state`, `__host`, `CTX_ID`) — and those are every thread's.
Two threads at once overwrote each other's; it had gone unnoticed because
no test ran two threads at once. Now each Rust thread holds its state and
its report object as handles, passes them to the script as arguments, and
reads the report's properties by name; the state a transition returns
leaves on the report, and a repair's JavaScript runs in a wrapper whose
`state` argument is the thread's. A thread's own context is asked for
with no argument, its id with `context_id()` (2.6). A test runs two
threads at once on one engine — and what its first run found is M20:
the runtime's own script evaluations are one at a time.

*Assumed*, and implemented that way — confirm or correct:

- **The shim.** The host adds a script of its own to the code,
  `runtime/src/shim.js`. The host never reads a returned value (M12): it
  calls a shim function with the thread's report object and state, and
  reads the report's properties by name (M19).
- **Telling the outcomes apart.** An outcome that is an array of two is the
  `(LLM prompt, State)` pair; anything else is the `Result`. **[Q17]**
- **A first state.** A thread that is not a subtask starts from a state the
  caller hands in, as JSON — unless an earlier run of it stored one.
- **The ask.** One user message: the thread's context, a blank line, then
  the prompt. No system message. **[Q18]**
- **A bound on recovery.** A fault that is still there after five
  recoveries in a row ends the run, with the fault; the state stays on
  disk. A failure of the LLM itself ends the run the same way — it is not
  one of the three faults.
- **The fence.** One `js` block in the reply carries the repair (Q14).
- **What a repair may touch.** Specified: the state, and the code too
  (2.9). The request tells the model both.

## 4. Invariants

Stated so that they can be reviewed and tested.

- **I1 — identity.** A thread, its context id and its state object
  correspond one to one; ids are never reused.
- **I2 — plain data.** A state object survives stringify → parse
  unchanged (deep equality) at every transition boundary. A thread
  whose state does not is repaired; it does not continue.
- **I3 — durable before continue.** A thread continues past a
  transition only after its state is on disk.
- **I4 — code swap at a safepoint.** The code is replaced only when
  every Rust thread is outside the VM.
- **I5 — visibility.** A thread sees a message exactly when the
  message is in that thread's view; it sees the summary or the full
  text according to the view's entry.
- **I6 — results find their parent.** A child's `Result` reaches
  exactly the thread that spawned it, and is stored under that child's
  context id.
- **I7 — a fault is not a crash.** A round trip that is not equal, a
  missing transition or a thrown type error sends the thread to
  recovery; none of them ends the thread.
- **I8 — in host code, in `enter_syscall`.** A thread that holds its
  `Thread` and is not running script is inside `enter_syscall`.
- **I9 — lookups follow the code.** A transition function is looked up
  by name at every transition; nothing caches one across a code change.

## 5. What this replaces

**Specified.** The direction is dropped; the following are superseded
by this design and are not to be built upon:

- `src/checkpoint.rs` — the two-piece checkpointing/handle library;
- `src/state.rs` — the state machine layer over it;
- `snapshot/` and `cross-version-fixtures/`.

**Said by a maintainer** (2026-12-08). This design is a different
paradigm, and has its own repository, [`servyi/servyi`](https://github.com/servyi/servyi).
The code listed above stays where it is, in `servyi/states`, as the
record of the earlier direction.

What carries over: `ContextId` as the thread and message ids of this
design — in `runtime/src/context_id.rs` of the new repository, where
the runtime takes it from.

## Open questions

Numbers are stable: a question that gets answered leaves this table,
and its answer goes into the body as specified.

| # | Question |
|---|---|
| Q1 | Creating a subtask: the API's name, and what it is given (a state object? a transition name? a prompt?). |
| Q3 | When does a spawning thread write arrived results into `state.children` — at every transition boundary, as assumed in 2.4? |
| Q7 | In what order are messages listed in a thread's context: the order they were opened, or something else? |
| Q9 | `<ctxid>` in a file name: is it the dotted name, so the file is `agent/states/1.2.3.json`? |
| Q14 | What is the form of the fence in an LLM reply that carries JavaScript to run — and what is a recovery asked, in words? |
| Q17 | At run time, how does the host tell a `(LLM prompt, State)` outcome from a `Result`? Assumed: an array of two is the pair. |
| Q18 | What exactly is the LLM asked for a transition: is it one user message holding the context and then the prompt, with no system message? |
| Q21 | When a repair changes the code from its JavaScript — a transition defined or altered in the environment — is that change also written to `agent/code.ts`, so that it outlives the run? |
| Q25 | The agent's repository (2.10): who commits, and when — after each change to memory, and at each change to the code, before `recompile()` loads it? What does a commit say, and whose name is on it? |
| Q26 | How does new code get into `agent/code.ts`? The script cannot write a file. One way: the LLM's reply carries the new source in a block, and the host writes it. Another: something outside edits the file, and the script calls `recompile()`. |
| Q23 | For a state that names a transition the code does not have, the real model repairs by defining that transition as a no-op (M16). Is that acceptable, or should the fault put into the context also list the transitions the code does have, so that a repair can send the state on to one of them? |
| Q19 | How is the TypeScript erased to the JavaScript the engine takes? For now `agent/code.ts` has to hold plain JavaScript — which is valid TypeScript — because no TypeScript tool is at hand. |
