//! The live writer: a fragmented MP4 that stays readable after a kill.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use super::boxes::{Put, mdat_header, put_box, put_full_box};
use super::moov::{Kind, TrackSpec, avc1, ftyp, moov, mp4a};
use crate::recording::capture::{AudioFormat, Packet, VideoFormat};

pub const VIDEO_TIMESCALE: u32 = 90_000;
const VIDEO_TRACK: u32 = 1;
const AUDIO_TRACK: u32 = 2;
/// The duration of a video frame with nothing after it to measure against.
const DEFAULT_VIDEO_DURATION: u32 = VIDEO_TIMESCALE / 30;
/// Samples in one AAC-LC frame.
const DEFAULT_AUDIO_DURATION: u32 = 1024;

struct Unit {
    dts: i64,
    data: Vec<u8>,
}

/// What a `trun` needs to know about one sample.
struct Entry {
    duration: u32,
    size: u32,
    sync: bool,
}

/// One track's part of a fragment.
struct Run {
    track: u32,
    base_dts: i64,
    entries: Vec<Entry>,
    /// From the start of the `moof` to this run's bytes in the `mdat`.
    data_offset: u32,
}

/// Writes ftyp and moov up front, then one `moof` + `mdat` per video GOP.
/// Video timescale 90000, audio timescale the sample rate. The first
/// fragment starts at the first video keyframe, which becomes time 0.
pub struct FragmentWriter {
    file: File,
    audio_timescale: Option<u32>,
    origin_us: Option<i64>,
    sequence: u32,
    /// The open GOP: its first sample is a keyframe.
    video: Vec<Unit>,
    last_video_dts: i64,
    /// Audio that arrived before the first keyframe, unstamped.
    early_audio: Vec<Packet>,
    /// Stamped audio not yet in a fragment, oldest first.
    audio: VecDeque<Unit>,
    last_audio_dts: i64,
}

impl FragmentWriter {
    pub fn create(
        path: &Path,
        video: &VideoFormat,
        audio: Option<&AudioFormat>,
    ) -> io::Result<Self> {
        let video_entry = avc1(video);
        let audio_entry = audio.map(mp4a);
        let mut tracks = vec![TrackSpec {
            id: VIDEO_TRACK,
            kind: Kind::Video,
            timescale: VIDEO_TIMESCALE,
            sample_entry: &video_entry,
            duration: 0,
            samples: &[],
            chunks: &[],
        }];
        if let (Some(entry), Some(format)) = (&audio_entry, audio) {
            tracks.push(TrackSpec {
                id: AUDIO_TRACK,
                kind: Kind::Audio,
                timescale: format.sample_rate,
                sample_entry: entry,
                duration: 0,
                samples: &[],
                chunks: &[],
            });
        }
        let mut head = ftyp(true);
        head.extend(moov(0, (video.width, video.height), &tracks, true));
        let mut file = File::create(path)?;
        file.write_all(&head)?;
        file.flush()?;
        Ok(Self {
            file,
            audio_timescale: audio.map(|a| a.sample_rate),
            origin_us: None,
            sequence: 0,
            video: Vec::new(),
            last_video_dts: -1,
            early_audio: Vec::new(),
            audio: VecDeque::new(),
            last_audio_dts: -1,
        })
    }

    pub fn push_video(&mut self, packet: Packet) -> io::Result<()> {
        if self.origin_us.is_none() {
            if !packet.keyframe {
                return Ok(());
            }
            self.origin_us = Some(packet.pts_us);
            for early in std::mem::take(&mut self.early_audio) {
                self.stamp_audio(early);
            }
        }
        let dts = next_dts(
            self.ticks(packet.pts_us, VIDEO_TIMESCALE),
            &mut self.last_video_dts,
        );
        if packet.keyframe {
            self.write_fragment(Some((dts, packet.pts_us)))?;
        }
        self.video.push(Unit {
            dts,
            data: packet.data,
        });
        Ok(())
    }

