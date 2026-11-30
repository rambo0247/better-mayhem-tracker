//! Records one window through this platform's `Recorder` and reports what the
//! capture cost: encoded MB per minute, frame rate, keyframe spacing, and this
//! process's CPU. The same lever on macOS and Windows.
//!
//! cargo run --release --example capture_probe -- --window "<title>" \
//!     [--quality 720|1080|native] [--seconds 60] [--audio] [--mic] [--out clip.mp4]
//!
//! `--out` also writes every packet through the fragmented MP4 writer, then
//! reads the file back and prints its duration and sample counts.

// The clock rule guards command bodies; a probe times the real world
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bmt_lib::recording::capture::{
    AudioFormat, AudioRequest, CaptureEvent, MuxMessage, MuxSink, Quality, StartRequest,
    VideoFormat, output_size, platform_recorder,
};
use bmt_lib::recording::media::{self, FragmentWriter};
use bmt_lib::recording::mixer::Mixer;
use bmt_lib::recording::pipeline::AudioPipeline;

#[derive(Default, Debug)]
struct Tally {
    video_bytes: u64,
    audio_bytes: u64,
    frames: u64,
    keyframes: u64,
    audio_frames: u64,
    first_video_us: Option<i64>,
    last_video_us: i64,
    last_keyframe_us: Option<i64>,
    max_keyframe_gap_us: i64,
    size: Option<(u32, u32)>,
}

/// Feeds the mux messages to a `FragmentWriter`. The file needs both formats
/// to be created, so packets that come first wait.
struct FileOutput {
    path: PathBuf,
    video: Option<VideoFormat>,
    audio: Option<AudioFormat>,
    queued: Vec<MuxMessage>,
    writer: Option<FragmentWriter>,
}

impl FileOutput {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            video: None,
            audio: None,
            queued: Vec::new(),
            writer: None,
        }
    }

    fn handle(&mut self, message: MuxMessage) {
        if let Some(writer) = self.writer.as_mut() {
            Self::write(writer, message);
            return;
        }
        match message {
            MuxMessage::VideoFormat(format) => self.video = Some(format),
            MuxMessage::AudioFormat(format) => self.audio = Some(format),
            other => self.queued.push(other),
        }
        if let (Some(video), Some(audio)) = (&self.video, &self.audio) {
            let mut writer = FragmentWriter::create(&self.path, video, Some(audio))
                .expect("create the output file");
            for message in self.queued.drain(..) {
                Self::write(&mut writer, message);
            }
            self.writer = Some(writer);
        }
    }

    fn write(writer: &mut FragmentWriter, message: MuxMessage) {
        match message {
            MuxMessage::Video(packet) => writer.push_video(packet).expect("write video"),
            MuxMessage::Audio(packet) => writer.push_audio(packet).expect("write audio"),
            MuxMessage::VideoFormat(_) | MuxMessage::AudioFormat(_) => {}
        }
    }

    /// Closes the file, reads it back and prints what it holds.
    fn finish(self) {
        let Some(writer) = self.writer else {
            println!("out: no packets arrived, nothing written");
            return;
        };
        writer.finish().expect("finish the output file");
        report(&self.path);
    }
}

