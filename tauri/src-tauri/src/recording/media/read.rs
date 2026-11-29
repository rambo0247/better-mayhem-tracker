//! Reads sample tables out of an MP4: the `moov` tables of a progressive file
//! and every whole `moof` of a fragmented one.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::boxes::{self, Cursor, all, at, first, full, invalid};
use super::moov::Kind;
use super::{Movie, Sample, Track};

/// What a track's `mdhd`, `hdlr`, `stsd` and `trex` say about it.
struct TrackInfo {
    id: u32,
    kind: Kind,
    timescale: u32,
    sample_entry: Vec<u8>,
    defaults: Defaults,
    samples: Vec<Sample>,
    /// Where the next fragment's first sample starts when it has no `tfdt`.
    next_dts: i64,
}

#[derive(Clone, Copy, Default)]
struct Defaults {
    duration: u32,
    size: u32,
    flags: u32,
}

/// Reads a file this module wrote, fragmented or progressive. A fragmented
/// file that stops mid-fragment reads up to its last whole fragment.
pub fn read(path: &Path) -> io::Result<Movie> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut tracks: Option<Vec<TrackInfo>> = None;
    let mut pos = 0;
    while let Some((kind, header, size)) = box_at(&mut file, pos, len)? {
        if size < header {
            return Err(invalid("box is smaller than its header"));
        }
        let end = pos + size;
        if end > len {
            // The last box was cut short; a torn moov means no file at all
            break;
        }
        match &kind {
            b"moov" => {
                let body = read_bytes(&mut file, pos + header, size - header)?;
                tracks = Some(parse_moov(&body)?);
            }
            b"moof" => {
                let Some(tracks) = tracks.as_mut() else {
                    return Err(invalid("fragment before the moov"));
                };
                let body = read_bytes(&mut file, pos + header, size - header)?;
                if !add_fragment(tracks, &body, pos, len)? {
                    break;
                }
            }
            _ => {}
        }
        pos = end;
    }
    let tracks = tracks.ok_or_else(|| invalid("no moov box"))?;
    movie_from(tracks, path)
}

/// The type, header length and total length of the box at `pos`, or none at
/// the end of the file.
fn box_at(file: &mut File, pos: u64, len: u64) -> io::Result<Option<(boxes::Fourcc, u64, u64)>> {
    if pos + 8 > len {
        return Ok(None);
    }
    let head = read_bytes(file, pos, 16.min(len - pos))?;
    let mut cursor = Cursor::new(&head);
    let size = u64::from(cursor.u32()?);
    let kind: boxes::Fourcc = cursor.take(4)?.try_into().expect("4 bytes");
    Ok(Some(match size {
        0 => (kind, 8, len - pos),
        1 => (kind, 16, cursor.u64()?),
        n => (kind, 8, n),
    }))
}

fn read_bytes(file: &mut File, pos: u64, count: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0; usize::try_from(count).map_err(|_| invalid("box too large"))?];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn parse_moov(moov: &[u8]) -> io::Result<Vec<TrackInfo>> {
    let mut tracks = Vec::new();
    for trak in all(moov, b"trak")? {
        let missing = || invalid("trak is missing a box");
        let (version, _, mut tkhd) = full(first(trak, b"tkhd")?.ok_or_else(missing)?)?;
        tkhd.skip(if version == 1 { 16 } else { 8 })?;
        let id = tkhd.u32()?;

        let mdia = at(trak, &[b"mdia"])?.ok_or_else(missing)?;
        let (version, _, mut mdhd) = full(first(mdia, b"mdhd")?.ok_or_else(missing)?)?;
        mdhd.skip(if version == 1 { 16 } else { 8 })?;
        let timescale = mdhd.u32()?;

        let (_, _, mut hdlr) = full(first(mdia, b"hdlr")?.ok_or_else(missing)?)?;
        hdlr.skip(4)?;
        let kind = match hdlr.take(4)? {
            b"vide" => Kind::Video,
            b"soun" => Kind::Audio,
            _ => continue,
        };

        let stbl = at(mdia, &[b"minf", b"stbl"])?.ok_or_else(missing)?;
        let (_, _, mut stsd) = full(first(stbl, b"stsd")?.ok_or_else(missing)?)?;
        stsd.skip(4)?;
        let entry_start = stsd.take(4)?;
        let entry_len = u32::from_be_bytes(entry_start.try_into().expect("4 bytes")) as usize;
        let entry_body = stsd.take(entry_len.checked_sub(4).ok_or_else(missing)?)?;
        let sample_entry = [entry_start, entry_body].concat();

        tracks.push(TrackInfo {
            id,
            kind,
            timescale,
            sample_entry,
            defaults: Defaults::default(),
            samples: read_tables(stbl)?,
            next_dts: 0,
        });
    }
    if let Some(mvex) = first(moov, b"mvex")? {
        for trex in all(mvex, b"trex")? {
            let (_, _, mut c) = full(trex)?;
            let id = c.u32()?;
            c.skip(4)?;
            let defaults = Defaults {
                duration: c.u32()?,
                size: c.u32()?,
                flags: c.u32()?,
            };
            if let Some(track) = tracks.iter_mut().find(|t| t.id == id) {
                track.defaults = defaults;
            }
        }
    }
    for track in &mut tracks {
        track.next_dts = track
            .samples
            .last()
            .map_or(0, |s| s.dts + i64::from(s.duration));
    }
    Ok(tracks)
}

