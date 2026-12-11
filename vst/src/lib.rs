#![allow(unexpected_cfgs)] // objc 0.2 checks the retired cargo-clippy flag.

mod engine;
mod midi;
mod plugin;
mod sender;

#[cfg(feature = "editor")]
pub mod editor;
