//! Hard caps on the resources a `ffi` program can consume.
//!
//! Phase 10 extends this file; the shape lives here now so every allocation and
//! every trampoline slot goes through it from the start.  An unbounded
//! `ffi.new` is a denial-of-service primitive, and an unbounded number of live
//! callbacks exhausts the static trampoline pool.

/// The caps one state enforces.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Largest single `ffi.new` allocation, in bytes.
    pub max_allocation: usize,
    /// Largest number of live trampoline slots across every family.
    pub max_callbacks: usize,
    /// Largest number of `ffi.load` handles a state may hold.
    pub max_libraries: usize,
}

impl Limits {
    /// The default single-allocation cap: [`Limits::MAX_ALLOCATION`].
    ///
    /// 64 MiB is far above any buffer this repository's samples allocate (the
    /// largest is a 4 KiB DnD payload) yet small enough that a runaway
    /// `ffi.new("char[?]", huge)` fails cleanly instead of driving the process
    /// into swap.  Phase 10 makes it opt-out per state.
    pub const MAX_ALLOCATION: usize = 64 * 1024 * 1024;

    /// 512 live callbacks: `wx/events.lua` pools one per (handler, event type),
    /// and the widest sample connects a few dozen.
    pub const MAX_CALLBACKS: usize = 512;

    /// 64 loaded libraries; `ffi.load` is used twice in this repository.
    pub const MAX_LIBRARIES: usize = 64;
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_allocation: Limits::MAX_ALLOCATION,
            max_callbacks: Limits::MAX_CALLBACKS,
            max_libraries: Limits::MAX_LIBRARIES,
        }
    }
}
