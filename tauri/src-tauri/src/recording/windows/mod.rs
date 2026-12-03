//! Windows capture. Video: Windows.Graphics.Capture of the one window, scaled
//! on the GPU and encoded by the hardware H.264 Media Foundation transform.
//! Audio: WASAPI process loopback for the game's and Discord's process trees,
//! WASAPI capture for the microphone, and Media Foundation's AAC encoder for
//! the mix. Nothing here reads the game's memory.

mod aac;
mod audio;
mod clock;
mod com;
mod h264;
pub mod keys;
mod system;
mod video;

use std::sync::Arc;

use crate::recording::capture::{
    AacEncoder, ActiveCapture, AudioDevice, Capabilities, CaptureError, PermissionState, Recorder,
    StartRequest, WindowInfo,
};

pub fn recorder() -> Arc<dyn Recorder> {
    Arc::new(WindowsRecorder)
}

struct WindowsRecorder;

impl Recorder for WindowsRecorder {
    fn find_window(&self, title: &str) -> Result<Option<WindowInfo>, CaptureError> {
        system::find_window(title)
    }

    fn start(&self, request: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError> {
        let video = video::Video::start(
            &request.window,
            request.quality,
            request.size,
            request.t0,
            request.sink,
            request.on_event.clone(),
        )?;
        let audio = audio::AudioSources::start(request.audio, &request.on_event);
        Ok(Box::new(WindowsCapture { video, audio }))
    }

    fn new_aac_encoder(&self) -> Result<Box<dyn AacEncoder>, CaptureError> {
        Ok(Box::new(aac::MfAac::new()?))
    }

    fn capabilities(&self) -> Capabilities {
        system::capabilities()
    }

    /// Windows asks nothing before a window is captured.
    fn request_screen_permission(&self) -> PermissionState {
        PermissionState::NotNeeded
    }

    /// Windows has no prompt for a desktop app: the answer is the switch's
    /// state in Settings.
    fn request_microphone_permission(&self) -> PermissionState {
        system::microphone_state()
    }

    fn mic_devices(&self) -> Vec<AudioDevice> {
        system::mic_devices()
    }

    fn output_devices(&self) -> Vec<AudioDevice> {
        system::output_devices()
    }
}

struct WindowsCapture {
    video: video::Video,
    audio: audio::AudioSources,
}

impl ActiveCapture for WindowsCapture {
    fn stop(&mut self) -> Result<(), CaptureError> {
        self.audio.stop();
        self.video.stop();
        Ok(())
    }
}

impl Drop for WindowsCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
