//! EV BT control, native rewrite of the Python app. Same wire codec, API and data file.
pub mod protocol;
pub mod features;
pub mod security;
pub mod transport;
pub mod service;
#[cfg(feature = "ble")]
pub mod ble;
pub mod api;
pub mod cli;
pub mod svc;
