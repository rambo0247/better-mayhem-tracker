//! The MP4 container every recording goes through: a crash-safe fragmented
//! writer used during capture, a reader, keyframe-aligned cut, join, and the
//! progressive fast-start writer for finished files. No re-encoding anywhere;
//! samples are copied byte for byte.

mod boxes;
mod edit;
mod fragment;
mod moov;
mod progressive;
mod read;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

pub use edit::{cut, duration_ms, join};
pub use fragment::FragmentWriter;
pub use progressive::write;
pub use read::read;

/// One encoded frame or audio packet, and where its bytes live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// Track timescale units; pts = dts + cts_offset.
    pub dts: i64,
    pub duration: u32,
    pub cts_offset: i32,
    pub sync: bool,
    /// Index into [`Movie::sources`].
    pub source: u16,
    /// Byte offset of the sample data in that source file.
    pub offset: u64,
    pub size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub timescale: u32,
    /// The whole `avc1` or `mp4a` box.
    pub sample_entry: Vec<u8>,
    pub samples: Vec<Sample>,
}

/// Sample tables over the files that hold the bytes. Cutting and joining
/// only rearrange the tables; [`write`] is what copies bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movie {
    pub sources: Vec<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub video: Track,
    pub audio: Option<Track>,
}
