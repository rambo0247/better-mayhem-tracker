use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::boxes::{self, Cursor, all, at, first, full};
use super::*;
use crate::recording::capture::{AudioFormat, Packet, VideoFormat};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bmt-media-{}-{}-{name}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// A real baseline avcC for 320x240, so ffprobe accepts files that carry it.
const AVCC: &str =
    "0142c00dffe100186742c00dd90141fb0110000003001000000303c0f142a48001000568cb83cb20";

fn video_format() -> VideoFormat {
    VideoFormat {
        width: 320,
        height: 240,
        avcc: (0..AVCC.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&AVCC[i..i + 2], 16).unwrap())
            .collect(),
    }
}

fn audio_format() -> AudioFormat {
    AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        asc: vec![0x11, 0x90],
    }
}

/// 25 fps, a keyframe every second.
const FRAME_US: i64 = 40_000;
const GOP: usize = 25;

fn video_packet(i: usize, origin: i64) -> Packet {
    let keyframe = i.is_multiple_of(GOP);
    let mut nal = vec![if keyframe { 0x65 } else { 0x41 }];
    nal.extend((0..8 + i % 5).map(|k| (i + k) as u8));
    let mut data = (nal.len() as u32).to_be_bytes().to_vec();
    data.extend(nal);
    Packet {
        pts_us: origin + i as i64 * FRAME_US,
        keyframe,
        data,
    }
}

fn audio_packet(n: usize, origin: i64) -> Packet {
    Packet {
        pts_us: origin + n as i64 * 1024 * 1_000_000 / 48_000,
        keyframe: true,
        data: vec![n as u8; 6 + n % 4],
    }
}

/// Audio frames that start before `frames` of video end.
fn audio_count(frames: usize) -> usize {
    (0..)
        .take_while(|&n| audio_packet(n, 0).pts_us < frames as i64 * FRAME_US)
        .count()
}

/// Video and audio from t = 1 s, audio arriving with the video frame it
/// starts under. Returns the writer unfinished.
fn write_synthetic(path: &Path, frames: usize) -> FragmentWriter {
    let origin = 1_000_000;
    let mut writer = FragmentWriter::create(path, &video_format(), Some(&audio_format())).unwrap();
    let mut next_audio = 0;
    for i in 0..frames {
        let video = video_packet(i, origin);
        while next_audio < audio_count(frames)
            && audio_packet(next_audio, origin).pts_us <= video.pts_us
        {
            writer.push_audio(audio_packet(next_audio, origin)).unwrap();
            next_audio += 1;
        }
        writer.push_video(video).unwrap();
    }
    for n in next_audio..audio_count(frames) {
        writer.push_audio(audio_packet(n, origin)).unwrap();
    }
    writer
}

fn sample_bytes(movie: &Movie, sample: &Sample) -> Vec<u8> {
    let mut file = fs::File::open(&movie.sources[usize::from(sample.source)]).unwrap();
    file.seek(SeekFrom::Start(sample.offset)).unwrap();
    let mut bytes = vec![0; sample.size as usize];
    file.read_exact(&mut bytes).unwrap();
    bytes
}

fn all_bytes(movie: &Movie) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let video = movie
        .video
        .samples
        .iter()
        .map(|s| sample_bytes(movie, s))
        .collect();
    let audio = movie
        .audio
        .iter()
        .flat_map(|a| &a.samples)
        .map(|s| sample_bytes(movie, s))
        .collect();
    (video, audio)
}

/// The tables without where the bytes live.
fn shape(track: &Track) -> Vec<(i64, u32, i32, bool, u32)> {
    track
        .samples
        .iter()
        .map(|s| (s.dts, s.duration, s.cts_offset, s.sync, s.size))
        .collect()
}

fn fragmented_movie(dir: &TempDir, frames: usize) -> Movie {
    let path = dir.file("live.partial.mp4");
    write_synthetic(&path, frames).finish().unwrap();
    read(&path).unwrap()
}

