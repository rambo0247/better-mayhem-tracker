//! AAC-LC through AudioToolbox's AudioConverter: f32 stereo 48 kHz in, raw
//! 1024-sample frames out.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterGetProperty,
    AudioConverterNew, AudioConverterPrimeInfo, AudioConverterRef, AudioConverterSetProperty,
    kAudioConverterEncodeBitRate, kAudioConverterPrimeInfo,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};

use crate::recording::capture::{AacEncoder, AudioFormat, CHANNELS, CaptureError, SAMPLE_RATE};

const BIT_RATE: u32 = 128_000;
/// Samples per channel in one AAC frame.
const FRAME: usize = 1024;
/// MPEG-4 audio object type 2, AAC-LC, in the format flags.
const AAC_LC: u32 = 2;
/// What the input callback returns when it has no more data right now.
const NO_MORE_DATA: i32 = 1;
/// The AudioSpecificConfig for AAC-LC, 48 kHz, stereo.
const ASC: [u8; 2] = [0x11, 0x90];

pub struct Aac {
    converter: AudioConverterRef,
    pending: Vec<f32>,
    /// Packets that hold only the encoder's priming silence, left unsent so
    /// the track starts with the audio instead of 44 ms later
    skip: usize,
}

// SAFETY: the converter is only used through `&mut self`
unsafe impl Send for Aac {}

fn check(what: &str, status: i32) -> Result<(), CaptureError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CaptureError(format!("{what} failed (status {status})")))
    }
}

pub(super) fn pcm_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: f64::from(SAMPLE_RATE),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4 * u32::from(CHANNELS),
        mFramesPerPacket: 1,
        mBytesPerFrame: 4 * u32::from(CHANNELS),
        mChannelsPerFrame: u32::from(CHANNELS),
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

pub(super) fn aac_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: f64::from(SAMPLE_RATE),
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: AAC_LC,
        mBytesPerPacket: 0,
        mFramesPerPacket: FRAME as u32,
        mBytesPerFrame: 0,
        mChannelsPerFrame: u32::from(CHANNELS),
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

impl Aac {
    pub fn new() -> Result<Self, CaptureError> {
        let (mut from, mut to) = (pcm_format(), aac_format());
        let mut converter: AudioConverterRef = ptr::null_mut();
        // SAFETY: the descriptions and the out-pointer are live locals
        let status = unsafe {
            AudioConverterNew(
                NonNull::from(&mut from),
                NonNull::from(&mut to),
                NonNull::from(&mut converter),
            )
        };
        check("creating the AAC encoder", status)?;
        let mut aac = Self {
            converter,
            pending: Vec::new(),
            skip: 0,
        };
        let mut rate = BIT_RATE;
        // SAFETY: `rate` is a u32, the property's type
        let status = unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterEncodeBitRate,
                4,
                NonNull::from(&mut rate).cast(),
            )
        };
        check("setting the AAC bit rate", status)?;
        aac.skip = aac.priming_frames() / FRAME;
        Ok(aac)
    }

    /// How many leading frames of silence the encoder adds.
    fn priming_frames(&self) -> usize {
        let mut info = AudioConverterPrimeInfo {
            leadingFrames: 0,
            trailingFrames: 0,
        };
        let mut size = size_of::<AudioConverterPrimeInfo>() as u32;
        // SAFETY: `info` is the property's struct and `size` its size
        let status = unsafe {
            AudioConverterGetProperty(
                self.converter,
                kAudioConverterPrimeInfo,
                NonNull::from(&mut size),
                NonNull::from(&mut info).cast(),
            )
        };
        if status == 0 {
            info.leadingFrames as usize
        } else {
            0
        }
    }

    /// Feeds one frame of PCM and returns the packet it completes, if any.
    fn encode_frame(&mut self, pcm: &[f32]) -> Result<Option<Vec<u8>>, CaptureError> {
        struct Input {
            pcm: *mut c_void,
            bytes: u32,
            used: bool,
        }
        unsafe extern "C-unwind" fn supply(
            _converter: AudioConverterRef,
            packets: NonNull<u32>,
            data: NonNull<AudioBufferList>,
            _descriptions: *mut *mut AudioStreamPacketDescription,
            user: *mut c_void,
        ) -> i32 {
            // SAFETY: `user` is the `Input` on `encode_frame`'s stack
            let input = unsafe { &mut *user.cast::<Input>() };
            if input.used {
                // SAFETY: both pointers are the framework's, valid for the call
                unsafe { *packets.as_ptr() = 0 };
                return NO_MORE_DATA;
            }
            input.used = true;
            // SAFETY: the framework passes a buffer list with one buffer
            unsafe {
                *packets.as_ptr() = FRAME as u32;
                let list = data.as_ptr();
                (*list).mNumberBuffers = 1;
                (*list).mBuffers[0] = AudioBuffer {
                    mNumberChannels: u32::from(CHANNELS),
                    mDataByteSize: input.bytes,
                    mData: input.pcm,
                };
            }
            0
        }

        let mut input = Input {
            pcm: pcm.as_ptr().cast_mut().cast(),
            bytes: size_of_val(pcm) as u32,
            used: false,
        };
        let mut packet = [0u8; 2048];
        let mut out = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: u32::from(CHANNELS),
                mDataByteSize: packet.len() as u32,
                mData: packet.as_mut_ptr().cast(),
            }],
        };
        let mut packets = 1u32;
        let mut description = AudioStreamPacketDescription {
            mStartOffset: 0,
            mVariableFramesInPacket: 0,
            mDataByteSize: 0,
        };
        // SAFETY: the callback matches the signature, and `input`, `out`,
        // `packets` and `description` outlive the call
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                self.converter,
                Some(supply),
                ptr::from_mut(&mut input).cast(),
                NonNull::from(&mut packets),
                NonNull::from(&mut out),
                &mut description,
            )
        };
        if status != 0 && status != NO_MORE_DATA {
            return Err(CaptureError(format!(
                "AAC encoding failed (status {status})"
            )));
        }
        if packets == 0 {
            return Ok(None);
        }
        let size = out.mBuffers[0].mDataByteSize as usize;
        Ok(Some(packet[..size].to_vec()))
    }
}

