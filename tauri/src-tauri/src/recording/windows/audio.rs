//! The three audio sources, each a WASAPI capture stream on its own thread
//! delivering f32 stereo 48 kHz (the audio engine converts): the game and
//! Discord through process loopback, which hears one process tree and never
//! the rest of the system, and the microphone through a capture endpoint.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ::windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, E_FAIL, HANDLE};
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, eCapture, eConsole,
};
use ::windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use ::windows::Win32::System::Com::{BLOB, CLSCTX_ALL, CoCreateInstance};
use ::windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use ::windows::Win32::System::Variant::VT_BLOB;
use ::windows::core::{HRESULT, HSTRING, Interface, Ref, implement};

use super::com::ensure_mta;
use super::system::{ProcessEntry, ProcessWatch, processes};
use crate::recording::capture::{AudioInput, AudioRequest, CHANNELS, CaptureEvent, SAMPLE_RATE};

/// Discord's three release channels, in the order one is picked.
pub const DISCORD_EXES: [&str; 3] = ["Discord.exe", "DiscordPTB.exe", "DiscordCanary.exe"];
/// How often a missing Discord is looked for, and a running one checked.
const DISCORD_POLL: Duration = Duration::from_secs(5);
/// The shared-mode buffer: room for a thread that wakes late.
const BUFFER_100NS: i64 = 1_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

type OnEvent = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

pub struct AudioSources {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioSources {
    pub fn start(game_pid: u32, request: AudioRequest, on_event: &OnEvent) -> Self {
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
        if let Some(input) = request.game {
            let (stop, on_event) = (stop.clone(), on_event.clone());
            spawn(
                "bmt-audio-game",
                Box::new(move || {
                    ensure_mta();
                    let result = Stream::process_loopback(game_pid)
                        .and_then(|stream| stream.run("game", &input, &stop, || true));
                    if let Err(e) = result {
                        on_event(CaptureEvent::SourceLost(format!("Game audio: {e}")));
                    }
                }),
            );
        }
        if let Some(input) = request.discord {
            let stop = stop.clone();
            spawn(
                "bmt-audio-discord",
                Box::new(move || {
                    ensure_mta();
                    follow_discord(&input, &stop);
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
                        .and_then(|stream| stream.run("microphone", &input, &stop, || true));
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

/// The root of each running Discord's process tree, preferred channel first.
/// Discord plays audio from a child process, which a tree loopback on the
/// root hears.
pub fn discord_roots(list: &[ProcessEntry]) -> Vec<u32> {
    let rank = |exe: &str| {
        DISCORD_EXES
            .iter()
            .position(|d| d.eq_ignore_ascii_case(exe))
    };
    let discord: HashSet<u32> = list
        .iter()
        .filter(|p| rank(&p.exe).is_some())
        .map(|p| p.pid)
        .collect();
    let mut roots: Vec<(usize, u32)> = list
        .iter()
        .filter(|p| !discord.contains(&p.parent))
        .filter_map(|p| Some((rank(&p.exe)?, p.pid)))
        .collect();
    roots.sort_unstable();
    roots.into_iter().map(|(_, pid)| pid).collect()
}

/// Hears one Discord at a time: two streams pushed into one input would
/// interleave rather than sum. When it quits, the next one found is heard.
fn follow_discord(input: &AudioInput, stop: &AtomicBool) {
    let mut failed = HashSet::new();
    while !stop.load(Ordering::SeqCst) {
        let root = discord_roots(&processes())
            .into_iter()
            .find(|pid| !failed.contains(pid));
        if let Some((pid, watch)) = root.and_then(|pid| Some((pid, ProcessWatch::open(pid)?))) {
            let result = Stream::process_loopback(pid)
                .and_then(|stream| stream.run("Discord", input, stop, || watch.running()));
            if let Err(e) = result {
                // Logged once per process, then left alone until it restarts
                crate::log::warn(format!("recording: Discord audio (pid {pid}): {e}"));
                failed.insert(pid);
            }
        }
        sleep_unless_stopped(stop, DISCORD_POLL);
    }
}

fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) {
    let until = Instant::now() + total;
    while !stop.load(Ordering::SeqCst) {
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            return;
        };
        std::thread::sleep(left.min(Duration::from_millis(100)));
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

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Mutex<Sender<()>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> ::windows::core::Result<()> {
        if let Ok(done) = self.0.lock() {
            let _ = done.send(());
        }
        Ok(())
    }
}

/// An audio client on the virtual loopback device for `pid` and its children.
fn activate_process_loopback(pid: u32) -> ::windows::core::Result<IAudioClient> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // The blob points at `params` on this stack, so the variant is never
    // cleared: PropVariantClear would free that pointer
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: writes the VT_BLOB arm of a zeroed variant
    unsafe {
        let inner = &mut variant.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw const params).cast_mut().cast(),
        };
    }
    let (done, finished) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(Mutex::new(done)).into();
    // SAFETY: `params` and the variant outlive the call, which copies them
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *variant),
            &handler,
        )?
    };
    finished.recv_timeout(Duration::from_secs(5)).map_err(|_| {
        ::windows::core::Error::new(E_FAIL, "process loopback activation timed out")
    })?;
    let mut result = HRESULT(0);
    let mut client = None;
    // SAFETY: the operation completed, so its result is ready
    unsafe { operation.GetActivateResult(&mut result, &mut client)? };
    result.ok()?;
    client
        .ok_or_else(|| ::windows::core::Error::new(E_FAIL, "no audio client"))?
        .cast()
}