/// The samples a progressive `stbl` describes.
fn read_tables(stbl: &[u8]) -> io::Result<Vec<Sample>> {
    let missing = || invalid("stbl is missing a table");
    let (_, _, mut stsz) = full(first(stbl, b"stsz")?.ok_or_else(missing)?)?;
    let uniform = stsz.u32()?;
    let count = stsz.u32()? as usize;
    let sizes = (0..count)
        .map(|_| {
            if uniform != 0 {
                Ok(uniform)
            } else {
                stsz.u32()
            }
        })
        .collect::<io::Result<Vec<u32>>>()?;

    let (_, _, mut stts) = full(first(stbl, b"stts")?.ok_or_else(missing)?)?;
    let mut durations = Vec::with_capacity(count);
    for _ in 0..stts.u32()? {
        let (n, duration) = (stts.u32()?, stts.u32()?);
        durations.extend((0..n).map(|_| duration));
    }

    let mut cts = vec![0; count];
    if let Some(body) = first(stbl, b"ctts")? {
        let (_, _, mut c) = full(body)?;
        let mut at = 0;
        for _ in 0..c.u32()? {
            let (n, offset) = (c.u32()? as usize, c.i32()?);
            for slot in cts.iter_mut().skip(at).take(n) {
                *slot = offset;
            }
            at += n;
        }
    }

    let mut sync = vec![true; count];
    if let Some(body) = first(stbl, b"stss")? {
        let (_, _, mut c) = full(body)?;
        sync.fill(false);
        for _ in 0..c.u32()? {
            let number = c.u32()? as usize;
            *sync
                .get_mut(number.wrapping_sub(1))
                .ok_or_else(|| invalid("stss names a sample that does not exist"))? = true;
        }
    }

    let chunk_offsets = if let Some(body) = first(stbl, b"co64")? {
        let (_, _, mut c) = full(body)?;
        (0..c.u32()?)
            .map(|_| c.u64())
            .collect::<io::Result<Vec<_>>>()?
    } else {
        let (_, _, mut c) = full(first(stbl, b"stco")?.ok_or_else(missing)?)?;
        (0..c.u32()?)
            .map(|_| c.u32().map(u64::from))
            .collect::<io::Result<Vec<_>>>()?
    };
    let (_, _, mut stsc) = full(first(stbl, b"stsc")?.ok_or_else(missing)?)?;
    let entries = (0..stsc.u32()?)
        .map(|_| {
            let entry = (stsc.u32()?, stsc.u32()?);
            stsc.skip(4)?;
            Ok(entry)
        })
        .collect::<io::Result<Vec<(u32, u32)>>>()?;

    let mut samples = Vec::with_capacity(count);
    let mut dts = 0i64;
    let mut index = 0;
    for (chunk, &chunk_offset) in (1u32..).zip(&chunk_offsets) {
        let per_chunk = entries
            .iter()
            .rev()
            .find(|(first_chunk, _)| *first_chunk <= chunk)
            .map_or(0, |e| e.1) as usize;
        let mut offset = chunk_offset;
        for _ in 0..per_chunk {
            let (Some(&size), Some(&duration)) = (sizes.get(index), durations.get(index)) else {
                return Err(invalid("sample tables disagree on the sample count"));
            };
            samples.push(Sample {
                dts,
                duration,
                cts_offset: cts[index],
                sync: sync[index],
                source: 0,
                offset,
                size,
            });
            dts += i64::from(duration);
            offset += u64::from(size);
            index += 1;
        }
    }
    if index != count {
        return Err(invalid("sample tables disagree on the sample count"));
    }
    Ok(samples)
}