    pub fn push_audio(&mut self, packet: Packet) -> io::Result<()> {
        if self.audio_timescale.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the file was created without an audio track",
            ));
        }
        if self.origin_us.is_some() {
            self.stamp_audio(packet);
        } else {
            self.early_audio.push(packet);
        }
        Ok(())
    }

    /// Microseconds, in capture time, of the first keyframe written: video
    /// time 0. None before it.
    pub fn video_origin_us(&self) -> Option<i64> {
        self.origin_us
    }

    /// Writes the open fragment and everything still waiting.
    pub fn finish(mut self) -> io::Result<()> {
        self.write_fragment(None)?;
        self.file.flush()
    }

    fn ticks(&self, pts_us: i64, timescale: u32) -> i64 {
        let since_origin = pts_us - self.origin_us.unwrap_or(pts_us);
        (since_origin * i64::from(timescale) + 500_000).div_euclid(1_000_000)
    }

    /// Queues an audio packet, or drops it when it predates the first keyframe.
    fn stamp_audio(&mut self, packet: Packet) {
        let Some(timescale) = self.audio_timescale else {
            return;
        };
        if packet.pts_us < self.origin_us.unwrap_or(i64::MAX) {
            return;
        }
        let raw = self.ticks(packet.pts_us, timescale);
        self.audio.push_back(Unit {
            dts: next_dts(raw, &mut self.last_audio_dts),
            data: packet.data,
        });
    }

    /// Closes the open GOP. `next` is the next keyframe's (dts, pts_us), or
    /// none when the file is ending.
    fn write_fragment(&mut self, next: Option<(i64, i64)>) -> io::Result<()> {
        let video = std::mem::take(&mut self.video);
        let ending = next.is_none();

        let mut ready = match (next, self.audio_timescale) {
            (Some((_, pts_us)), Some(timescale)) => {
                let cutoff = self.ticks(pts_us, timescale);
                self.audio.iter().take_while(|u| u.dts < cutoff).count()
            }
            _ => self.audio.len(),
        };
        // A packet's duration is the gap to its successor, so the newest
        // waits for one unless the file is ending
        if !ending && ready == self.audio.len() {
            ready = ready.saturating_sub(1);
        }
        let audio: Vec<Unit> = self.audio.drain(..ready).collect();

        if video.is_empty() && audio.is_empty() {
            return Ok(());
        }
        let mut runs = Vec::new();
        let mut payload: Vec<&[u8]> = Vec::new();
        if !video.is_empty() {
            let dts: Vec<i64> = video.iter().map(|u| u.dts).collect();
            let durations = durations(&dts, next.map(|n| n.0), DEFAULT_VIDEO_DURATION);
            runs.push(Run {
                track: VIDEO_TRACK,
                base_dts: dts[0],
                entries: video
                    .iter()
                    .zip(durations)
                    .enumerate()
                    .map(|(i, (u, duration))| Entry {
                        duration,
                        size: u.data.len() as u32,
                        sync: i == 0,
                    })
                    .collect(),
                data_offset: 0,
            });
            payload.extend(video.iter().map(|u| u.data.as_slice()));
        }
        if !audio.is_empty() {
            let dts: Vec<i64> = audio.iter().map(|u| u.dts).collect();
            let successor = self.audio.front().map(|u| u.dts);
            let durations = durations(&dts, successor, DEFAULT_AUDIO_DURATION);
            runs.push(Run {
                track: AUDIO_TRACK,
                base_dts: dts[0],
                entries: audio
                    .iter()
                    .zip(durations)
                    .map(|(u, duration)| Entry {
                        duration,
                        size: u.data.len() as u32,
                        sync: true,
                    })
                    .collect(),
                data_offset: 0,
            });
            payload.extend(audio.iter().map(|u| u.data.as_slice()));
        }

        self.sequence += 1;
        let moof_len = moof(self.sequence, &runs).len() as u32;
        let mut offset = moof_len + 8;
        for run in &mut runs {
            run.data_offset = offset;
            offset += run.entries.iter().map(|e| e.size).sum::<u32>();
        }
        let mut bytes = moof(self.sequence, &runs);
        bytes.extend(mdat_header(u64::from(offset - moof_len - 8)));
        for data in payload {
            bytes.extend_from_slice(data);
        }
        // One write per fragment, so a kill tears at most the last one
        self.file.write_all(&bytes)?;
        self.file.flush()
    }
}

/// Strictly increasing, so no sample gets a zero or negative duration.
fn next_dts(dts: i64, last: &mut i64) -> i64 {
    let dts = dts.max(*last + 1);
    *last = dts;
    dts
}

/// Each sample lasts until the next one starts. The last has `end` to measure
/// against, or else repeats the one before it.
fn durations(dts: &[i64], end: Option<i64>, fallback: u32) -> Vec<u32> {
    let mut out: Vec<u32> = dts
        .windows(2)
        .map(|w| u32::try_from(w[1] - w[0]).unwrap_or(u32::MAX))
        .collect();
    out.push(match end {
        Some(end) => u32::try_from(end - dts[dts.len() - 1]).unwrap_or(u32::MAX),
        None => out.last().copied().unwrap_or(fallback),
    });
    out
}

fn moof(sequence: u32, runs: &[Run]) -> Vec<u8> {
    let mut out = Vec::new();
    put_box(&mut out, b"moof", |o| {
        put_full_box(o, b"mfhd", 0, 0, |o| o.u32(sequence));
        for run in runs {
            put_box(o, b"traf", |o| {
                // default-base-is-moof
                put_full_box(o, b"tfhd", 0, 0x02_0000, |o| o.u32(run.track));
                put_full_box(o, b"tfdt", 1, 0, |o| o.u64(run.base_dts as u64));
                // data offset, then duration, size and flags per sample
                put_full_box(o, b"trun", 0, 0x701, |o| {
                    o.u32(run.entries.len() as u32);
                    o.u32(run.data_offset);
                    for entry in &run.entries {
                        o.u32(entry.duration);
                        o.u32(entry.size);
                        o.u32(if entry.sync { 0x0200_0000 } else { 0x0101_0000 });
                    }
                });
            });
        }
    });
    out
}
