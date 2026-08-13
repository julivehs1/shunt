//! shunt — a power profiler UI for the Nordic PPK2.
//!
//! The application lives in a library rather than directly in the binary so
//! that `src/bin/roundtrip.rs` — the hardware round-trip check — can link
//! against the *same* [`trace`] and [`session`] code the UI runs, instead of
//! pulling the modules in a second time through `#[path]`. Two copies of a
//! module compile to two distinct types, so a round-trip proved against one of
//! them proves nothing about the other.

pub mod app;
pub mod export;
pub mod logic;
pub mod plot;
pub mod prefs;
pub mod session;
pub mod style;
#[cfg(test)]
mod testing;
pub mod trace;
pub mod trigger;
pub mod ui;
pub mod viewport;

pub use app::{App, Message};
