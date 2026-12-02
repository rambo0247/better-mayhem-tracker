//! The seam between the shared recording code and each platform's capture.
//! Platform code captures and encodes; everything it hands over goes through
//! [`MuxSink`] (encoded video) and [`AudioInput`] (PCM into the shared mixer).

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::permissions::Grant;

pub const GAME_WINDOW_TITLE: &str = "League of Legends (TM) Client";

/// Output sample rate and channel count every audio source delivers.
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    P720At30,
    P1080At60,
    NativeAt60,
}

impl Quality {
    /// The output height cap, or none for the window's own size.
    pub fn max_height(self) -> Option<u32> {
        match self {
            Self::P720At30 => Some(720),
            Self::P1080At60 => Some(1080),
            Self::NativeAt60 => None,
        }
    }

    pub fn fps(self) -> u32 {
        match self {
            Self::P720At30 => 30,
            Self::P1080At60 | Self::NativeAt60 => 60,
        }
    }

    /// Average H.264 bit rate in bits per second: about 0.1 bits per pixel per
    /// frame, between 4 and 40 Mbit/s.
    pub fn bitrate(self, width: u32, height: u32) -> u32 {
        let bits = f64::from(width) * f64::from(height) * f64::from(self.fps()) * 0.1;
        bits.clamp(4_000_000.0, 40_000_000.0) as u32
    }
}

