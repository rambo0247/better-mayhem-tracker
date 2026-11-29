//! The boxes that describe the tracks: `ftyp`, sample entries and `moov`.
//! The fragmented writer emits it with empty sample tables and an `mvex`; the
//! progressive writer fills the tables in.

use super::Sample;
use super::boxes::{Fourcc, Put, put_box, put_chunk_offsets, put_full_box};
use crate::recording::capture::{AudioFormat, VideoFormat};

/// The movie header's own timescale: milliseconds.
pub const MOVIE_TIMESCALE: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
}

/// A run of samples stored back to back in the file, at an absolute offset.
pub struct Chunk {
    pub count: usize,
    pub offset: u64,
}

pub struct TrackSpec<'a> {
    pub id: u32,
    pub kind: Kind,
    pub timescale: u32,
    pub sample_entry: &'a [u8],
    /// In `timescale` units.
    pub duration: u64,
    /// Empty in a fragmented file's `moov`.
    pub samples: &'a [Sample],
    pub chunks: &'a [Chunk],
}

pub fn ftyp(fragmented: bool) -> Vec<u8> {
    let mut out = Vec::new();
    put_box(&mut out, b"ftyp", |o| {
        o.extend_from_slice(b"isom");
        o.u32(512);
        o.extend_from_slice(b"isom");
        o.extend_from_slice(if fragmented { b"iso6" } else { b"iso2" });
        o.extend_from_slice(b"avc1mp41");
    });
    out
}

pub fn avc1(video: &VideoFormat) -> Vec<u8> {
    let mut out = Vec::new();
    put_box(&mut out, b"avc1", |o| {
        o.zeros(6);
        o.u16(1);
        o.zeros(16);
        o.u16(video.width as u16);
        o.u16(video.height as u16);
        o.u32(0x0048_0000);
        o.u32(0x0048_0000);
        o.u32(0);
        o.u16(1);
        o.zeros(32);
        o.u16(0x0018);
        o.u16(0xffff);
        put_box(o, b"avcC", |o| o.extend_from_slice(&video.avcc));
        // BT.709, limited range: what both platforms' encoders produce. Intel's
        // Windows encoder leaves the stream untagged, and players then guess.
        put_box(o, b"colr", |o| {
            o.extend_from_slice(b"nclx");
            o.u16(1);
            o.u16(1);
            o.u16(1);
            o.push(0);
        });
    });
    out
}

pub fn mp4a(audio: &AudioFormat) -> Vec<u8> {
    let mut out = Vec::new();
    put_box(&mut out, b"mp4a", |o| {
        o.zeros(6);
        o.u16(1);
        o.zeros(8);
        o.u16(audio.channels);
        o.u16(16);
        o.u32(0);
        o.u32(audio.sample_rate << 16);
        put_full_box(o, b"esds", 0, 0, |o| put_es_descriptor(o, &audio.asc));
    });
    out
}

fn put_descriptor(out: &mut Vec<u8>, tag: u8, body: &[u8]) {
    out.push(tag);
    if body.len() < 0x80 {
        out.push(body.len() as u8);
    } else {
        out.push(0x80 | (body.len() >> 7) as u8);
        out.push((body.len() & 0x7f) as u8);
    }
    out.extend_from_slice(body);
}

fn put_es_descriptor(out: &mut Vec<u8>, asc: &[u8]) {
    let mut config = Vec::new();
    config.push(0x40); // MPEG-4 audio
    config.push(0x15); // audio stream
    config.zeros(3);
    config.u32(0);
    config.u32(0);
    put_descriptor(&mut config, 0x05, asc);

    let mut es = Vec::new();
    es.u16(0);
    es.push(0);
    put_descriptor(&mut es, 0x04, &config);
    put_descriptor(&mut es, 0x06, &[0x02]);
    put_descriptor(out, 0x03, &es);
}

const IDENTITY_MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn put_matrix(out: &mut Vec<u8>) {
    for value in IDENTITY_MATRIX {
        out.u32(value);
    }
}

fn clamp32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn to_movie_ticks(duration: u64, timescale: u32) -> u64 {
    duration * u64::from(MOVIE_TIMESCALE) / u64::from(timescale)
}

/// `moov` for these tracks. A fragmented file passes tracks with no samples
/// and a zero `movie_duration`, and gets an `mvex` so players expect `moof`s.
pub fn moov(
    movie_duration: u64,
    video_size: (u32, u32),
    tracks: &[TrackSpec],
    fragmented: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    put_box(&mut out, b"moov", |o| {
        put_full_box(o, b"mvhd", 0, 0, |o| {
            o.u32(0);
            o.u32(0);
            o.u32(MOVIE_TIMESCALE);
            o.u32(clamp32(movie_duration));
            o.u32(0x0001_0000);
            o.u16(0x0100);
            o.zeros(10);
            put_matrix(o);
            o.zeros(24);
            o.u32(tracks.len() as u32 + 1);
        });
        for track in tracks {
            put_trak(o, track, video_size);
        }
        if fragmented {
            put_box(o, b"mvex", |o| {
                for track in tracks {
                    put_full_box(o, b"trex", 0, 0, |o| {
                        o.u32(track.id);
                        o.u32(1);
                        o.u32(0);
                        o.u32(0);
                        o.u32(match track.kind {
                            Kind::Video => 0x0101_0000,
                            Kind::Audio => 0x0200_0000,
                        });
                    });
                }
            });
        }
    });
    out
}

