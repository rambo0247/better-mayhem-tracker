//! Audio in: sample buffers from ScreenCaptureKit and the microphone become
//! f32 interleaved stereo at 48 kHz for the mixer.

use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection,
    AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession, AVMediaTypeAudio,
};
use objc2_core_audio_types::{AudioBufferList, kAudioFormatFlagIsFloat};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};

use crate::recording::capture::{
    AudioDevice, AudioInput, CHANNELS, CaptureError, CaptureEvent, SAMPLE_RATE,
};

/// Interleaves the first two channels of `buffers` into `out`, appending.
/// Each buffer is its channel count and its samples: one interleaved buffer,
/// or one mono buffer per channel. Mono doubles to both sides.
pub(super) fn interleave_stereo(buffers: &[(usize, &[f32])], out: &mut Vec<f32>) {
    match buffers {
        [] => {}
        [(channels, samples)] => {
            let channels = (*channels).max(1);
            for frame in samples.chunks_exact(channels) {
                out.push(frame[0]);
                out.push(frame[channels.min(2) - 1]);
            }
        }
        [(_, left), (_, right), ..] => {
            for (l, r) in left.iter().zip(*right) {
                out.push(*l);
                out.push(*r);
            }
        }
    }
}

/// Reads one audio sample buffer into `scratch` as interleaved stereo and
/// pushes it. Fails on a format other than 48 kHz f32.
pub(super) fn push_sample(
    input: &AudioInput,
    scratch: &Mutex<Vec<f32>>,
    sample: &CMSampleBuffer,
) -> Result<(), String> {
    // SAFETY: plain reads on a sample buffer owned by the caller
    let format = unsafe { sample.format_description() }.ok_or("no audio format")?;
    // SAFETY: the description belongs to an audio sample buffer
    let asbd = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref() }
        .ok_or("no audio stream description")?;
    let is_f32 = asbd.mFormatFlags & kAudioFormatFlagIsFloat != 0 && asbd.mBitsPerChannel == 32;
    if !is_f32 || asbd.mSampleRate as u32 != SAMPLE_RATE {
        return Err(format!(
            "unexpected audio format: {} Hz, {} bits",
            asbd.mSampleRate, asbd.mBitsPerChannel
        ));
    }

    // Asked first how big a buffer list this buffer needs: one buffer per
    // channel when the audio is planar, and CoreMedia refuses a short list
    let mut needed = 0usize;
    // SAFETY: a size query; no list or block buffer is written
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            &mut needed,
            ptr::null_mut(),
            0,
            None,
            None,
            0,
            ptr::null_mut(),
        )
    };
    if status != 0 || needed < size_of::<AudioBufferList>() {
        return Err(format!("sizing audio samples failed (status {status})"));
    }
    // u64s, so the list is aligned for its pointers
    let mut storage = vec![0u64; needed.div_ceil(8)];
    let list = storage.as_mut_ptr().cast::<AudioBufferList>();
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    // SAFETY: `list` points at `needed` writable, aligned bytes; the retained
    // block buffer comes back through `block`
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            ptr::null_mut(),
            list,
            needed,
            None,
            None,
            0,
            &mut block,
        )
    };
    // SAFETY: a non-null block buffer is +1 and keeps the sample data alive
    let _keep_alive = ptr::NonNull::new(block).map(|b| unsafe { CFRetained::from_raw(b) });
    if status != 0 {
        return Err(format!("reading audio samples failed (status {status})"));
    }
    // SAFETY: CoreMedia filled `mNumberBuffers` buffers into the list it sized
    let listed = unsafe {
        let count = (*list).mNumberBuffers as usize;
        std::slice::from_raw_parts((*list).mBuffers.as_ptr(), count)
    };
    let buffers: Vec<(usize, &[f32])> = listed
        .iter()
        .filter(|b| !b.mData.is_null())
        .map(|b| {
            // SAFETY: the buffer holds `mDataByteSize` bytes of f32 while the block buffer lives
            let samples = unsafe {
                std::slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4)
            };
            (b.mNumberChannels as usize, samples)
        })
        .collect();
    let mut scratch = scratch.lock().map_err(|_| "audio scratch poisoned")?;
    scratch.clear();
    interleave_stereo(&buffers, &mut scratch);
    input.push(&scratch);
    Ok(())
}

struct MicState {
    input: AudioInput,
    scratch: Mutex<Vec<f32>>,
    reported: AtomicBool,
    on_event: Box<dyn Fn(CaptureEvent) + Send + Sync>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "BmtMicHandler"]
    #[ivars = MicState]
    struct MicHandler;

    unsafe impl NSObjectProtocol for MicHandler {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for MicHandler {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let state = self.ivars();
            let pushed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                push_sample(&state.input, &state.scratch, sample)
            }))
            .unwrap_or_else(|_| Err("audio conversion panicked".into()));
            if let Err(why) = pushed
                && !state.reported.swap(true, Ordering::SeqCst)
            {
                (state.on_event)(CaptureEvent::SourceLost(format!("microphone: {why}")));
            }
        }
    }
);

impl MicHandler {
    fn new(state: MicState) -> Retained<Self> {
        let this = Self::alloc().set_ivars(state);
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }
}

/// A running microphone capture.
pub struct Mic {
    session: Retained<AVCaptureSession>,
    device: Retained<AVCaptureDevice>,
    _handler: Retained<MicHandler>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: AVCaptureSession's start and stop calls and the device's
// `isConnected` may be made from any thread
unsafe impl Send for Mic {}

fn audio_type() -> Result<&'static objc2_av_foundation::AVMediaType, CaptureError> {
    // SAFETY: a framework constant
    unsafe { AVMediaTypeAudio }.ok_or_else(|| CaptureError("AVFoundation has no audio type".into()))
}

