//! Platform-independent types shared by every Rust Windows Manager crate:
//! registry addressing, the change journal and the broker protocol.

pub mod devices;
pub mod health;
pub mod ipc;
pub mod journal;
pub mod lock;
pub mod junk;
pub mod policy;
pub mod reg;
pub mod repair;
pub mod update;

pub use reg::{Hive, RegData, RegTarget};
