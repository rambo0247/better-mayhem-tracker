//! One recording: the game window's stream into the H.264 encoder, the game's
//! and Discord's audio streams, the microphone, and a thread that watches the
//! window and Discord.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_foundation::CFString;
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::NSArray;
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCShareableContent, SCStreamConfiguration,
    SCStreamOutputType,
};

use super::audio::{self, Mic};
use super::stream::{Callbacks, Stream, shareable_content};
use super::video::{VideoEncoder, attachments};
use super::windows;
use crate::recording::capture::{
    ActiveCapture, AudioInput, CHANNELS, CaptureError, CaptureEvent, SAMPLE_RATE, StartRequest,
    output_size,
};

const DISCORD_BUNDLE_PREFIX: &str = "com.hnc.Discord";
const WATCH_EVERY: Duration = Duration::from_secs(1);
const DISCORD_EVERY: u32 = 5;
/// SCFrameStatusComplete: a frame with new content
const FRAME_COMPLETE: i64 = 0;

/// Host time (what ScreenCaptureKit stamps buffers with) mapped to
/// microseconds since the capture's `t0`. `Instant` is the same clock on
/// macOS but doesn't expose its value, so one reading of each pins the offset.
#[derive(Clone, Copy)]
struct Clock {
    host_ns: i128,
    since_t0_us: i64,
}

impl Clock {
    fn new(t0: Instant) -> Self {
        let instant = Instant::now();
        // SAFETY: reads the host clock
        let now = unsafe { CMClock::host_time_clock().time() };
        Self {
            host_ns: nanos(now),
            since_t0_us: instant.saturating_duration_since(t0).as_micros() as i64,
        }
    }

    fn us(&self, host_time: CMTime) -> i64 {
        ((nanos(host_time) - self.host_ns) / 1000) as i64 + self.since_t0_us
    }
}

fn nanos(time: CMTime) -> i128 {
    i128::from(time.value) * 1_000_000_000 / i128::from(time.timescale.max(1))
}

type OnEvent = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

struct Shared {
    on_event: OnEvent,
    stopping: AtomicBool,
    closed: AtomicBool,
    /// Screen buffers ScreenCaptureKit delivered, and those encoded: the
    /// line the log keeps for each capture
    buffers: AtomicU64,
    encoded: AtomicU64,
}

impl Shared {
    fn window_closed(&self) {
        if !self.stopping.load(Ordering::SeqCst) && !self.closed.swap(true, Ordering::SeqCst) {
            (self.on_event)(CaptureEvent::WindowClosed);
        }
    }
}

struct Watch {
    stop: Sender<()>,
    thread: JoinHandle<()>,
}

pub struct Capture {
    shared: Arc<Shared>,
    encoder: Arc<Mutex<VideoEncoder>>,
    window: Option<Stream>,
    game_audio: Option<Stream>,
    watch: Option<Watch>,
    stopped: bool,
}

fn config() -> Retained<SCStreamConfiguration> {
    // SAFETY: a plain configuration object
    unsafe { SCStreamConfiguration::new() }
}