/// Adds one `moof`'s samples. False when the fragment's bytes are not all in
/// the file, which is where reading stops.
fn add_fragment(
    tracks: &mut [TrackInfo],
    moof: &[u8],
    moof_pos: u64,
    len: u64,
) -> io::Result<bool> {
    let mut added: Vec<(usize, Vec<Sample>)> = Vec::new();
    for traf in all(moof, b"traf")? {
        let (_, flags, mut tfhd) =
            full(first(traf, b"tfhd")?.ok_or_else(|| invalid("traf without tfhd"))?)?;
        let id = tfhd.u32()?;
        let Some(index) = tracks.iter().position(|t| t.id == id) else {
            continue;
        };
        let track = &tracks[index];
        let base = if flags & 0x1 != 0 {
            tfhd.u64()?
        } else {
            moof_pos
        };
        if flags & 0x2 != 0 {
            tfhd.skip(4)?;
        }
        let mut defaults = track.defaults;
        if flags & 0x8 != 0 {
            defaults.duration = tfhd.u32()?;
        }
        if flags & 0x10 != 0 {
            defaults.size = tfhd.u32()?;
        }
        if flags & 0x20 != 0 {
            defaults.flags = tfhd.u32()?;
        }

        let mut dts = match first(traf, b"tfdt")? {
            Some(body) => {
                let (version, _, mut c) = full(body)?;
                if version == 1 {
                    c.u64()? as i64
                } else {
                    i64::from(c.u32()?)
                }
            }
            None => track.next_dts,
        };
        let mut samples = Vec::new();
        let mut next_data = base;
        for trun in all(traf, b"trun")? {
            let (version, flags, mut c) = full(trun)?;
            let count = c.u32()?;
            if flags & 0x1 != 0 {
                next_data = base.wrapping_add_signed(i64::from(c.i32()?));
            }
            let first_flags = if flags & 0x4 != 0 {
                Some(c.u32()?)
            } else {
                None
            };
            for n in 0..count {
                let duration = if flags & 0x100 != 0 {
                    c.u32()?
                } else {
                    defaults.duration
                };
                let size = if flags & 0x200 != 0 {
                    c.u32()?
                } else {
                    defaults.size
                };
                let sample_flags = match (flags & 0x400 != 0, first_flags, n) {
                    (true, _, _) => c.u32()?,
                    (false, Some(f), 0) => f,
                    _ => defaults.flags,
                };
                let cts_offset = if flags & 0x800 != 0 {
                    if version == 0 {
                        c.u32()? as i32
                    } else {
                        c.i32()?
                    }
                } else {
                    0
                };
                samples.push(Sample {
                    dts,
                    duration,
                    cts_offset,
                    sync: sample_flags & 0x1_0000 == 0,
                    source: 0,
                    offset: next_data,
                    size,
                });
                dts += i64::from(duration);
                next_data += u64::from(size);
            }
        }
        if samples.iter().any(|s| s.offset + u64::from(s.size) > len) {
            return Ok(false);
        }
        added.push((index, samples));
    }
    for (index, samples) in added {
        let track = &mut tracks[index];
        if let Some(last) = samples.last() {
            track.next_dts = last.dts + i64::from(last.duration);
        }
        track.samples.extend(samples);
    }
    Ok(true)
}

fn movie_from(tracks: Vec<TrackInfo>, path: &Path) -> io::Result<Movie> {
    let mut video = None;
    let mut audio = None;
    for t in tracks {
        let kind = t.kind;
        let track = Track {
            timescale: t.timescale,
            sample_entry: t.sample_entry,
            samples: t.samples,
        };
        match kind {
            Kind::Video => video = video.or(Some(track)),
            Kind::Audio => audio = audio.or(Some(track)),
        }
    }
    let video = video.ok_or_else(|| invalid("no video track"))?;
    let (width, height) = avc1_size(&video.sample_entry)?;
    Ok(Movie {
        sources: vec![path.to_path_buf()],
        width,
        height,
        video,
        audio,
    })
}

/// The picture size an `avc1` entry carries.
fn avc1_size(entry: &[u8]) -> io::Result<(u32, u32)> {
    let mut c = Cursor::new(entry);
    c.skip(8 + 24)?;
    Ok((u32::from(c.u16()?), u32::from(c.u16()?)))
}