#[test]
fn fragments_round_trip() {
    let dir = TempDir::new("round-trip");
    let path = dir.file("live.partial.mp4");
    let writer = write_synthetic(&path, 75);
    assert_eq!(writer.video_origin_us(), Some(1_000_000));
    writer.finish().unwrap();
    let movie = read(&path).unwrap();

    assert_eq!((movie.width, movie.height), (320, 240));
    assert_eq!(movie.sources, vec![path.clone()]);
    assert_eq!(movie.video.timescale, 90_000);
    let video = &movie.video.samples;
    assert_eq!(video.len(), 75);
    for (i, s) in video.iter().enumerate() {
        assert_eq!((s.dts, s.duration), (i as i64 * 3600, 3600), "frame {i}");
        assert_eq!(s.sync, i.is_multiple_of(GOP), "frame {i}");
    }
    assert_eq!(duration_ms(&movie), 3000);

    let audio = movie.audio.as_ref().unwrap();
    assert_eq!(audio.timescale, 48_000);
    assert_eq!(audio.samples.len(), audio_count(75));
    for (n, s) in audio.samples.iter().enumerate() {
        assert_eq!(
            (s.dts, s.duration, s.sync),
            (n as i64 * 1024, 1024, true),
            "audio {n}"
        );
    }

    let (video_bytes, audio_bytes) = all_bytes(&movie);
    for (i, bytes) in video_bytes.iter().enumerate() {
        assert_eq!(*bytes, video_packet(i, 0).data, "frame {i}");
    }
    for (n, bytes) in audio_bytes.iter().enumerate() {
        assert_eq!(*bytes, audio_packet(n, 0).data, "audio {n}");
    }
}

#[test]
fn a_killed_writer_leaves_its_closed_fragments() {
    let dir = TempDir::new("killed");
    let path = dir.file("live.partial.mp4");
    // 60 frames: the keyframe at 50 closed two fragments; the third is open
    drop(write_synthetic(&path, 60));
    let movie = read(&path).unwrap();
    assert_eq!(movie.video.samples.len(), 50);
    assert_eq!(duration_ms(&movie), 2000);
    assert!(movie.audio.unwrap().samples.len() >= 90);
}

#[test]
fn a_torn_last_fragment_is_ignored_at_every_length() {
    let dir = TempDir::new("torn");
    let path = dir.file("live.partial.mp4");
    write_synthetic(&path, 75).finish().unwrap();
    let whole = fs::read(&path).unwrap();
    let boundaries = read(&path).unwrap().video.samples.len();
    assert_eq!(boundaries, 75);

    let moov_end = {
        let moov = whole.windows(4).position(|w| w == b"moov").unwrap() - 4;
        moov + u32::from_be_bytes(whole[moov..moov + 4].try_into().unwrap()) as usize
    };
    let torn = dir.file("torn.mp4");
    let mut previous = 0;
    for len in moov_end..=whole.len() {
        fs::write(&torn, &whole[..len]).unwrap();
        let video = read(&torn).unwrap().video.samples.len();
        assert!(
            video.is_multiple_of(GOP) && video >= previous,
            "{video} frames at {len} bytes"
        );
        previous = video;
    }
    assert_eq!(previous, 75);

    // Cut inside the moov: not a file
    fs::write(&torn, &whole[..moov_end - 10]).unwrap();
    assert!(read(&torn).is_err());
}

#[test]
fn packets_before_the_first_keyframe_are_dropped() {
    let dir = TempDir::new("leading");
    let path = dir.file("live.partial.mp4");
    let mut writer = FragmentWriter::create(&path, &video_format(), Some(&audio_format())).unwrap();
    assert_eq!(writer.video_origin_us(), None);
    // Audio from 4.9 s, then delta frames, then the keyframe at 5.0 s
    for n in 0..10 {
        writer.push_audio(audio_packet(n, 4_900_000)).unwrap();
    }
    for i in 1..4 {
        let mut p = video_packet(i, 4_900_000);
        p.keyframe = false;
        writer.push_video(p).unwrap();
    }
    for i in 0..GOP {
        let mut p = video_packet(i, 5_000_000);
        p.keyframe = i == 0;
        writer.push_video(p).unwrap();
    }
    assert_eq!(writer.video_origin_us(), Some(5_000_000));
    writer.finish().unwrap();
    let movie = read(&path).unwrap();
    assert_eq!(movie.video.samples.len(), GOP);
    assert_eq!(movie.video.samples[0].dts, 0);
    let audio = &movie.audio.unwrap().samples;
    assert!(!audio.is_empty() && audio.len() < 10);
    assert!(audio[0].dts >= 0);
}

