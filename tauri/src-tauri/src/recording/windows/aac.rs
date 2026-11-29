//! AAC-LC through Media Foundation's AAC encoder transform: synchronous,
//! 16-bit PCM in, one raw AAC frame per output sample.

use std::mem::ManuallyDrop;

use ::windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaType, IMFSample, IMFTransform, MF_E_NOTACCEPTING,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Audio, MFT_CATEGORY_AUDIO_ENCODER,
    MFT_ENUM_FLAG, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx,
};
use ::windows::Win32::System::Com::CoTaskMemFree;

use super::com::{Sendable, ensure_mta, fail, mf_startup};
use crate::recording::capture::{AacEncoder, AudioFormat, CHANNELS, CaptureError, SAMPLE_RATE};

/// 128 kbit/s; the encoder takes 96, 128, 160 or 192.
const AAC_BYTES_PER_SECOND: u32 = 16_000;
/// AAC-LC, level 2
const AAC_LC_LEVEL_2: u32 = 0x29;

pub struct MfAac {
    transform: Sendable<IMFTransform>,
    output_size: u32,
    provides_samples: bool,
    /// Stereo frames handed in so far, for input timestamps
    frames_in: i64,
}

/// The activation objects MFTEnumEx found, taken out of its array.
pub fn take_activates(list: *mut Option<IMFActivate>, count: u32) -> Vec<IMFActivate> {
    if list.is_null() {
        return Vec::new();
    }
    // SAFETY: MFTEnumEx/MFTEnum2 returned `count` entries at `list`, which is
    // freed once every entry is moved out
    unsafe {
        let entries = std::slice::from_raw_parts_mut(list, count as usize);
        let taken = entries.iter_mut().filter_map(Option::take).collect();
        CoTaskMemFree(Some(list.cast()));
        taken
    }
}

fn audio_type(subtype: &::windows::core::GUID) -> ::windows::core::Result<IMFMediaType> {
    // SAFETY: plain attribute writes on a new media type
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
        media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, u32::from(CHANNELS))?;
        Ok(media)
    }
}

impl MfAac {
    pub fn new() -> Result<Self, CaptureError> {
        mf_startup()?;
        ensure_mta();
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Audio,
            guidSubtype: MFAudioFormat_PCM,
        };
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Audio,
            guidSubtype: MFAudioFormat_AAC,
        };
        let mut list = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the type infos outlive the call; the array is taken below
        unsafe {
            MFTEnumEx(
                MFT_CATEGORY_AUDIO_ENCODER,
                MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
                Some(&input),
                Some(&output),
                &mut list,
                &mut count,
            )
        }
        .map_err(fail("find the AAC encoder"))?;
        let activate = take_activates(list, count)
            .into_iter()
            .next()
            .ok_or_else(|| CaptureError("Media Foundation has no AAC encoder".into()))?;
        // SAFETY: plain COM calls on the new transform
        let transform: IMFTransform = unsafe {
            let transform: IMFTransform = activate
                .ActivateObject()
                .map_err(fail("create the AAC encoder"))?;
            let encoded = audio_type(&MFAudioFormat_AAC).map_err(fail("describe AAC"))?;
            encoded
                .SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SECOND)
                .and_then(|()| encoded.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0))
                .and_then(|()| {
                    encoded.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, AAC_LC_LEVEL_2)
                })
                .map_err(fail("describe AAC"))?;
            transform
                .SetOutputType(0, &encoded, 0)
                .map_err(fail("set the AAC output type"))?;
            let pcm = audio_type(&MFAudioFormat_PCM).map_err(fail("describe PCM"))?;
            let block = u32::from(CHANNELS) * 2;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block)
                .and_then(|()| {
                    pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_RATE * block)
                })
                .map_err(fail("describe PCM"))?;
            transform
                .SetInputType(0, &pcm, 0)
                .map_err(fail("set the AAC input type"))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .and_then(|()| transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0))
                .map_err(fail("start the AAC encoder"))?;
            transform
        };
        // SAFETY: plain query
        let info = unsafe { transform.GetOutputStreamInfo(0) }
            .map_err(fail("read the AAC output stream"))?;
        let provides =
            (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        Ok(Self {
            transform: Sendable(transform),
            output_size: info.cbSize.max(8192),
            provides_samples: info.dwFlags & provides != 0,
            frames_in: 0,
        })
    }

    fn input_sample(&mut self, pcm: &[f32]) -> ::windows::core::Result<IMFSample> {
        let bytes: Vec<u8> = pcm
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
            .collect();
        let frames = (pcm.len() / usize::from(CHANNELS)) as i64;
        let to_100ns = |frames: i64| frames * 10_000_000 / i64::from(SAMPLE_RATE);
        // SAFETY: the lock spans exactly the copy into a buffer of that size
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(to_100ns(self.frames_in))?;
            sample.SetSampleDuration(to_100ns(frames))?;
            self.frames_in += frames;
            Ok(sample)
        }
    }

    /// Every frame the encoder has ready.
    fn drain(&self, frames: &mut Vec<Vec<u8>>) -> ::windows::core::Result<()> {
        let transform = &self.transform.0;
        loop {
            // SAFETY: the output buffer struct owns its sample and events, both
            // taken back out after the call
            let (result, sample) = unsafe {
                let sample = if self.provides_samples {
                    None
                } else {
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size)?)?;
                    Some(sample)
                };
                let mut output = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: ManuallyDrop::new(sample),
                    dwStatus: 0,
                    pEvents: ManuallyDrop::new(None),
                }];
                let mut status = 0;
                let result = transform.ProcessOutput(0, &mut output, &mut status);
                drop(ManuallyDrop::take(&mut output[0].pEvents));
                (result, ManuallyDrop::take(&mut output[0].pSample))
            };
            match result {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e),
                Ok(()) => {}
            }
            if let Some(sample) = sample {
                frames.push(sample_bytes(&sample)?);
            }
        }
    }
}

/// A sample's payload, copied out.
pub fn sample_bytes(sample: &IMFSample) -> ::windows::core::Result<Vec<u8>> {
    // SAFETY: the lock spans exactly the copy out of the locked length
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = std::ptr::null_mut();
        let mut len = 0;
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let bytes = std::slice::from_raw_parts(data, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

impl AacEncoder for MfAac {
    fn format(&self) -> AudioFormat {
        AudioFormat {
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS,
            asc: vec![0x11, 0x90],
        }
    }

    fn encode(&mut self, pcm: &[f32]) -> Result<Vec<Vec<u8>>, CaptureError> {
        ensure_mta();
        let mut frames = Vec::new();
        if pcm.is_empty() {
            return Ok(frames);
        }
        let sample = self.input_sample(pcm).map_err(fail("wrap PCM for AAC"))?;
        // SAFETY: plain COM call on the transform this struct owns
        let mut accepted = unsafe { self.transform.0.ProcessInput(0, &sample, 0) };
        if accepted
            .as_ref()
            .is_err_and(|e| e.code() == MF_E_NOTACCEPTING)
        {
            self.drain(&mut frames).map_err(fail("encode AAC"))?;
            // SAFETY: as above
            accepted = unsafe { self.transform.0.ProcessInput(0, &sample, 0) };
        }
        accepted.map_err(fail("encode AAC"))?;
        self.drain(&mut frames).map_err(fail("encode AAC"))?;
        Ok(frames)
    }
}