fn frame_interval(fps: u32) -> CMTime {
    CMTime {
        value: 1,
        timescale: fps as i32,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// Whether the buffer carries a frame to encode: anything but one marked as
/// an idle or blank repeat. A status that can't be read counts as new.
fn is_new_frame(sample: &CMSampleBuffer) -> bool {
    attachments(sample)
        .and_then(|a| a.get(&CFString::from_static_str("SCStreamFrameInfoStatus")))
        .and_then(|s| {
            s.downcast_ref::<objc2_core_foundation::CFNumber>()?
                .as_i64()
        })
        .is_none_or(|status| status == FRAME_COMPLETE)
}

/// A stream of only `apps`' audio, with the smallest video SCK allows.
fn start_app_audio(
    content: &SCShareableContent,
    apps: &[Retained<SCRunningApplication>],
    input: AudioInput,
    label: &'static str,
    on_event: OnEvent,
    on_stop: Box<dyn Fn(String) + Send + Sync>,
) -> Result<Stream, CaptureError> {
    // SAFETY: plain reads of the shareable content
    let display = unsafe {
        content
            .displays()
            .firstObject_unchecked()
            .map(Retained::from)
    }
    .ok_or_else(|| CaptureError("No display to attach audio capture to".into()))?;
    let apps = NSArray::from_retained_slice(apps);
    // SAFETY: the filter and configuration are built as ScreenCaptureKit documents
    let (filter, config) = unsafe {
        let filter = SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            &display,
            &apps,
            &NSArray::new(),
        );
        let config = config();
        config.setWidth(16);
        config.setHeight(16);
        config.setMinimumFrameInterval(frame_interval(1));
        config.setCapturesAudio(true);
        config.setExcludesCurrentProcessAudio(true);
        config.setSampleRate(SAMPLE_RATE as isize);
        config.setChannelCount(CHANNELS as isize);
        (filter, config)
    };
    let scratch = Mutex::new(Vec::new());
    let reported = AtomicBool::new(false);
    let callbacks = Callbacks {
        on_buffer: Box::new(move |sample, kind| {
            if kind != SCStreamOutputType::Audio {
                return;
            }
            if let Err(why) = audio::push_sample(&input, &scratch, sample)
                && !reported.swap(true, Ordering::SeqCst)
            {
                on_event(CaptureEvent::SourceLost(format!("{label}: {why}")));
            }
        }),
        on_stop,
    };
    Stream::start(
        &filter,
        &config,
        &[SCStreamOutputType::Screen, SCStreamOutputType::Audio],
        callbacks,
    )
}

/// Keeps Discord's audio attached while it runs, across restarts.
struct Discord {
    input: AudioInput,
    on_event: OnEvent,
    attached: Option<(Vec<i32>, Stream, Arc<AtomicBool>)>,
}

impl Discord {
    fn refresh(&mut self) {
        let Ok(content) = shareable_content() else {
            return;
        };
        // SAFETY: plain reads of the shareable content
        let apps: Vec<Retained<SCRunningApplication>> = unsafe { content.applications() }
            .iter()
            .filter(|app| {
                unsafe { app.bundleIdentifier() }
                    .to_string()
                    .starts_with(DISCORD_BUNDLE_PREFIX)
            })
            .collect();
        // SAFETY: as above
        let mut pids: Vec<i32> = apps.iter().map(|app| unsafe { app.processID() }).collect();
        pids.sort_unstable();
        if let Some((current, _, alive)) = &self.attached
            && *current == pids
            && alive.load(Ordering::SeqCst)
        {
            return;
        }
        self.detach();
        if pids.is_empty() {
            return;
        }
        let alive = Arc::new(AtomicBool::new(true));
        let ended = alive.clone();
        let stream = start_app_audio(
            &content,
            &apps,
            self.input.clone(),
            "Discord audio",
            self.on_event.clone(),
            Box::new(move |_| ended.store(false, Ordering::SeqCst)),
        );
        if let Ok(stream) = stream {
            self.attached = Some((pids, stream, alive));
        }
    }

    fn detach(&mut self) {
        if let Some((_, stream, _)) = self.attached.take() {
            stream.stop();
        }
    }
}

/// Watches the window and the microphone every second and Discord every five,
/// until told to stop, then lets go of what it owns.
fn watch(
    shared: Arc<Shared>,
    window_id: u32,
    mic: Option<Mic>,
    mut discord: Option<Discord>,
    stop: mpsc::Receiver<()>,
) {
    let mut mic_lost = false;
    if let Some(discord) = &mut discord {
        discord.refresh();
    }
    let mut tick = 0u32;
    while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(WATCH_EVERY) {
        tick += 1;
        if !windows::exists(window_id) {
            shared.window_closed();
        }
        if let Some(mic) = &mic
            && !mic_lost
            && !mic.is_connected()
        {
            mic_lost = true;
            (shared.on_event)(CaptureEvent::SourceLost("microphone: unplugged".into()));
        }
        if tick.is_multiple_of(DISCORD_EVERY)
            && let Some(discord) = &mut discord
        {
            discord.refresh();
        }
    }
    if let Some(mic) = &mic {
        mic.stop();
    }
    if let Some(discord) = &mut discord {
        discord.detach();
    }
}

pub fn start(request: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError> {
    let StartRequest {
        window,
        quality,
        t0,
        sink,
        audio,
        on_event,
    } = request;
    let content = shareable_content()?;
    let window_id = window.id as u32;
    // SAFETY: plain reads of the shareable content
    let target = unsafe { content.windows() }
        .iter()
        .find(|w| unsafe { w.windowID() } == window_id)
        .ok_or_else(|| CaptureError("The game window is gone".into()))?;

    let (width, height) = output_size((window.width, window.height), quality);
    let encoder = Arc::new(Mutex::new(VideoEncoder::new(
        width,
        height,
        quality.fps(),
        quality.bitrate(width, height),
        sink,
    )?));
    let shared = Arc::new(Shared {
        on_event,
        stopping: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        buffers: AtomicU64::new(0),
        encoded: AtomicU64::new(0),
    });

    // The game window alone, never the display it is on
    // SAFETY: the filter and configuration are built as ScreenCaptureKit documents
    let (filter, config) = unsafe {
        let filter =
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &target);
        let config = config();
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        config.setScalesToFit(true);
        config.setMinimumFrameInterval(frame_interval(quality.fps()));
        // 4:2:0 biplanar, the format the hardware encoder reads without converting
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setShowsCursor(true);
        config.setCapturesAudio(false);
        (filter, config)
    };
    let clock = Clock::new(t0);
    let frames = encoder.clone();
    let failed = AtomicBool::new(false);
    let events = shared.clone();
    let ended = shared.clone();
    let callbacks = Callbacks {
        on_buffer: Box::new(move |sample, kind| {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            events.buffers.fetch_add(1, Ordering::Relaxed);
            if !is_new_frame(sample) {
                return;
            }
            // SAFETY: plain reads on a sample buffer the callback owns
            let (image, stamp) =
                unsafe { (sample.image_buffer(), sample.presentation_time_stamp()) };
            let Some(image) = image else {
                return;
            };
            let result = frames
                .lock()
                .map_err(|_| CaptureError("the video encoder stopped".into()))
                .and_then(|mut encoder| encoder.encode(&image, clock.us(stamp)));
            match result {
                Ok(()) => {
                    events.encoded.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) => {
                    if !failed.swap(true, Ordering::SeqCst) {
                        (events.on_event)(CaptureEvent::Failed(error.0));
                    }
                }
            }
        }),
        on_stop: Box::new(move |message| {
            if ended.stopping.load(Ordering::SeqCst) {
                return;
            }
            // A closing window takes a moment to leave the list
            let gone = (0..4).any(|_| {
                let gone = !windows::exists(window_id);
                if !gone {
                    std::thread::sleep(Duration::from_millis(250));
                }
                gone
            });
            if gone {
                ended.window_closed();
            } else {
                (ended.on_event)(CaptureEvent::Failed(message));
            }
        }),
    };
    let window_stream = Stream::start(&filter, &config, &[SCStreamOutputType::Screen], callbacks)?;

    // The game's audio: the app that owns the window
    let game_audio = audio.game.and_then(|input| {
        // SAFETY: plain reads of the shareable content
        let app = unsafe { content.applications() }
            .iter()
            .find(|a| unsafe { a.processID() } == window.pid as i32);
        let lost =
            |why: String| (shared.on_event)(CaptureEvent::SourceLost(format!("game audio: {why}")));
        let Some(app) = app else {
            lost("the game's app was not found".into());
            return None;
        };
        let stopped = shared.clone();
        start_app_audio(
            &content,
            &[app],
            input,
            "game audio",
            shared.on_event.clone(),
            Box::new(move |why| {
                if !stopped.stopping.load(Ordering::SeqCst) {
                    (stopped.on_event)(CaptureEvent::SourceLost(format!("game audio: {why}")));
                }
            }),
        )
        .map_err(|e| lost(e.0))
        .ok()
    });

    let mic = audio.mic.and_then(|(device, input)| {
        let events = shared.on_event.clone();
        let sink = shared.on_event.clone();
        if !super::mic_usage_declared() {
            sink(CaptureEvent::SourceLost(
                "microphone: this build can't use the microphone".into(),
            ));
            return None;
        }
        Mic::start(device.as_deref(), input, Box::new(move |e| events(e)))
            .map_err(|e| sink(CaptureEvent::SourceLost(format!("microphone: {}", e.0))))
            .ok()
    });
    let discord = audio.discord.map(|input| Discord {
        input,
        on_event: shared.on_event.clone(),
        attached: None,
    });

    let (stop, stopped) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("bmt-capture-watch".into())
        .spawn({
            let shared = shared.clone();
            move || watch(shared, window_id, mic, discord, stopped)
        })
        .map_err(|e| CaptureError(format!("Could not start the capture watcher: {e}")))?;

    Ok(Box::new(Capture {
        shared,
        encoder,
        window: Some(window_stream),
        game_audio,
        watch: Some(Watch { stop, thread }),
        stopped: false,
    }))
}

impl ActiveCapture for Capture {
    fn stop(&mut self) -> Result<(), CaptureError> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        self.shared.stopping.store(true, Ordering::SeqCst);
        if let Some(watch) = self.watch.take() {
            let _ = watch.stop.send(());
            let _ = watch.thread.join();
        }
        if let Some(stream) = self.game_audio.take() {
            stream.stop();
        }
        if let Some(stream) = self.window.take() {
            stream.stop();
        }
        crate::log::info(format!(
            "Capture stopped: {} screen buffers, {} frames encoded",
            self.shared.buffers.load(Ordering::Relaxed),
            self.shared.encoded.load(Ordering::Relaxed)
        ));
        self.encoder
            .lock()
            .map_err(|_| CaptureError("the video encoder stopped".into()))?
            .finish()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(ns: i64) -> CMTime {
        CMTime {
            value: ns,
            timescale: 1_000_000_000,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        }
    }

    #[test]
    fn host_time_maps_to_microseconds_since_t0() {
        let clock = Clock {
            host_ns: 5_000_000_000,
            since_t0_us: 250,
        };
        assert_eq!(clock.us(host(5_000_000_000)), 250);
        assert_eq!(clock.us(host(6_500_000_000)), 1_500_250);
        // A frame stamped before the reading lands before it
        assert_eq!(clock.us(host(4_999_000_000)), -750);
    }

    /// `Instant` and the host clock are one clock, so a host time read later
    /// converts to what `t0.elapsed()` says.
    #[test]
    fn the_host_clock_agrees_with_instant() {
        let t0 = Instant::now();
        std::thread::sleep(Duration::from_millis(30));
        let clock = Clock::new(t0);
        std::thread::sleep(Duration::from_millis(200));
        // SAFETY: reads the host clock
        let now = unsafe { CMClock::host_time_clock().time() };
        let elapsed = t0.elapsed().as_micros() as i64;
        let mapped = clock.us(now);
        assert!(
            (mapped - elapsed).abs() < 3_000,
            "host {mapped} us, instant {elapsed} us"
        );
    }
}