#[test]
fn audio_that_arrives_late_still_lands() {
    let dir = TempDir::new("late-audio");
    let path = dir.file("live.partial.mp4");
    let mut writer = FragmentWriter::create(&path, &video_format(), Some(&audio_format())).unwrap();
    for i in 0..75 {
        writer.push_video(video_packet(i, 0)).unwrap();
    }
    for n in 0..audio_count(75) {
        writer.push_audio(audio_packet(n, 0)).unwrap();
    }
    writer.finish().unwrap();
    let audio = read(&path).unwrap().audio.unwrap().samples;
    assert_eq!(audio.len(), audio_count(75));
    for (n, s) in audio.iter().enumerate() {
        assert_eq!((s.dts, s.duration), (n as i64 * 1024, 1024));
    }
}

#[test]
fn a_file_without_audio_has_one_track() {
    let dir = TempDir::new("video-only");
    let path = dir.file("live.partial.mp4");
    let mut writer = FragmentWriter::create(&path, &video_format(), None).unwrap();
    for i in 0..30 {
        writer.push_video(video_packet(i, 0)).unwrap();
    }
    assert!(writer.push_audio(audio_packet(0, 0)).is_err());
    writer.finish().unwrap();
    let movie = read(&path).unwrap();
    assert!(movie.audio.is_none());
    assert_eq!(movie.video.samples.len(), 30);
}

#[test]
fn cut_starts_at_the_keyframe_before_start_and_rebases() {
    let dir = TempDir::new("cut");
    let movie = fragmented_movie(&dir, 75);
    let (cut_movie, start) = cut(&movie, 1500, 2200).unwrap();
    assert_eq!(start, 1000);
    let video = &cut_movie.video.samples;
    // Frames 25 through 55: the sample covering 2200 ms is frame 55
    assert_eq!(video.len(), 31);
    assert!(video[0].sync);
    assert_eq!(video[0].dts, 0);
    assert_eq!(video[30].dts, 30 * 3600);
    assert_eq!(duration_ms(&cut_movie), 1240);
    assert_eq!(video[0].offset, movie.video.samples[25].offset);

    let (video_bytes, _) = all_bytes(&cut_movie);
    for (i, bytes) in video_bytes.iter().enumerate() {
        assert_eq!(*bytes, video_packet(25 + i, 0).data);
    }
}

#[test]
fn cut_at_a_keyframe_start_keeps_that_keyframe() {
    let dir = TempDir::new("cut-exact");
    let movie = fragmented_movie(&dir, 75);
    let (cut_movie, start) = cut(&movie, 1000, 1000).unwrap();
    assert_eq!(start, 1000);
    assert_eq!(cut_movie.video.samples.len(), 1);
    let (_, start) = cut(&movie, 999, 1500).unwrap();
    assert_eq!(start, 0);
}

#[test]
fn cut_keeps_the_audio_that_overlaps_the_span() {
    let dir = TempDir::new("cut-audio");
    let movie = fragmented_movie(&dir, 75);
    let (cut_movie, _) = cut(&movie, 1500, 2200).unwrap();
    let audio = &cut_movie.audio.as_ref().unwrap().samples;
    // The span is [1.000 s, 2.240 s): frame 46 ends after 1.000 s and
    // frame 104 starts before 2.240 s
    assert_eq!(audio.len(), 104 - 46 + 1);
    assert_eq!(audio[0].dts, 46 * 1024 - 48_000);
    assert_eq!(
        audio[0].offset,
        movie.audio.as_ref().unwrap().samples[46].offset
    );
    assert_eq!(audio.last().unwrap().dts, 104 * 1024 - 48_000);
    let (_, audio_bytes) = all_bytes(&cut_movie);
    assert_eq!(audio_bytes[0], audio_packet(46, 0).data);
}