fn report(path: &Path) {
    let movie = media::read(path).expect("read the output file back");
    let audio = movie.audio.as_ref().map_or(0, |a| a.samples.len());
    let keyframes = movie.video.samples.iter().filter(|s| s.sync).count();
    println!(
        "out: {} {}x{} {:.1} s, {} video samples ({keyframes} keyframes), {audio} audio samples",
        path.display(),
        movie.width,
        movie.height,
        media::duration_ms(&movie) as f64 / 1000.0,
        movie.video.samples.len(),
    );
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let title = arg(&args, "--window").expect("--window <title>");
    let quality = match arg(&args, "--quality").as_deref() {
        Some("720") => Quality::P720At30,
        Some("native") => Quality::NativeAt60,
        _ => Quality::P1080At60,
    };
    let seconds: u64 = arg(&args, "--seconds").map_or(60, |s| s.parse().expect("--seconds"));
    let audio = args.iter().any(|a| a == "--audio");
    let mic = args.iter().any(|a| a == "--mic");
    let output = arg(&args, "--out").map(|path| FileOutput::new(PathBuf::from(path)));

    let recorder = platform_recorder();
    println!("capabilities: {:?}", recorder.capabilities());
    let window = recorder
        .find_window(&title)
        .expect("find_window")
        .unwrap_or_else(|| panic!("no window titled {title:?}"));
    println!("window: {window:?}");

    let (tx, rx) = mpsc::channel();
    let sink = MuxSink::new(tx);
    let tally = Arc::new(Mutex::new(Tally::default()));
    let counting = tally.clone();
    let consumer = std::thread::spawn(move || {
        let mut output = output;
        for message in rx {
            let mut t = counting.lock().unwrap();
            match message {
                MuxMessage::VideoFormat(ref format) => t.size = Some((format.width, format.height)),
                MuxMessage::Video(ref packet) => {
                    t.video_bytes += packet.data.len() as u64;
                    t.frames += 1;
                    t.first_video_us.get_or_insert(packet.pts_us);
                    t.last_video_us = packet.pts_us;
                    if packet.keyframe {
                        t.keyframes += 1;
                        if let Some(last) = t.last_keyframe_us {
                            t.max_keyframe_gap_us = t.max_keyframe_gap_us.max(packet.pts_us - last);
                        }
                        t.last_keyframe_us = Some(packet.pts_us);
                    }
                }
                MuxMessage::AudioFormat(_) => {}
                MuxMessage::Audio(ref packet) => {
                    t.audio_bytes += packet.data.len() as u64;
                    t.audio_frames += 1;
                }
            }
            drop(t);
            if let Some(output) = output.as_mut() {
                output.handle(message);
            }
        }
        if let Some(output) = output {
            output.finish();
        }
    });

    let t0 = Instant::now();
    let mut mixer = Mixer::new();
    let request_audio = AudioRequest {
        desktop: audio.then(|| (None, mixer.input(1.0))),
        mic: mic.then(|| (None, mixer.input(1.0))),
    };
    let mut pipeline = AudioPipeline::start(
        mixer,
        recorder.new_aac_encoder().expect("new_aac_encoder"),
        sink.clone(),
        t0,
    );
    let cpu_start = cpu_time();
    let started = Instant::now();
    let mut capture = recorder
        .start(StartRequest {
            size: output_size((window.width, window.height), quality),
            window,
            quality,
            t0,
            sink: sink.clone(),
            audio: request_audio,
            on_event: Arc::new(|event: CaptureEvent| println!("event: {event:?}")),
        })
        .expect("start");
    std::thread::sleep(Duration::from_secs(seconds));
    capture.stop().expect("stop");
    pipeline.stop();
    let wall = started.elapsed();
    let cpu = cpu_time().saturating_sub(cpu_start);
    drop(capture);
    drop(pipeline);
    drop(sink);
    consumer.join().unwrap();

    let t = tally.lock().unwrap();
    let span_s = (t.last_video_us - t.first_video_us.unwrap_or(0)) as f64 / 1e6;
    let minutes = wall.as_secs_f64() / 60.0;
    let total = (t.video_bytes + t.audio_bytes) as f64;
    println!("quality: {quality:?} output: {:?}", t.size);
    println!(
        "frames: {} over {span_s:.1} s = {:.1} fps; keyframes {} (max gap {:.2} s); audio frames {}",
        t.frames,
        t.frames as f64 / span_s.max(0.001),
        t.keyframes,
        t.max_keyframe_gap_us as f64 / 1e6,
        t.audio_frames
    );
    println!(
        "bytes: video {} audio {} -> {:.1} MB/min ({:.2} Mbit/s)",
        t.video_bytes,
        t.audio_bytes,
        total / 1e6 / minutes,
        total * 8.0 / 1e6 / wall.as_secs_f64()
    );
    println!(
        "process cpu: {:.2} s over {:.1} s wall = {:.1}% of one core",
        cpu.as_secs_f64(),
        wall.as_secs_f64(),
        cpu.as_secs_f64() / wall.as_secs_f64() * 100.0
    );
}

/// This process's user plus system CPU time.
#[cfg(unix)]
fn cpu_time() -> Duration {
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    // [[dd-]hh:]mm:ss.cc
    let text = String::from_utf8_lossy(&out.stdout);
    let seconds = text.trim().split([':', '-']).fold(0.0, |acc, part| {
        acc * 60.0 + part.parse::<f64>().unwrap_or(0.0)
    });
    Duration::from_secs_f64(seconds)
}

#[cfg(windows)]
fn cpu_time() -> Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the pseudo-handle is always valid and the four out-pointers are live locals
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}