impl AacEncoder for Aac {
    fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS,
            asc: ASC.to_vec(),
        }
    }

    fn encode(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, CaptureError> {
        self.pending.extend_from_slice(pcm);
        let block = FRAME * usize::from(CHANNELS);
        let mut frames = Vec::new();
        let mut taken = 0;
        while self.pending.len() - taken >= block {
            let chunk = self.pending[taken..taken + block].to_vec();
            taken += block;
            let Some(packet) = self.encode_frame(&chunk)? else {
                continue;
            };
            if self.skip > 0 {
                self.skip -= 1;
            } else {
                frames.push(packet);
            }
        }
        self.pending.drain(..taken);
        Ok(frames)
    }
}

impl Drop for Aac {
    fn drop(&mut self) {
        // SAFETY: the converter is ours and used no more
        unsafe { AudioConverterDispose(self.converter) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frames: usize, from: usize) -> Vec<f32> {
        (from..from + frames)
            .flat_map(|n| {
                let t = n as f32 / SAMPLE_RATE as f32;
                let s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                [s, s]
            })
            .collect()
    }

    /// Decodes raw frames back to interleaved f32 with the same API.
    fn decode(frames: &[Vec<u8>]) -> Vec<f32> {
        struct Input<'a> {
            frames: &'a [Vec<u8>],
            next: usize,
            description: AudioStreamPacketDescription,
        }
        unsafe extern "C-unwind" fn supply(
            _converter: AudioConverterRef,
            packets: NonNull<u32>,
            data: NonNull<AudioBufferList>,
            descriptions: *mut *mut AudioStreamPacketDescription,
            user: *mut c_void,
        ) -> i32 {
            // SAFETY: `user` is the `Input` on `decode`'s stack
            let input = unsafe { &mut *user.cast::<Input>() };
            let Some(frame) = input.frames.get(input.next) else {
                // SAFETY: the framework's pointer
                unsafe { *packets.as_ptr() = 0 };
                return NO_MORE_DATA;
            };
            input.next += 1;
            input.description = AudioStreamPacketDescription {
                mStartOffset: 0,
                mVariableFramesInPacket: 0,
                mDataByteSize: frame.len() as u32,
            };
            // SAFETY: the framework passes a buffer list with one buffer
            unsafe {
                *packets.as_ptr() = 1;
                *descriptions = &mut input.description;
                let list = data.as_ptr();
                (*list).mNumberBuffers = 1;
                (*list).mBuffers[0] = AudioBuffer {
                    mNumberChannels: 2,
                    mDataByteSize: frame.len() as u32,
                    mData: frame.as_ptr().cast_mut().cast(),
                };
            }
            0
        }

        let (mut from, mut to) = (aac_format(), pcm_format());
        let mut converter: AudioConverterRef = ptr::null_mut();
        // SAFETY: live locals
        let status = unsafe {
            AudioConverterNew(
                NonNull::from(&mut from),
                NonNull::from(&mut to),
                NonNull::from(&mut converter),
            )
        };
        assert_eq!(status, 0, "the decoder accepts our AAC format");
        let mut input = Input {
            frames,
            next: 0,
            description: AudioStreamPacketDescription {
                mStartOffset: 0,
                mVariableFramesInPacket: 0,
                mDataByteSize: 0,
            },
        };
        let mut pcm = vec![0f32; frames.len() * FRAME * 2];
        let mut out = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: size_of_val(&pcm[..]) as u32,
                mData: pcm.as_mut_ptr().cast(),
            }],
        };
        let mut count = (frames.len() * FRAME) as u32;
        // SAFETY: the callback matches, and everything outlives the call
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                converter,
                Some(supply),
                ptr::from_mut(&mut input).cast(),
                NonNull::from(&mut count),
                NonNull::from(&mut out),
                ptr::null_mut(),
            )
        };
        assert!(
            status == 0 || status == NO_MORE_DATA,
            "decode status {status}"
        );
        // SAFETY: the converter is ours
        unsafe { AudioConverterDispose(converter) };
        pcm.truncate(count as usize * 2);
        pcm
    }

    #[test]
    fn encodes_a_sine_to_raw_frames_that_decode_back_in_place() {
        let mut aac = Aac::new().unwrap();
        assert_eq!(aac.format().asc, vec![0x11, 0x90]);
        // 2112 priming frames: two whole packets of silence are left unsent
        assert_eq!(aac.skip, 2);
        // One second in the mixer's 960-frame blocks
        let mut frames = Vec::new();
        let mut sent = 0;
        for _ in 0..50 {
            frames.extend(aac.encode(&sine(960, sent)).unwrap());
            sent += 960;
        }
        // 48 000 samples are 46 whole frames, and the encoder holds the last
        // frame's worth back
        assert!((44..=46).contains(&frames.len()), "{} frames", frames.len());
        // A raw stereo frame opens with the channel pair element (id 1)
        assert!(frames.iter().all(|f| f[0] >> 5 == 1 && f.len() < 1000));

        // The frames decode, and the tone sits where it was put: the decoded
        // stream is the input delayed by the 64 priming samples still left
        let decoded = decode(&frames);
        assert!(decoded.len() >= 40 * 1024 * 2);
        let reference = sine(decoded.len() / 2, 0);
        let mut best = (f32::MAX, 0usize);
        for delay in 0..200usize {
            let error: f32 = (4000..8000)
                .map(|i| (decoded[(i + delay) * 2] - reference[i * 2]).abs())
                .sum::<f32>()
                / 4000.0;
            if error < best.0 {
                best = (error, delay);
            }
        }
        assert!(best.0 < 0.02, "mean error {} at delay {}", best.0, best.1);
        assert!(best.1 <= 70, "delay {} samples", best.1);
    }

    #[test]
    fn busy_audio_averages_about_128_kbit_per_second() {
        let mut aac = Aac::new().unwrap();
        let mut seed = 0x2545_f491u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * 1.6 - 0.8
        };
        let mut frames = Vec::new();
        for _ in 0..250 {
            let block: Vec<f32> = (0..1920).map(|_| noise()).collect();
            frames.extend(aac.encode(&block).unwrap());
        }
        let bytes: usize = frames.iter().map(Vec::len).sum();
        let kbps = bytes as f64 * 8.0 / (frames.len() as f64 * 1024.0 / 48_000.0) / 1000.0;
        assert!((100.0..=160.0).contains(&kbps), "{kbps} kbit/s");
    }

    #[test]
    fn short_input_waits_for_a_whole_frame() {
        let mut aac = Aac::new().unwrap();
        assert!(aac.encode(&sine(1000, 0)).unwrap().is_empty());
        assert!(aac.encode(&[]).unwrap().is_empty());
    }
}