#[test]
fn cut_refuses_what_has_no_video() {
    let dir = TempDir::new("cut-none");
    let movie = fragmented_movie(&dir, 75);
    assert!(cut(&movie, 2000, 1000).is_none());
    assert!(cut(&movie, 3000, 4000).is_none());
    assert!(cut(&movie, 2999, 4000).is_some());
}

#[test]
fn join_continues_each_track_where_the_last_ended() {
    let dir = TempDir::new("join");
    let movie = fragmented_movie(&dir, 75);
    let (a, _) = cut(&movie, 0, 999).unwrap();
    let (b, _) = cut(&movie, 2000, 2999).unwrap();
    assert_eq!(a.video.samples.len(), 25);
    let joined = join(&[a.clone(), b.clone()]).unwrap();

    assert_eq!(joined.sources, movie.sources);
    let video = &joined.video.samples;
    assert_eq!(video.len(), 50);
    for (i, s) in video.iter().enumerate() {
        assert_eq!(s.dts, i as i64 * 3600, "frame {i}");
    }
    assert_eq!(duration_ms(&joined), 2000);
    assert!(video[25].sync);
    assert_eq!(video[25].offset, movie.video.samples[50].offset);

    let audio = &joined.audio.as_ref().unwrap().samples;
    let a_audio = &a.audio.as_ref().unwrap().samples;
    let a_end = a_audio
        .last()
        .map(|s| s.dts + i64::from(s.duration))
        .unwrap();
    let boundary = a_audio.len();
    assert_eq!(audio[boundary].dts, a_end);
    for pair in audio.windows(2) {
        assert_eq!(pair[1].dts, pair[0].dts + i64::from(pair[0].duration));
    }
}

#[test]
fn join_lists_each_source_once() {
    let dir = TempDir::new("join-sources");
    let one = fragmented_movie(&dir, 50);
    let other_path = dir.file("other.mp4");
    fs::copy(&one.sources[0], &other_path).unwrap();
    let other = read(&other_path).unwrap();
    let joined = join(&[one.clone(), other.clone(), one.clone()]).unwrap();
    assert_eq!(joined.sources, vec![one.sources[0].clone(), other_path]);
    let used: Vec<u16> = joined.video.samples.iter().map(|s| s.source).collect();
    assert_eq!(used[0], 0);
    assert_eq!(used[50], 1);
    assert_eq!(used[100], 0);
}

#[test]
fn join_errors_when_sample_entries_differ() {
    let dir = TempDir::new("join-mismatch");
    let movie = fragmented_movie(&dir, 50);

    let mut other_video = movie.clone();
    *other_video.video.sample_entry.last_mut().unwrap() ^= 1;
    assert!(
        join(&[movie.clone(), other_video])
            .unwrap_err()
            .contains("video")
    );

    let mut other_audio = movie.clone();
    other_audio.audio.as_mut().unwrap().sample_entry[10] ^= 1;
    assert!(
        join(&[movie.clone(), other_audio])
            .unwrap_err()
            .contains("audio")
    );

    let mut silent = movie.clone();
    silent.audio = None;
    assert!(join(&[movie, silent]).is_err());
    assert!(join(&[]).is_err());
}