/// What a stream delivered, for the log: whether a source was heard at all.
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
    fn process_loopback(pid: u32) -> ::windows::core::Result<Self> {
        let converting = Self::open(
            activate_process_loopback(pid)?,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            true,
        );
        // Process loopback converts to the format asked for on its own; an
        // older build that refuses the conversion flags may take it plain
        converting.or_else(|_| {
            Self::open(
                activate_process_loopback(pid)?,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                false,
            )
        })
    }

    fn microphone(device: Option<&str>) -> ::windows::core::Result<Self> {
        // SAFETY: COM is initialized on this thread; the id outlives the call
        let client: IAudioClient = unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = match device {
                Some(id) => enumerator.GetDevice(&HSTRING::from(id))?,
                None => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)?,
            };
            device.Activate(CLSCTX_ALL, None)?
        };
        Self::open(client, 0, true)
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

    /// Pushes every packet into `input` until `stop`, an error (a device
    /// unplugged), or `alive` answering false on one of its checks.
    fn run(
        &self,
        label: &str,
        input: &AudioInput,
        stop: &AtomicBool,
        alive: impl FnMut() -> bool,
    ) -> ::windows::core::Result<()> {
        let mut heard = Heard::default();
        let result = self.pump(label, input, stop, alive, &mut heard);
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
        mut alive: impl FnMut() -> bool,
        heard: &mut Heard,
    ) -> ::windows::core::Result<()> {
        let channels = usize::from(CHANNELS);
        let mut samples = Vec::new();
        let mut checked = Instant::now();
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
            if checked.elapsed() >= DISCORD_POLL {
                checked = Instant::now();
                if !alive() {
                    return Ok(());
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent: u32, exe: &str) -> ProcessEntry {
        ProcessEntry {
            pid,
            parent,
            exe: exe.into(),
        }
    }

    #[test]
    fn discord_roots_skip_children_and_prefer_stable() {
        let list = [
            process(4, 0, "System"),
            process(900, 800, "Update.exe"),
            process(1000, 900, "DiscordCanary.exe"),
            process(1001, 1000, "DiscordCanary.exe"),
            process(2000, 900, "Discord.exe"),
            process(2001, 2000, "Discord.exe"),
            process(2002, 2000, "discord.exe"),
            process(3000, 1, "notepad.exe"),
        ];
        assert_eq!(discord_roots(&list), vec![2000, 1000]);
    }

    #[test]
    fn no_discord_no_roots() {
        assert!(discord_roots(&[process(10, 1, "League of Legends.exe")]).is_empty());
    }
}