/// 48 kHz stereo f32 interleaved linear PCM, as the mixer takes it.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let number = |n: i64| NSNumber::new_i64(n);
    let flag = |b: bool| NSNumber::new_bool(b);
    let pairs = [
        (
            "AVFormatIDKey",
            number(i64::from(u32::from_be_bytes(*b"lpcm"))),
        ),
        ("AVSampleRateKey", number(i64::from(SAMPLE_RATE))),
        ("AVNumberOfChannelsKey", number(i64::from(CHANNELS))),
        ("AVLinearPCMBitDepthKey", number(32)),
        ("AVLinearPCMIsFloatKey", flag(true)),
        ("AVLinearPCMIsBigEndianKey", flag(false)),
        ("AVLinearPCMIsNonInterleaved", flag(false)),
    ];
    let keys: Vec<Retained<NSString>> = pairs.iter().map(|(k, _)| NSString::from_str(k)).collect();
    let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let value_refs: Vec<&AnyObject> = pairs.iter().map(|(_, v)| v.as_ref()).collect();
    NSDictionary::from_slices(&key_refs, &value_refs)
}

impl Mic {
    /// Starts the microphone `device_id` names, or the default one, feeding
    /// `input`. Later trouble reports as a `SourceLost` event.
    pub fn start(
        device_id: Option<&str>,
        input: AudioInput,
        on_event: Box<dyn Fn(CaptureEvent) + Send + Sync>,
    ) -> Result<Self, CaptureError> {
        let media = audio_type()?;
        // SAFETY: plain lookups of capture devices
        let device = unsafe {
            match device_id {
                Some(id) => AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)),
                None => AVCaptureDevice::defaultDeviceWithMediaType(media),
            }
        }
        .ok_or_else(|| CaptureError("The microphone was not found".into()))?;
        // SAFETY: device input creation reports failure through the Result
        let capture_input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|e| {
            CaptureError(format!(
                "Opening the microphone: {}",
                e.localizedDescription()
            ))
        })?;
        let handler = MicHandler::new(MicState {
            input,
            scratch: Mutex::new(Vec::new()),
            reported: AtomicBool::new(false),
            on_event,
        });
        let queue = DispatchQueue::new("better-mayhem-tracker.microphone", None);
        // SAFETY: the session, input and output are used as AVFoundation
        // documents, and `Mic` keeps the handler and queue alive
        let session = unsafe {
            let session = AVCaptureSession::new();
            if !session.canAddInput(&capture_input) {
                return Err(CaptureError(
                    "The microphone can't be added to a capture".into(),
                ));
            }
            session.addInput(&capture_input);
            let output = AVCaptureAudioDataOutput::new();
            output.setAudioSettings(Some(&settings()));
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*handler)),
                Some(&queue),
            );
            if !session.canAddOutput(&output) {
                return Err(CaptureError(
                    "The microphone output can't be added to a capture".into(),
                ));
            }
            session.addOutput(&output);
            session.startRunning();
            session
        };
        Ok(Self {
            session,
            device,
            _handler: handler,
            _queue: queue,
        })
    }

    /// False once the device is unplugged.
    pub fn is_connected(&self) -> bool {
        // SAFETY: a plain property read
        unsafe { self.device.isConnected() }
    }

    pub fn stop(&self) {
        // SAFETY: stopping a session is always allowed
        unsafe { self.session.stopRunning() };
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Every audio capture device, the system default flagged.
pub fn devices() -> Vec<AudioDevice> {
    let Ok(media) = audio_type() else {
        return Vec::new();
    };
    // SAFETY: plain lookups
    let (all, default) = unsafe {
        #[allow(deprecated)] // the discovery session's microphone type needs macOS 14
        let all = AVCaptureDevice::devicesWithMediaType(media);
        (all, AVCaptureDevice::defaultDeviceWithMediaType(media))
    };
    // SAFETY: plain property reads
    let default_id = default.map(|d| unsafe { d.uniqueID() }.to_string());
    all.iter()
        .map(|device| {
            // SAFETY: plain property reads
            let id = unsafe { device.uniqueID() }.to_string();
            let name = unsafe { device.localizedName() }.to_string();
            let is_default = default_id.as_deref() == Some(id.as_str());
            AudioDevice {
                id,
                name,
                is_default,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_buffers_interleave_left_then_right() {
        let mut out = Vec::new();
        interleave_stereo(&[(1, &[1.0, 2.0, 3.0]), (1, &[-1.0, -2.0, -3.0])], &mut out);
        assert_eq!(out, vec![1.0, -1.0, 2.0, -2.0, 3.0, -3.0]);
    }

    #[test]
    fn an_interleaved_stereo_buffer_passes_through() {
        let mut out = Vec::new();
        interleave_stereo(&[(2, &[1.0, -1.0, 2.0, -2.0])], &mut out);
        assert_eq!(out, vec![1.0, -1.0, 2.0, -2.0]);
    }

    #[test]
    fn mono_plays_on_both_sides_and_surround_keeps_its_first_two() {
        let mut out = Vec::new();
        interleave_stereo(&[(1, &[0.5, 0.25])], &mut out);
        assert_eq!(out, vec![0.5, 0.5, 0.25, 0.25]);
        out.clear();
        interleave_stereo(&[(4, &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0])], &mut out);
        assert_eq!(out, vec![1.0, 2.0, 5.0, 6.0]);
        out.clear();
        interleave_stereo(&[], &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn the_microphone_list_marks_at_most_one_default() {
        let devices = devices();
        assert!(devices.iter().filter(|d| d.is_default).count() <= 1);
    }
}