#[test]
fn progressive_output_reads_back_the_same_tables_and_bytes() {
    let dir = TempDir::new("progressive");
    let movie = fragmented_movie(&dir, 75);
    let path = dir.file("final.mp4");
    let size = write(&path, &movie).unwrap();
    assert_eq!(size, fs::metadata(&path).unwrap().len());
    assert!(!dir.file("final.mp4.tmp").exists());

    let back = read(&path).unwrap();
    assert_eq!((back.width, back.height), (320, 240));
    assert_eq!(back.video.sample_entry, movie.video.sample_entry);
    assert_eq!(shape(&back.video), shape(&movie.video));
    assert_eq!(
        back.audio.as_ref().map(|a| a.sample_entry.clone()),
        movie.audio.as_ref().map(|a| a.sample_entry.clone())
    );
    assert_eq!(
        shape(back.audio.as_ref().unwrap()),
        shape(movie.audio.as_ref().unwrap())
    );
    assert_eq!(all_bytes(&back), all_bytes(&movie));
    assert_eq!(duration_ms(&back), 3000);
}

#[test]
fn progressive_files_start_with_moov_and_carry_durations_and_sizes() {
    let dir = TempDir::new("progressive-layout");
    let movie = fragmented_movie(&dir, 75);
    let path = dir.file("final.mp4");
    write(&path, &movie).unwrap();
    let bytes = fs::read(&path).unwrap();

    let top = boxes::children(&bytes).unwrap();
    let kinds: Vec<&[u8]> = top.iter().map(|b| &b.kind[..]).collect();
    assert_eq!(kinds, [&b"ftyp"[..], b"moov", b"mdat"]);
    let moov = top[1].body;

    let (_, _, mut mvhd) = full(first(moov, b"mvhd").unwrap().unwrap()).unwrap();
    mvhd.skip(8).unwrap();
    assert_eq!(mvhd.u32().unwrap(), 1000);
    // The longest track: audio runs 8 ms past the video
    assert_eq!(mvhd.u32().unwrap(), 3008);

    let traks = all(moov, b"trak").unwrap();
    assert_eq!(traks.len(), 2);
    let (_, _, mut tkhd) = full(first(traks[0], b"tkhd").unwrap().unwrap()).unwrap();
    tkhd.skip(8 + 4 + 4).unwrap();
    assert_eq!(tkhd.u32().unwrap(), 3000);
    tkhd.skip(8 + 2 + 2 + 2 + 2 + 36).unwrap();
    assert_eq!(
        (tkhd.u32().unwrap() >> 16, tkhd.u32().unwrap() >> 16),
        (320, 240)
    );

    let mdhd_of = |trak: &[u8]| {
        let (_, _, mut c) = full(at(trak, &[b"mdia", b"mdhd"]).unwrap().unwrap()).unwrap();
        c.skip(8).unwrap();
        (c.u32().unwrap(), c.u32().unwrap())
    };
    assert_eq!(mdhd_of(traks[0]), (90_000, 75 * 3600));
    assert_eq!(mdhd_of(traks[1]), (48_000, audio_count(75) as u32 * 1024));

    let stbl = at(traks[0], &[b"mdia", b"minf", b"stbl"]).unwrap().unwrap();
    for table in [b"stts", b"stss", b"stsc", b"stsz", b"stco"] {
        assert!(first(stbl, table).unwrap().is_some(), "{table:?}");
    }
    assert!(
        first(stbl, b"ctts").unwrap().is_none(),
        "no ctts without offsets"
    );
    let (_, _, mut stss) = full(first(stbl, b"stss").unwrap().unwrap()).unwrap();
    assert_eq!(stss.u32().unwrap(), 3);
    assert_eq!(
        [
            stss.u32().unwrap(),
            stss.u32().unwrap(),
            stss.u32().unwrap()
        ],
        [1, 26, 51]
    );
}

#[test]
fn ctts_is_written_only_when_an_offset_is_not_zero_and_reads_back() {
    let dir = TempDir::new("ctts");
    let mut movie = fragmented_movie(&dir, 50);
    for (i, s) in movie.video.samples.iter_mut().enumerate() {
        s.cts_offset = [0, 7200, -3600][i % 3];
    }
    let path = dir.file("final.mp4");
    write(&path, &movie).unwrap();
    assert!(
        fs::read(&path).unwrap().windows(4).any(|w| w == b"ctts"),
        "ctts present"
    );
    assert_eq!(shape(&read(&path).unwrap().video), shape(&movie.video));
}

