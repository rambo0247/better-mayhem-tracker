//! Game recording: the live feed's events, the settings, and the capture,
//! clips and media built on them.

pub mod app;
pub mod bookmark_key;
pub mod capture;
pub mod editing;
pub mod events;
pub mod finish;
pub mod hotkey;
pub mod library;
pub mod machine;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod media;
pub mod mixer;
pub mod overlay;
pub mod permissions;
pub mod pipeline;
pub mod plan;
pub mod retention;
pub mod service;
pub mod settings;
pub mod storage;
pub mod sync;
#[cfg(windows)]
mod windows;