fn put_trak(out: &mut Vec<u8>, track: &TrackSpec, video_size: (u32, u32)) {
    put_box(out, b"trak", |o| {
        put_full_box(o, b"tkhd", 0, 3, |o| {
            o.u32(0);
            o.u32(0);
            o.u32(track.id);
            o.u32(0);
            o.u32(clamp32(to_movie_ticks(track.duration, track.timescale)));
            o.zeros(8);
            o.u16(0);
            o.u16(0);
            o.u16(if track.kind == Kind::Audio { 0x0100 } else { 0 });
            o.u16(0);
            put_matrix(o);
            let (w, h) = if track.kind == Kind::Video {
                video_size
            } else {
                (0, 0)
            };
            o.u32(w << 16);
            o.u32(h << 16);
        });
        put_box(o, b"mdia", |o| {
            put_full_box(o, b"mdhd", 0, 0, |o| {
                o.u32(0);
                o.u32(0);
                o.u32(track.timescale);
                o.u32(clamp32(track.duration));
                o.u16(0x55c4); // "und"
                o.u16(0);
            });
            put_full_box(o, b"hdlr", 0, 0, |o| {
                o.u32(0);
                let (handler, name): (&Fourcc, &[u8]) = match track.kind {
                    Kind::Video => (b"vide", b"VideoHandler\0"),
                    Kind::Audio => (b"soun", b"SoundHandler\0"),
                };
                o.extend_from_slice(handler);
                o.zeros(12);
                o.extend_from_slice(name);
            });
            put_box(o, b"minf", |o| {
                match track.kind {
                    Kind::Video => put_full_box(o, b"vmhd", 0, 1, |o| o.zeros(8)),
                    Kind::Audio => put_full_box(o, b"smhd", 0, 0, |o| o.zeros(4)),
                }
                put_box(o, b"dinf", |o| {
                    put_full_box(o, b"dref", 0, 0, |o| {
                        o.u32(1);
                        put_full_box(o, b"url ", 0, 1, |_| {});
                    });
                });
                put_stbl(o, track);
            });
        });
    });
}

/// Equal neighbours collapsed into (count, value).
fn runs<T: PartialEq + Copy>(values: impl Iterator<Item = T>) -> Vec<(u32, T)> {
    let mut runs: Vec<(u32, T)> = Vec::new();
    for value in values {
        match runs.last_mut() {
            Some((count, last)) if *last == value => *count += 1,
            _ => runs.push((1, value)),
        }
    }
    runs
}

fn put_stbl(out: &mut Vec<u8>, track: &TrackSpec) {
    let samples = track.samples;
    put_box(out, b"stbl", |o| {
        put_full_box(o, b"stsd", 0, 0, |o| {
            o.u32(1);
            o.extend_from_slice(track.sample_entry);
        });
        put_full_box(o, b"stts", 0, 0, |o| {
            let table = runs(samples.iter().map(|s| s.duration));
            o.u32(table.len() as u32);
            for (count, duration) in table {
                o.u32(count);
                o.u32(duration);
            }
        });
        if track.kind == Kind::Video && samples.iter().any(|s| !s.sync) {
            put_full_box(o, b"stss", 0, 0, |o| {
                let sync: Vec<u32> = (1..)
                    .zip(samples)
                    .filter(|(_, s)| s.sync)
                    .map(|(n, _)| n)
                    .collect();
                o.u32(sync.len() as u32);
                for n in sync {
                    o.u32(n);
                }
            });
        }
        if samples.iter().any(|s| s.cts_offset != 0) {
            put_full_box(o, b"ctts", 1, 0, |o| {
                let table = runs(samples.iter().map(|s| s.cts_offset));
                o.u32(table.len() as u32);
                for (count, offset) in table {
                    o.u32(count);
                    o.i32(offset);
                }
            });
        }
        put_full_box(o, b"stsc", 0, 0, |o| {
            let table: Vec<(u32, u32)> = runs(track.chunks.iter().map(|c| c.count as u32))
                .into_iter()
                .scan(1, |first, (repeat, count)| {
                    let entry = (*first, count);
                    *first += repeat;
                    Some(entry)
                })
                .collect();
            o.u32(table.len() as u32);
            for (first_chunk, count) in table {
                o.u32(first_chunk);
                o.u32(count);
                o.u32(1);
            }
        });
        put_full_box(o, b"stsz", 0, 0, |o| {
            o.u32(0);
            o.u32(samples.len() as u32);
            for sample in samples {
                o.u32(sample.size);
            }
        });
        let offsets: Vec<u64> = track.chunks.iter().map(|c| c.offset).collect();
        put_chunk_offsets(o, &offsets);
    });
}
