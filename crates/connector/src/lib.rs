//! AskTap connector. Catches the moments an agent needs you, and carries your
//! answer back into the same session.
//!
//! The hook side only writes a small file to a spool folder, so it is fast and
//! never depends on the desk being up.

pub mod claude;
pub mod codex;
pub mod event;
pub mod fsx;
pub mod hook;
pub mod install;
pub mod paths;
pub mod service;

/// What happened when an answer was handed to an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// The agent has it.
    Sent,
    /// Not now: the session is busy or open in a terminal. Try again later.
    Wait(String),
    /// Something went wrong that may pass. Try again, a limited number of times.
    Retry(String),
    /// It can't work. Tell the person.
    Fail(String),
}