#[test]
fn a_cut_written_progressively_plays_the_same_bytes() {
    let dir = TempDir::new("cut-write");
    let movie = fragmented_movie(&dir, 75);
    let (clip, _) = cut(&movie, 1500, 2200).unwrap();
    let path = dir.file("clip.mp4");
    write(&path, &clip).unwrap();
    let back = read(&path).unwrap();
    assert_eq!(shape(&back.video), shape(&clip.video));
    let (clip_audio, back_audio) = (clip.audio.as_ref().unwrap(), back.audio.as_ref().unwrap());
    let durations = |t: &Track| {
        t.samples
            .iter()
            .map(|s| (s.duration, s.size))
            .collect::<Vec<_>>()
    };
    assert_eq!(durations(back_audio), durations(clip_audio));
    assert_eq!(all_bytes(&back), all_bytes(&clip));
    assert_eq!(duration_ms(&back), 1240);
}

#[test]
fn a_joined_clip_writes_and_reads_back() {
    let dir = TempDir::new("join-write");
    let movie = fragmented_movie(&dir, 75);
    let (a, _) = cut(&movie, 0, 999).unwrap();
    let (b, _) = cut(&movie, 2000, 2999).unwrap();
    let joined = join(&[a, b]).unwrap();
    let path = dir.file("joined.mp4");
    write(&path, &joined).unwrap();
    let back = read(&path).unwrap();
    assert_eq!(shape(&back.video), shape(&joined.video));
    assert_eq!(all_bytes(&back), all_bytes(&joined));
}

#[test]
fn a_failed_write_leaves_no_file_behind() {
    let dir = TempDir::new("failed-write");
    let mut movie = fragmented_movie(&dir, 50);
    movie.sources[0] = dir.file("gone.mp4");
    let path = dir.file("final.mp4");
    assert!(write(&path, &movie).is_err());
    assert!(!path.exists() && !dir.file("final.mp4.tmp").exists());
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-version").output().is_ok()
}

/// (video packets, audio packets) ffprobe counts. `quiet` also fails on anything
/// ffprobe prints to stderr, which synthetic NAL bytes would trip in the parser.
fn probe(path: &Path, quiet: bool) -> (u32, u32) {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-count_packets", "-show_entries"])
        .args(["stream=codec_type,nb_read_packets", "-of", "compact"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success() && (!quiet || errors.is_empty()),
        "ffprobe: {errors}\n{text}"
    );
    let count = |kind: &str| {
        text.lines()
            .find(|l| l.contains(&format!("codec_type={kind}")))
            .and_then(|l| l.split("nb_read_packets=").nth(1))
            .map_or(0, |n| n.trim().parse().unwrap())
    };
    (count("video"), count("audio"))
}

#[test]
#[ignore = "needs ffprobe on PATH"]
fn ffprobe_accepts_the_progressive_file() {
    assert!(have("ffprobe"), "ffprobe is not on PATH");
    let dir = TempDir::new("ffprobe");
    let movie = fragmented_movie(&dir, 75);
    let live = dir.file("live.partial.mp4");
    let path = dir.file("final.mp4");
    write(&path, &movie).unwrap();
    assert_eq!(probe(&path, false), (75, audio_count(75) as u32));
    assert_eq!(probe(&live, false), (75, audio_count(75) as u32));

    let (clip, _) = cut(&movie, 1500, 2200).unwrap();
    let clip_path = dir.file("clip.mp4");
    write(&clip_path, &clip).unwrap();
    assert_eq!(probe(&clip_path, false).0, 31);
}

/// Decodes every frame and sample; real H.264 and AAC must come out clean.
fn decodes_cleanly(path: &Path) {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && errors.is_empty(),
        "{path:?}: {errors}"
    );
}

