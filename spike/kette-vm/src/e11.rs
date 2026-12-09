//! E11 — how a thread waits, and what others can do meanwhile.
//!
//! While one attached thread waits for 300 ms — inside one `enter_syscall`,
//! or in slices that each end in `enter_syscall` — a worker thread runs 30
//! rounds. What a round is separates three cases:
//!
//!   e11a   an explicit `heap().collect()` only
//!   e11b   script only, allocating enough for automatic collections
//!   e11c   script, then an explicit `heap().collect()`
//!
//! Each case runs under a watchdog, because one of them stalls.
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::{R, eval_i64, new_vm};

const WAIT: Duration = Duration::from_millis(300);
const SLICE: Duration = Duration::from_millis(1);
const ROUNDS: u32 = 30;
const WATCHDOG: Duration = Duration::from_secs(10);
// The watchdog, overridable: under collect-on-every-allocation a round of 2000 objects is 2000 collections.
fn watchdog() -> Duration {
    std::env::var("E11_WATCHDOG_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(WATCHDOG)
}
const ALLOC: &str = "var a = []; for (var i = 0; i < 2000; i++) a.push({ x: i }); 1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Round {
    CollectOnly,
    ScriptOnly,
    ScriptThenCollect,
}

fn round(w: &mut vm::Thread, kind: Round) -> R {
    if kind != Round::CollectOnly {
        eval_i64(w, ALLOC)?;
    }
    if kind != Round::ScriptOnly {
        w.heap().collect();
    }
    Ok(())
}

/// How the waiting thread waits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// one `enter_syscall` around the whole wait
    OneSyscall,
    /// plain sleeping between slices of `enter_syscall`
    Slices,
    /// no `enter_syscall`: `park_for_collection`, the engine's own safepoint,
    /// entered again and again, with plain sleeping in between
    Parks,
}

fn one(name: &'static str, kind: Round, wait: Wait, free_running: bool) {
    let vm = new_vm();
    let (ask, asked) = mpsc::channel::<()>();
    let (done, done_rx) = mpsc::channel::<u32>();

    let worker_vm = vm.clone();
    let worker = std::thread::spawn(move || -> R {
        let mut w = worker_vm.attach();
        let mut rounds = 0;
        if free_running {
            // no handshake at all: just the work, then one report
            for _ in 0..ROUNDS {
                round(&mut w, kind)?;
            }
            done.send(ROUNDS).map_err(|_| "waiter gone")?;
            return Ok(());
        }
        while rounds < ROUNDS && w.heap().enter_syscall(|| asked.recv()).is_ok() {
            round(&mut w, kind)?;
            rounds += 1;
            done.send(rounds).map_err(|_| "waiter gone")?;
        }
        Ok(())
    });

    std::thread::spawn(move || {
        std::thread::sleep(watchdog());
        eprintln!("[{name}] STALLED: not finished within {:?}", watchdog());
        std::process::exit(99);
    });

    let mut waiter = vm.attach();
    let started = Instant::now();
    let mut rounds_done = 0;
    if wait == Wait::Parks {
        let mut rounds = 0;
        while started.elapsed() < WAIT && rounds < ROUNDS {
            waiter.heap().park_for_collection();
            if !free_running {
                ask.send(()).map_err(|_| "worker gone").ok();
            }
            match done_rx.recv_timeout(WAIT.saturating_sub(started.elapsed())) {
                Ok(r) => rounds = r,
                Err(_) => break,
            }
            std::thread::sleep(SLICE);
        }
        rounds_done = rounds;
    } else if wait == Wait::Slices {
        while started.elapsed() < WAIT {
            std::thread::sleep(SLICE);
            let left = WAIT.saturating_sub(started.elapsed()).min(SLICE);
            rounds_done = waiter.heap().enter_syscall(|| {
                std::thread::sleep(left);
                if rounds_done < ROUNDS {
                    ask.send(()).map_err(|_| "worker gone").ok();
                }
                done_rx.try_recv().unwrap_or(rounds_done)
            });
        }
    } else {
        rounds_done = waiter.heap().enter_syscall(|| {
            let deadline = started + WAIT;
            let mut rounds = 0;
            while Instant::now() < deadline && rounds < ROUNDS {
                ask.send(()).map_err(|_| "worker gone").ok();
                match done_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(r) => rounds = r,
                    Err(_) => break,
                }
            }
            std::thread::sleep(WAIT.saturating_sub(started.elapsed()));
            rounds
        });
    }
    eprintln!("[{name}] the wait is over: {rounds_done} of {ROUNDS} rounds done");
    drop(ask);
    // the waiter is still attached: it joins from inside enter_syscall
    let worker = waiter.heap().enter_syscall(|| worker.join());
    match worker {
        Ok(Ok(())) => {
            eprintln!("[{name}] PASS: all {ROUNDS} rounds finished while the other thread waited")
        }
        Ok(Err(e)) => eprintln!("[{name}] FAIL: {e}"),
        Err(_) => eprintln!("[{name}] FAIL: the worker panicked"),
    }
}

/// `e11f-<wait>`: the free-running worker (no handshake with the waiter),
/// script then an explicit collection each round, under one waiting style.
pub fn e11(which: &str) {
    // `e11f-<wait>`: the free-running worker, script then an explicit
    // collection each round. `e11g-<wait>`: the free-running worker, script
    // only — the design's own case: threads run transitions, others wait.
    for (prefix, kind) in [
        ("e11f-", Round::ScriptThenCollect),
        ("e11g-", Round::ScriptOnly),
    ] {
        if let Some(style) = which.strip_prefix(prefix) {
            let wait = match style {
                "one" => Wait::OneSyscall,
                "parks" => Wait::Parks,
                "slices" => Wait::Slices,
                _ => return,
            };
            let base = prefix.trim_end_matches('-');
            let name = match wait {
                Wait::OneSyscall => format!("{base}-one"),
                Wait::Parks => format!("{base}-parks"),
                Wait::Slices => format!("{base}-slices"),
            };
            let name = Box::leak(name.into_boxed_str());
            one(name, kind, wait, true);
            return;
        }
    }
    let (kind, wait, name) = match which {
        "e11a" => (Round::CollectOnly, Wait::OneSyscall, "E11a"),
        "e11a-slices" => (Round::CollectOnly, Wait::Slices, "E11a-slices"),
        "e11a-parks" => (Round::CollectOnly, Wait::Parks, "E11a-parks"),
        "e11b" => (Round::ScriptOnly, Wait::OneSyscall, "E11b"),
        "e11b-slices" => (Round::ScriptOnly, Wait::Slices, "E11b-slices"),
        "e11b-parks" => (Round::ScriptOnly, Wait::Parks, "E11b-parks"),
        "e11c" => (Round::ScriptThenCollect, Wait::OneSyscall, "E11c"),
        "e11c-slices" => (Round::ScriptThenCollect, Wait::Slices, "E11c-slices"),
        "e11c-parks" => (Round::ScriptThenCollect, Wait::Parks, "E11c-parks"),
        _ => return,
    };
    one(name, kind, wait, false);
}
