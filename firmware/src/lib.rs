//! Engine library: the parts of the firmware that don't depend on
//! hardware. Pure logic, host-testable.
//!
//! Build modes:
//!
//! - `cargo build --release`  (device firmware, `no_std`)
//! - `cargo test --target x86_64-unknown-linux-gnu --no-default-features
//!   --features=host`  (host unit tests, std)

#![cfg_attr(not(feature = "host"), no_std)]

pub mod config;
pub mod dim;
pub mod flicker;
pub mod gamma;
pub mod mode;