/// The AudioSpecificConfig inside an `mp4a` entry's `esds`.
fn asc_of(entry: &[u8]) -> Vec<u8> {
    let esds = &entry[8 + 28..];
    let mut c = Cursor::new(&esds[8 + 4..]);
    // ES descriptor, decoder config descriptor, then the ASC
    let length = |c: &mut Cursor| {
        let mut n = 0usize;
        loop {
            let b = c.u8().unwrap();
            n = (n << 7) | usize::from(b & 0x7f);
            if b & 0x80 == 0 {
                return n;
            }
        }
    };
    assert_eq!(c.u8().unwrap(), 0x03);
    length(&mut c);
    c.skip(3).unwrap();
    assert_eq!(c.u8().unwrap(), 0x04);
    length(&mut c);
    c.skip(13).unwrap();
    assert_eq!(c.u8().unwrap(), 0x05);
    let n = length(&mut c);
    c.take(n).unwrap().to_vec()
}

#[test]
#[ignore = "needs ffmpeg and ffprobe on PATH"]
fn real_h264_and_aac_survive_the_fragment_writer() {
    assert!(
        have("ffmpeg") && have("ffprobe"),
        "ffmpeg and ffprobe are not on PATH"
    );
    let dir = TempDir::new("ffmpeg");
    let source = dir.file("source.mp4");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=3:size=320x240:rate=30",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
        .args([
            "-c:v",
            "libx264",
            "-profile:v",
            "baseline",
            "-bf",
            "0",
            "-g",
            "30",
        ])
        .args([
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-shortest",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(made.success());
    let (frames, packets) = probe(&source, true);
    assert!(frames > 0 && packets > 0);

    let original = read(&source).unwrap();
    assert_eq!(original.video.samples.len() as u32, frames);
    let audio_track = original.audio.as_ref().unwrap();
    let avcc = boxes::first(&original.video.sample_entry[8 + 78..], b"avcC")
        .unwrap()
        .unwrap();
    let video = VideoFormat {
        width: original.width,
        height: original.height,
        avcc: avcc.to_vec(),
    };
    let audio = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        asc: asc_of(&audio_track.sample_entry),
    };

    let live = dir.file("live.partial.mp4");
    let mut writer = FragmentWriter::create(&live, &video, Some(&audio)).unwrap();
    let to_us =
        |dts: i64, cts: i32, scale: u32| (dts + i64::from(cts)) * 1_000_000 / i64::from(scale);
    let mut packets_in: Vec<(i64, bool, Packet)> = Vec::new();
    for s in &original.video.samples {
        let pts_us = to_us(s.dts, s.cts_offset, original.video.timescale);
        let data = sample_bytes(&original, s);
        packets_in.push((
            pts_us,
            true,
            Packet {
                pts_us,
                keyframe: s.sync,
                data,
            },
        ));
    }
    for s in &audio_track.samples {
        let pts_us = to_us(s.dts, 0, audio_track.timescale);
        let data = sample_bytes(&original, s);
        packets_in.push((
            pts_us,
            false,
            Packet {
                pts_us,
                keyframe: true,
                data,
            },
        ));
    }
    packets_in.sort_by_key(|(pts, is_video, _)| (*pts, !*is_video));
    for (_, is_video, packet) in packets_in {
        if is_video {
            writer.push_video(packet).unwrap();
        } else {
            writer.push_audio(packet).unwrap();
        }
    }
    writer.finish().unwrap();
    assert_eq!(
        probe(&live, true),
        (frames, audio_track.samples.len() as u32)
    );

    let final_path = dir.file("final.mp4");
    write(&final_path, &read(&live).unwrap()).unwrap();
    assert_eq!(
        probe(&final_path, true),
        (frames, audio_track.samples.len() as u32)
    );

    let (clip, _) = cut(&read(&live).unwrap(), 1000, 1900).unwrap();
    let clip_path = dir.file("clip.mp4");
    write(&clip_path, &clip).unwrap();
    assert_eq!(probe(&clip_path, true).0, clip.video.samples.len() as u32);
    for file in [&live, &final_path, &clip_path] {
        decodes_cleanly(file);
    }
}
