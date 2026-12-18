//! Library face of the `kwxlua` binary.
//!
//! The CLI itself lives in `main.rs`. This crate root exposes the modules that
//! decide which Lua ABI a script needs, so `tests/detect.rs` can exercise them
//! directly instead of starting wxWidgets to reach them.

pub mod detect;
pub mod version;
pub mod versions;
