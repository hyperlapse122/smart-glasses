//! Rust core for the Even G2/R1 emulator.

pub mod backend;
pub mod config;
pub mod firmware;
pub mod g2;
pub mod harness;
pub mod input;
pub mod render;
pub mod session;
pub mod state;
pub mod wire;
pub use even_protocol::{crc, errors, proto, r1, util};
