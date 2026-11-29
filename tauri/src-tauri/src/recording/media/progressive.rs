//! The finished file: ftyp, moov with full sample tables, then one mdat, so
//! a player can start and seek as soon as the first bytes arrive.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::boxes::mdat_header;
use super::moov::{Chunk, Kind, MOVIE_TIMESCALE, TrackSpec, ftyp, moov};
use super::{Movie, Track};

/// A track's samples are stored in chunks of this many seconds of media,
/// interleaved with the other track's, so streaming reads stay sequential.
const CHUNK_SECONDS: i64 = 1;

/// `count` samples of one track starting at `first`, stored together.
struct Slot {
    track: usize,
    first: usize,
    count: usize,
}

/// Everything about the output except the sample bytes.
struct Plan {
    /// ftyp, moov and the mdat header.
    head: Vec<u8>,
    /// The mdat's contents, in order.
    slots: Vec<Slot>,
    payload: u64,
}

/// Writes `movie` as a progressive, fast-start MP4, copying sample bytes from
/// its sources. Goes to `<path>.tmp` first and is renamed into place.
/// Returns the file's size.
///
/// Each track's timeline is its sample durations laid end to end from 0.
pub fn write(path: &Path, movie: &Movie) -> io::Result<u64> {
    let plan = plan(movie);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if let Err(e) = copy_out(&tmp, movie, &plan) {
        fs::remove_file(&tmp).ok();
        return Err(e);
    }
    fs::rename(&tmp, path)?;
    Ok(plan.head.len() as u64 + plan.payload)
}

