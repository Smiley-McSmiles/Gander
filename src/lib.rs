pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod camera;
pub mod cli;
pub mod cluster;
pub mod config;
pub mod motion;
pub mod qr;
pub mod service;
pub mod store;
pub mod ward;
pub mod webui;