/// The output size for a window of `window` pixels: scaled down (never up) to
/// the quality's height cap, aspect kept, both sides even.
pub fn output_size(window: (u32, u32), quality: Quality) -> (u32, u32) {
    let (w, h) = (window.0.max(2), window.1.max(2));
    let (w, h) = match quality.max_height() {
        Some(cap) if h > cap => {
            let scaled = (f64::from(w) * f64::from(cap) / f64::from(h)).round() as u32;
            (scaled, cap)
        }
        _ => (w, h),
    };
    (w & !1, h & !1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// CGWindowID on macOS, the HWND on Windows.
    pub id: i64,
    pub pid: u32,
    /// Content size in pixels, not points.
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    /// An AVCDecoderConfigurationRecord: the avcC box's payload.
    pub avcc: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    /// The AudioSpecificConfig, `0x11 0x90` for AAC-LC at 48 kHz stereo.
    pub asc: Vec<u8>,
}

/// One encoded unit. Video: an access unit as 4-byte length-prefixed NAL
/// units, parameter sets out of band. Audio: one raw AAC frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// Microseconds since the capture's `t0`.
    pub pts_us: i64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// What the mux thread receives, in arrival order.
#[derive(Debug)]
pub enum MuxMessage {
    VideoFormat(VideoFormat),
    Video(Packet),
    AudioFormat(AudioFormat),
    Audio(Packet),
}

/// Where encoded output goes. Never blocks: an unbounded channel to the mux
/// thread, which outlives every sender.
#[derive(Clone)]
pub struct MuxSink(Sender<MuxMessage>);

impl MuxSink {
    pub fn new(sender: Sender<MuxMessage>) -> Self {
        Self(sender)
    }

    pub fn video_format(&self, format: VideoFormat) {
        let _ = self.0.send(MuxMessage::VideoFormat(format));
    }

    pub fn video(&self, packet: Packet) {
        let _ = self.0.send(MuxMessage::Video(packet));
    }

    pub fn audio_format(&self, format: AudioFormat) {
        let _ = self.0.send(MuxMessage::AudioFormat(format));
    }

    pub fn audio(&self, packet: Packet) {
        let _ = self.0.send(MuxMessage::Audio(packet));
    }
}

/// One audio source's way into the mixer: f32 interleaved stereo at 48 kHz.
#[derive(Clone)]
pub struct AudioInput(pub(crate) Arc<Mutex<super::mixer::Fifo>>);

impl AudioInput {
    pub fn push(&self, samples: &[f32]) {
        self.0.lock().expect("audio fifo").push(samples);
    }
}

/// The platform's AAC-LC encoder, 48 kHz stereo. The mixer thread owns it.
pub trait AacEncoder: Send {
    fn format(&self) -> AudioFormat;
    /// `pcm` is interleaved f32 stereo of any length. Returns the raw AAC
    /// frames (1024 samples each) completed so far, in order.
    fn encode(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, CaptureError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
    /// Granted in System Settings, but this process started before the grant
    NeedsRestart,
    /// Granted once, and gone since: an update re-signed the app
    Lost,
    NotNeeded,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub screen: PermissionState,
    pub microphone: PermissionState,
    /// Hearing the bookmark key inside a fullscreen game: Input Monitoring
    /// on macOS, nothing to grant on Windows
    pub keyboard: PermissionState,
    /// Desktop audio: everything the computer plays
    pub desktop_audio: bool,
    pub desktop_audio_reason: Option<String>,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub struct AudioRequest {
    /// Everything the computer plays, from the output device id in
    /// [`Recorder::output_devices`], none for the default. macOS has no device
    /// to pick: it hears the whole system mix.
    pub desktop: Option<(Option<String>, AudioInput)>,
    /// The device id from [`Recorder::mic_devices`], none for the default.
    pub mic: Option<(Option<String>, AudioInput)>,
}

pub struct StartRequest {
    pub window: WindowInfo,
    pub quality: crate::recording::capture::Quality,
    /// The encoded size, fixed for the whole game: a window that comes back
    /// mid-game at another size is scaled to it, so the file keeps one format.
    pub size: (u32, u32),
    pub t0: Instant,
    pub sink: MuxSink,
    pub audio: AudioRequest,
    /// Called from any thread.
    pub on_event: Arc<dyn Fn(CaptureEvent) + Send + Sync>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    /// The window went away: the game closed, or replaced its window
    WindowClosed,
    /// A source failed and capture goes on without it (a mic unplugged)
    SourceLost(String),
    /// Capture cannot go on
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureError(pub String);

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub trait ActiveCapture: Send {
    /// Stops every source, drains the encoders into the sink, and releases
    /// the OS objects. Safe to call twice.
    fn stop(&mut self) -> Result<(), CaptureError>;
}

pub trait Recorder: Send + Sync {
    /// The open window whose title is `title` ([`GAME_WINDOW_TITLE`] for the
    /// game; the capture probe passes others). Called about once a second
    /// while waiting, so it must be cheap.
    fn find_window(&self, title: &str) -> Result<Option<WindowInfo>, CaptureError>;
    fn start(&self, request: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError>;
    fn new_aac_encoder(&self) -> Result<Box<dyn AacEncoder>, CaptureError>;
    fn capabilities(&self) -> Capabilities;
    /// Shows the OS prompt where there is one, and answers the state after.
    fn request_screen_permission(&self) -> PermissionState;
    fn request_microphone_permission(&self) -> PermissionState;
    fn request_keyboard_permission(&self) -> PermissionState {
        self.capabilities().keyboard
    }
    /// Clears the OS's stored answer for `grant`, so the next ask prompts
    /// afresh. Only macOS keeps one per app.
    fn forget_grant(&self, _grant: Grant) {}
    fn mic_devices(&self) -> Vec<AudioDevice>;
    /// Output devices desktop audio can be taken from; none where the
    /// platform only offers the system mix.
    fn output_devices(&self) -> Vec<AudioDevice> {
        Vec::new()
    }
}

/// Where no platform capture exists.
struct Unsupported;

impl Recorder for Unsupported {
    fn find_window(&self, _: &str) -> Result<Option<WindowInfo>, CaptureError> {
        Ok(None)
    }
    fn start(&self, _: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError> {
        Err(CaptureError(
            "Recording isn't supported on this system".into(),
        ))
    }
    fn new_aac_encoder(&self) -> Result<Box<dyn AacEncoder>, CaptureError> {
        Err(CaptureError(
            "Recording isn't supported on this system".into(),
        ))
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            screen: PermissionState::Unsupported,
            microphone: PermissionState::Unsupported,
            keyboard: PermissionState::Unsupported,
            desktop_audio: false,
            desktop_audio_reason: None,
            supported: false,
            unsupported_reason: Some("Recording isn't supported on this system".into()),
        }
    }
    fn request_screen_permission(&self) -> PermissionState {
        PermissionState::Unsupported
    }
    fn request_microphone_permission(&self) -> PermissionState {
        PermissionState::Unsupported
    }
    fn mic_devices(&self) -> Vec<AudioDevice> {
        Vec::new()
    }
}

/// This platform's recorder, or one that says recording isn't supported.
pub fn platform_recorder() -> Arc<dyn Recorder> {
    #[cfg(target_os = "macos")]
    return super::macos::recorder();
    #[cfg(windows)]
    return super::windows::recorder();
    #[cfg(not(any(target_os = "macos", windows)))]
    Arc::new(Unsupported)
}

/// A recorder that never touches the OS, for golden replay.
pub fn unsupported_recorder() -> Arc<dyn Recorder> {
    Arc::new(Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_scales_down_to_the_cap_and_keeps_sides_even() {
        assert_eq!(output_size((2560, 1440), Quality::P1080At60), (1920, 1080));
        assert_eq!(output_size((1920, 1080), Quality::P720At30), (1280, 720));
        assert_eq!(output_size((1279, 721), Quality::NativeAt60), (1278, 720));
        // Never scaled up
        assert_eq!(output_size((1280, 720), Quality::P1080At60), (1280, 720));
        // 21:9 keeps its aspect
        assert_eq!(output_size((3440, 1440), Quality::P1080At60), (2580, 1080));
    }

    #[test]
    fn bitrate_is_clamped() {
        assert_eq!(Quality::P720At30.bitrate(2, 2), 4_000_000);
        assert_eq!(Quality::NativeAt60.bitrate(7680, 4320), 40_000_000);
        assert_eq!(Quality::P1080At60.bitrate(1920, 1080), 12_441_600);
    }
}