fn copy_out(tmp: &Path, movie: &Movie, plan: &Plan) -> io::Result<()> {
    let mut sources = movie
        .sources
        .iter()
        .map(File::open)
        .collect::<io::Result<Vec<_>>>()?;
    let tracks = tracks_of(movie);
    let mut out = BufWriter::with_capacity(1 << 20, File::create(tmp)?);
    out.write_all(&plan.head)?;
    for slot in &plan.slots {
        let samples = &tracks[slot.track].samples[slot.first..slot.first + slot.count];
        let mut i = 0;
        while i < samples.len() {
            // Neighbours that are also neighbours in the source go in one read
            let (source, offset) = (samples[i].source, samples[i].offset);
            let mut len = u64::from(samples[i].size);
            while i + 1 < samples.len()
                && samples[i + 1].source == source
                && samples[i + 1].offset == offset + len
            {
                i += 1;
                len += u64::from(samples[i].size);
            }
            i += 1;
            let file = sources
                .get_mut(usize::from(source))
                .ok_or_else(|| io::Error::other("sample names a source that is not listed"))?;
            file.seek(SeekFrom::Start(offset))?;
            let copied = io::copy(&mut (&mut *file).take(len), &mut out)?;
            if copied != len {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
    out.flush()?;
    out.get_ref().sync_all()
}

fn tracks_of(movie: &Movie) -> Vec<&Track> {
    std::iter::once(&movie.video)
        .chain(movie.audio.as_ref())
        .collect()
}

fn plan(movie: &Movie) -> Plan {
    let tracks = tracks_of(movie);

    let mut slots: Vec<(i64, Slot)> = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let origin = track.samples.first().map_or(0, |s| s.dts);
        let window = i64::from(track.timescale) * CHUNK_SECONDS;
        let mut last_window = None;
        for (i, sample) in track.samples.iter().enumerate() {
            let w = (sample.dts - origin).div_euclid(window);
            if last_window == Some(w) {
                slots.last_mut().expect("a slot is open").1.count += 1;
            } else {
                last_window = Some(w);
                slots.push((
                    w,
                    Slot {
                        track: index,
                        first: i,
                        count: 1,
                    },
                ));
            }
        }
    }
    slots.sort_by_key(|(window, slot)| (*window, slot.track));
    let slots: Vec<Slot> = slots.into_iter().map(|(_, slot)| slot).collect();

    // Where each slot's bytes start within the mdat's contents
    let mut relative = Vec::with_capacity(slots.len());
    let mut payload = 0u64;
    for slot in &slots {
        relative.push(payload);
        payload += tracks[slot.track].samples[slot.first..slot.first + slot.count]
            .iter()
            .map(|s| u64::from(s.size))
            .sum::<u64>();
    }

    let durations: Vec<u64> = tracks
        .iter()
        .map(|t| t.samples.iter().map(|s| u64::from(s.duration)).sum())
        .collect();
    let movie_duration = tracks
        .iter()
        .zip(&durations)
        .map(|(t, d)| d * u64::from(MOVIE_TIMESCALE) / u64::from(t.timescale))
        .max()
        .unwrap_or(0);
    let header = mdat_header(payload);
    let ftyp = ftyp(false);

    // The chunk offsets are absolute and so depend on how long moov is,
    // which depends on whether they need 64 bits. It settles in a few passes.
    let mut data_start = 0u64;
    let head = loop {
        let chunks: Vec<Vec<Chunk>> = (0..tracks.len())
            .map(|track| {
                slots
                    .iter()
                    .zip(&relative)
                    .filter(|(slot, _)| slot.track == track)
                    .map(|(slot, rel)| Chunk {
                        count: slot.count,
                        offset: data_start + rel,
                    })
                    .collect()
            })
            .collect();
        let specs: Vec<TrackSpec> = tracks
            .iter()
            .enumerate()
            .map(|(i, track)| TrackSpec {
                id: i as u32 + 1,
                kind: if i == 0 { Kind::Video } else { Kind::Audio },
                timescale: track.timescale,
                sample_entry: &track.sample_entry,
                duration: durations[i],
                samples: &track.samples,
                chunks: &chunks[i],
            })
            .collect();
        let mut head = ftyp.clone();
        head.extend(moov(
            movie_duration,
            (movie.width, movie.height),
            &specs,
            false,
        ));
        head.extend_from_slice(&header);
        if head.len() as u64 == data_start {
            break head;
        }
        data_start = head.len() as u64;
    };
    Plan {
        head,
        slots,
        payload,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::recording::media::Sample;

    fn sample(dts: i64, size: u32) -> Sample {
        Sample {
            dts,
            duration: 90_000,
            cts_offset: 0,
            sync: dts == 0,
            source: 0,
            offset: 0,
            size,
        }
    }

    /// A movie whose samples sit past 4 GB in the output, built from tables
    /// alone; nothing here touches a file.
    fn huge_movie() -> Movie {
        Movie {
            sources: vec![PathBuf::from("never-opened")],
            width: 1920,
            height: 1080,
            video: Track {
                timescale: 90_000,
                sample_entry: vec![0, 0, 0, 8, b'a', b'v', b'c', b'1'],
                samples: (0..4).map(|i| sample(i * 90_000, 3_000_000_000)).collect(),
            },
            audio: None,
        }
    }

    #[test]
    fn offsets_past_4_gb_use_co64_and_a_64_bit_mdat() {
        let plan = plan(&huge_movie());
        assert_eq!(plan.payload, 12_000_000_000);
        let head = &plan.head;
        let contains = |needle: &[u8]| head.windows(needle.len()).any(|w| w == needle);
        assert!(contains(b"co64"));
        assert!(!contains(b"stco"));
        // size 1, "mdat", then the 64-bit size
        let hdr = &head[head.len() - 16..];
        assert_eq!(&hdr[..8], [&1u32.to_be_bytes()[..], b"mdat"].concat());
        assert_eq!(hdr[8..], (12_000_000_000u64 + 16).to_be_bytes());
    }

    #[test]
    fn small_files_keep_32_bit_offsets_and_mdat() {
        let mut movie = huge_movie();
        movie.video.samples.truncate(2);
        for s in &mut movie.video.samples {
            s.size = 1000;
        }
        let plan = plan(&movie);
        let contains = |needle: &[u8]| plan.head.windows(needle.len()).any(|w| w == needle);
        assert!(contains(b"stco") && !contains(b"co64"));
        let hdr = &plan.head[plan.head.len() - 8..];
        assert_eq!(hdr, [&2008u32.to_be_bytes()[..], b"mdat"].concat());
    }
}
