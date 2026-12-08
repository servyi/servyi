//! Experiments against KetteVM for the script-engine design. The
//! experiments themselves are in `main.rs`.
//!
//! A handle cannot be sent to another thread. The compiler says so:
//!
//! ```compile_fail
//! use vm::{Handle, Value};
//! fn require_send<T: Send>() {}
//! fn f(h: Handle<'_, Value>) {
//!     require_send::<Handle<'_, Value>>();
//!     let _ = h;
//! }
//! ```
