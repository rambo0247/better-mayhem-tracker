//! The two audio sources, each a WASAPI capture stream on its own thread
//! delivering f32 stereo 48 kHz (the audio engine converts): desktop audio
//! through loopback of an output device, which hears everything played on
//! it, and the microphone through a capture endpoint.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use ::windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE};
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, EDataFlow, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use ::windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use ::windows::core::HSTRING;

use super::com::ensure_mta;
use crate::recording::capture::{AudioInput, AudioRequest, CHANNELS, CaptureEvent, SAMPLE_RATE};

/// The shared-mode buffer: room for a thread that wakes late.
const BUFFER_100NS: i64 = 1_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

type OnEvent = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

pub struct AudioSources {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioSources {
    pub fn start(request: AudioRequest, on_event: &OnEvent) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let mut spawn =
            |name: &str, body: Box<dyn FnOnce() + Send>| match std::thread::Builder::new()
                .name(name.into())
                .spawn(body)
            {
                Ok(thread) => threads.push(thread),
                Err(e) => on_event(CaptureEvent::SourceLost(format!("{name}: {e}"))),
            };
        if let Some((device, input)) = request.desktop {
            let (stop, on_event) = (stop.clone(), on_event.clone());
            spawn(
                "bmt-audio-desktop",
                Box::new(move || {
                    ensure_mta();
                    let result = Stream::desktop(device.as_deref())
                        .and_then(|stream| stream.run("desktop", &input, &stop));
                    if let Err(e) = result {
                        on_event(CaptureEvent::SourceLost(format!("Desktop audio: {e}")));
                    }
                }),
            );
        }
        if let Some((device, input)) = request.mic {
            let (stop, on_event) = (stop.clone(), on_event.clone());
            spawn(
                "bmt-audio-mic",
                Box::new(move || {
                    ensure_mta();
                    let result = Stream::microphone(device.as_deref())
                        .and_then(|stream| stream.run("microphone", &input, &stop));
                    if let Err(e) = result {
                        let reason = if e.code() == E_ACCESSDENIED {
                            "Windows privacy settings block desktop apps from the microphone"
                                .to_string()
                        } else {
                            e.to_string()
                        };
                        on_event(CaptureEvent::SourceLost(format!("Microphone: {reason}")));
                    }
                }),
            );
        }
        Self { stop, threads }
    }

    /// Stops every source and waits for its thread. Safe to call twice.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            thread.join().ok();
        }
    }
}

fn float_stereo() -> WAVEFORMATEX {
    let block = CHANNELS * 4;
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// An audio client on the device `id`, or on the default device of `flow`.
fn endpoint(flow: EDataFlow, id: Option<&str>) -> ::windows::core::Result<IAudioClient> {
    // SAFETY: COM is initialized on this thread; the id outlives the call
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = match id {
            Some(id) => enumerator.GetDevice(&HSTRING::from(id))?,
            None => enumerator.GetDefaultAudioEndpoint(flow, eConsole)?,
        };
        device.Activate(CLSCTX_ALL, None)
    }
}

#[derive(Default)]
struct Heard {
    frames: u64,
    loud_frames: u64,
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: HANDLE,
}

impl Stream {
    /// Loopback of an output device, the default one when none is named:
    /// everything played on it, the game and voice chat alike.
    fn desktop(device: Option<&str>) -> ::windows::core::Result<Self> {
        Self::open(
            endpoint(eRender, device)?,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            true,
        )
    }

    fn microphone(device: Option<&str>) -> ::windows::core::Result<Self> {
        Self::open(endpoint(eCapture, device)?, 0, true)
    }

    fn open(client: IAudioClient, flags: u32, convert: bool) -> ::windows::core::Result<Self> {
        let format = float_stereo();
        let mut flags = flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        if convert {
            flags |= AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        }
        // SAFETY: the format outlives the call; the event is closed on drop
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_100NS,
                0,
                &format,
                None,
            )?;
            let ready = CreateEventW(None, false, false, None)?;
            let stream = Self {
                capture: client.GetService()?,
                client,
                ready,
            };
            stream.client.SetEventHandle(stream.ready)?;
            stream.client.Start()?;
            Ok(stream)
        }
    }

    /// Pushes every packet into `input` until `stop`, or an error (a device
    /// unplugged).
    fn run(
        &self,
        label: &str,
        input: &AudioInput,
        stop: &AtomicBool,
    ) -> ::windows::core::Result<()> {
        let mut heard = Heard::default();
        let result = self.pump(label, input, stop, &mut heard);
        let seconds = |frames: u64| frames as f64 / f64::from(SAMPLE_RATE);
        crate::log::info(format!(
            "recording: {label} audio: {:.1} s captured, {:.1} s of it not silent",
            seconds(heard.frames),
            seconds(heard.loud_frames)
        ));
        result
    }

    fn pump(
        &self,
        label: &str,
        input: &AudioInput,
        stop: &AtomicBool,
        heard: &mut Heard,
    ) -> ::windows::core::Result<()> {
        let channels = usize::from(CHANNELS);
        let mut samples = Vec::new();
        while !stop.load(Ordering::SeqCst) {
            // SAFETY: the event is open; a timeout just loops
            unsafe { WaitForSingleObject(self.ready, 100) };
            loop {
                // SAFETY: each GetBuffer is paired with its ReleaseBuffer, and
                // the data is copied out before the release
                unsafe {
                    if self.capture.GetNextPacketSize()? == 0 {
                        break;
                    }
                    let mut data = std::ptr::null_mut();
                    let mut frames = 0;
                    let mut flags = 0;
                    self.capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let count = frames as usize * channels;
                    samples.clear();
                    if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                        samples.resize(count, 0.0);
                    } else {
                        samples.extend_from_slice(std::slice::from_raw_parts(
                            data.cast::<f32>(),
                            count,
                        ));
                    }
                    self.capture.ReleaseBuffer(frames)?;
                }
                heard.frames += (samples.len() / channels) as u64;
                if samples.iter().any(|s| *s != 0.0) {
                    if heard.loud_frames == 0 {
                        crate::log::info(format!("recording: {label} audio is arriving"));
                    }
                    heard.loud_frames += (samples.len() / channels) as u64;
                }
                input.push(&samples);
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stops the stream this struct started and closes its event once
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.ready);
        }
    }
}
