//! Cut and join: both only rearrange sample tables. dts is what they order
//! by; everything this module writes has pts == dts.

use super::{Movie, Sample, Track};

/// Where the track's last sample ends, in its own timescale.
fn track_end(track: &Track) -> i64 {
    track
        .samples
        .last()
        .map_or(0, |s| s.dts + i64::from(s.duration))
}

/// The video track's span in milliseconds.
pub fn duration_ms(movie: &Movie) -> u64 {
    let video = &movie.video;
    let Some(first) = video.samples.first() else {
        return 0;
    };
    let span = (track_end(video) - first.dts).max(0) as u64;
    span * 1000 / u64::from(video.timescale)
}

/// The span [start_ms, end_ms] of `movie`: video from the last sync sample at
/// or before start_ms through the sample covering end_ms, audio samples that
/// overlap that, all rebased to 0. Returns the cut and the keyframe's actual
/// start in ms. None when the span is backwards or starts after the movie.
///
/// Audio is rebased by the video's start, so its first sample can start up to
/// one frame before 0; [`super::write`] lays tracks out by duration alone, so
/// that frame plays at 0.
pub fn cut(movie: &Movie, start_ms: u64, end_ms: u64) -> Option<(Movie, u64)> {
    let video = &movie.video;
    let scale = i64::from(video.timescale);
    let (start, end) = (i64::try_from(start_ms).ok()?, i64::try_from(end_ms).ok()?);
    if end < start || start * scale >= track_end(video) * 1000 {
        return None;
    }
    let at_or_before = |s: &Sample, ms: i64| s.dts * 1000 <= ms * scale;
    let first_sync = video.samples.iter().position(|s| s.sync)?;
    let from = video
        .samples
        .iter()
        .rposition(|s| s.sync && at_or_before(s, start))
        .unwrap_or(first_sync);
    let through = video
        .samples
        .partition_point(|s| at_or_before(s, end))
        .saturating_sub(1)
        .max(from);
    let kept = &video.samples[from..=through];
    let base = kept[0].dts;
    let span_end = kept[through - from].dts + i64::from(kept[through - from].duration);

    let video_track = Track {
        timescale: video.timescale,
        sample_entry: video.sample_entry.clone(),
        samples: rebased(kept, base),
    };
    let audio = movie.audio.as_ref().map(|audio| {
        let ascale = i64::from(audio.timescale);
        let base_audio = (base * ascale + scale / 2).div_euclid(scale);
        let overlapping: Vec<Sample> = audio
            .samples
            .iter()
            .filter(|s| {
                (s.dts + i64::from(s.duration)) * scale > base * ascale
                    && s.dts * scale < span_end * ascale
            })
            .cloned()
            .collect();
        Track {
            timescale: audio.timescale,
            sample_entry: audio.sample_entry.clone(),
            samples: rebased(&overlapping, base_audio),
        }
    });
    let cut = Movie {
        sources: movie.sources.clone(),
        width: movie.width,
        height: movie.height,
        video: video_track,
        audio,
    };
    Some((cut, (base * 1000 / scale).max(0) as u64))
}

fn rebased(samples: &[Sample], base: i64) -> Vec<Sample> {
    samples
        .iter()
        .map(|s| Sample {
            dts: s.dts - base,
            ..s.clone()
        })
        .collect()
}

/// The movies back to back, each track's timestamps continuing where the
/// last movie's ended. Errors when the sample entries differ.
pub fn join(movies: &[Movie]) -> Result<Movie, String> {
    let (first, rest) = movies.split_first().ok_or("nothing to join")?;
    for movie in rest {
        if movie.video.sample_entry != first.video.sample_entry
            || movie.video.timescale != first.video.timescale
        {
            return Err("the video encoder settings differ".into());
        }
        match (&movie.audio, &first.audio) {
            (None, None) => {}
            (Some(a), Some(b))
                if a.sample_entry == b.sample_entry && a.timescale == b.timescale => {}
            _ => return Err("the audio settings differ".into()),
        }
    }

    let mut joined = Movie {
        sources: Vec::new(),
        width: first.width,
        height: first.height,
        video: Track {
            timescale: first.video.timescale,
            sample_entry: first.video.sample_entry.clone(),
            samples: Vec::new(),
        },
        audio: first.audio.as_ref().map(|a| Track {
            timescale: a.timescale,
            sample_entry: a.sample_entry.clone(),
            samples: Vec::new(),
        }),
    };
    for movie in movies {
        let remap: Vec<u16> = movie
            .sources
            .iter()
            .map(|path| {
                let index = joined
                    .sources
                    .iter()
                    .position(|p| p == path)
                    .unwrap_or_else(|| {
                        joined.sources.push(path.clone());
                        joined.sources.len() - 1
                    });
                index as u16
            })
            .collect();
        append(&mut joined.video, &movie.video, &remap);
        if let (Some(into), Some(from)) = (&mut joined.audio, &movie.audio) {
            append(into, from, &remap);
        }
    }
    Ok(joined)
}

/// Adds `from`'s samples so the first starts where `into` ends.
fn append(into: &mut Track, from: &Track, remap: &[u16]) {
    let Some(first) = from.samples.first() else {
        return;
    };
    let shift = track_end(into) - first.dts;
    into.samples.extend(from.samples.iter().map(|s| Sample {
        dts: s.dts + shift,
        source: remap[usize::from(s.source)],
        ..s.clone()
    }));
}
