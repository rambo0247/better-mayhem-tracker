//! The H.264 hardware encoder: frames in as pixel buffers, access units out as
//! length-prefixed NAL units with the avcC sent once ahead of the first.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMTimeFlags,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
    kCMVideoCodecType_H264,
};
use objc2_core_video::CVImageBuffer;
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSession,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTProfileLevel_H264_High_AutoLevel,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};

use crate::recording::capture::{CaptureError, MuxSink, Packet, VideoFormat};

const MICROS: i32 = 1_000_000;

/// What the output callback needs, shared with it through the session's refcon.
struct Output {
    sink: MuxSink,
    width: u32,
    height: u32,
    format_sent: AtomicBool,
}

pub struct VideoEncoder {
    session: CFRetained<VTCompressionSession>,
    output: Arc<Output>,
    /// The refcon handed to VideoToolbox: one strong count of `output`
    refcon: *const Output,
    last_pts_us: i64,
    finished: bool,
}

// SAFETY: the session is only driven through `&mut self`, and VideoToolbox
// sessions may be used from any one thread at a time
unsafe impl Send for VideoEncoder {}

fn check(what: &str, status: i32) -> Result<(), CaptureError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CaptureError(format!("{what} failed (status {status})")))
    }
}

fn set_property(session: &VTSession, key: &CFString, value: &CFType) -> Result<(), CaptureError> {
    // SAFETY: the keys and values are the ones VideoToolbox documents for them
    let status = unsafe { objc2_video_toolbox::VTSessionSetProperty(session, key, Some(value)) };
    check("setting an encoder property", status)
}

impl VideoEncoder {
    /// A hardware H.264 session for frames of `width` x `height` at `fps`,
    /// averaging `bitrate` bits per second. Output goes to `sink`, stamped in
    /// microseconds as the frames were.
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        sink: MuxSink,
    ) -> Result<Self, CaptureError> {
        let output = Arc::new(Output {
            sink,
            width,
            height,
            format_sent: AtomicBool::new(false),
        });
        let refcon = Arc::into_raw(output.clone());
        // SAFETY: the key is a framework constant
        let require_hardware =
            unsafe { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder };
        let specification: CFRetained<CFDictionary<CFString, CFBoolean>> =
            CFDictionary::from_slices(&[require_hardware], &[CFBoolean::new(true)]);
        let mut session: *mut VTCompressionSession = ptr::null_mut();
        // SAFETY: the specification and callback match their types, `refcon`
        // outlives the session, and `session` is a live out-pointer
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width as i32,
                height as i32,
                kCMVideoCodecType_H264,
                Some(specification.as_opaque()),
                None,
                None,
                Some(on_frame),
                refcon.cast_mut().cast(),
                NonNull::from(&mut session),
            )
        };
        let built = check("creating the hardware H.264 encoder", status).and_then(|()| {
            NonNull::new(session)
                // SAFETY: Create returned a +1 session
                .map(|s| unsafe { CFRetained::from_raw(s) })
                .ok_or_else(|| CaptureError("the H.264 encoder was not created".into()))
        });
        let session = match built {
            Ok(session) => session,
            Err(error) => {
                // SAFETY: the session was not created, so nothing else holds `refcon`
                drop(unsafe { Arc::from_raw(refcon) });
                return Err(error);
            }
        };
        let encoder = Self {
            session,
            output,
            refcon,
            last_pts_us: i64::MIN,
            finished: false,
        };
        encoder.configure(fps, bitrate)?;
        Ok(encoder)
    }

    fn configure(&self, fps: u32, bitrate: u32) -> Result<(), CaptureError> {
        let session: &VTSession = &self.session;
        let number = |n: i32| CFNumber::new_i32(n);
        // SAFETY: the keys are framework constants
        unsafe {
            set_property(
                session,
                kVTCompressionPropertyKey_RealTime,
                CFBoolean::new(true),
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_High_AutoLevel,
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_AverageBitRate,
                &number(bitrate.min(i32::MAX as u32) as i32),
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_ExpectedFrameRate,
                &number(fps as i32),
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                &number(fps as i32),
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
                &number(1),
            )?;
            set_property(
                session,
                kVTCompressionPropertyKey_AllowFrameReordering,
                CFBoolean::new(false),
            )?;
        }
        // SAFETY: the session was just configured
        check("preparing the encoder", unsafe {
            self.session.prepare_to_encode_frames()
        })
    }

    /// Queues one frame stamped `pts_us`. A stamp that does not move forward
    /// drops the frame, which the encoder would reject.
    pub fn encode(&mut self, frame: &CVImageBuffer, pts_us: i64) -> Result<(), CaptureError> {
        if self.finished || pts_us <= self.last_pts_us {
            return Ok(());
        }
        self.last_pts_us = pts_us;
        let stamp = CMTime {
            value: pts_us,
            timescale: MICROS,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        };
        // SAFETY: `frame` is a live pixel buffer, the invalid duration is the
        // framework's constant, and no frame properties or refcon are used
        let status = unsafe {
            self.session.encode_frame(
                frame,
                stamp,
                objc2_core_media::kCMTimeInvalid,
                None,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        check("encoding a frame", status)
    }

    /// Waits for every queued frame to come out of the callback.
    pub fn finish(&mut self) -> Result<(), CaptureError> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;
        // SAFETY: an invalid time completes every pending frame
        let status = unsafe {
            self.session
                .complete_frames(objc2_core_media::kCMTimeInvalid)
        };
        check("draining the encoder", status)
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        self.finish().ok();
        // SAFETY: nothing is pending, and invalidating stops the callbacks
        unsafe { self.session.invalidate() };
        // SAFETY: gives back the count `new` took for the refcon
        drop(unsafe { Arc::from_raw(self.refcon) });
        let _ = &self.output;
    }
}

/// VideoToolbox's output callback. Never unwinds into the framework.
unsafe extern "C-unwind" fn on_frame(
    refcon: *mut c_void,
    _source_frame: *mut c_void,
    status: i32,
    _flags: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the refcon is the `Output` `new` leaked, alive until Drop
        let output = unsafe { &*refcon.cast::<Output>() };
        // SAFETY: a non-null sample is valid for the call
        if let (0, Some(sample)) = (status, unsafe { sample.as_ref() }) {
            send(output, sample);
        }
    }));
}

fn send(output: &Output, sample: &CMSampleBuffer) {
    // SAFETY: plain reads on a sample buffer the callback owns
    let (format, data, pts, keyframe) = unsafe {
        (
            sample.format_description(),
            sample.data_buffer(),
            sample.presentation_time_stamp(),
            is_keyframe(sample),
        )
    };
    let (Some(format), Some(data)) = (format, data) else {
        return;
    };
    if !output.format_sent.swap(true, Ordering::SeqCst) {
        match avcc(&format) {
            Some(avcc) => output.sink.video_format(VideoFormat {
                width: output.width,
                height: output.height,
                avcc,
            }),
            None => {
                output.format_sent.store(false, Ordering::SeqCst);
                return;
            }
        }
    }
    let Some(data) = copy_bytes(&data) else {
        return;
    };
    let pts_us = if pts.timescale == MICROS {
        pts.value
    } else {
        pts.value * i64::from(MICROS) / i64::from(pts.timescale.max(1))
    };
    output.sink.video(Packet {
        pts_us,
        keyframe,
        data,
    });
}

/// The first (and for video, only) sample's attachments.
pub(super) fn attachments(
    sample: &CMSampleBuffer,
) -> Option<CFRetained<CFDictionary<CFString, CFType>>> {
    // SAFETY: reads the attachments; each element of the array is a dictionary
    let array = unsafe { sample.sample_attachments_array(false) }.map(|array| unsafe {
        CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(array)
    })?;
    array.get(0)
}

/// Every frame is a sync sample unless it carries `NotSync`.
fn is_keyframe(sample: &CMSampleBuffer) -> bool {
    let Some(dictionary) = attachments(sample) else {
        return true;
    };
    // SAFETY: the key is a framework constant
    let key = unsafe { kCMSampleAttachmentKey_NotSync };
    match dictionary.get(key) {
        Some(value) => value
            .downcast_ref::<CFBoolean>()
            .is_some_and(|not_sync| !not_sync.as_bool()),
        None => true,
    }
}

fn copy_bytes(buffer: &CMBlockBuffer) -> Option<Vec<u8>> {
    // SAFETY: reads the buffer's length
    let length = unsafe { buffer.data_length() };
    let mut bytes = vec![0u8; length];
    // SAFETY: `bytes` has room for `length` bytes
    let status = unsafe {
        buffer.copy_data_bytes(
            0,
            length,
            NonNull::new(bytes.as_mut_ptr().cast::<c_void>())?,
        )
    };
    (status == 0).then_some(bytes)
}

/// An AVCDecoderConfigurationRecord from the format description's SPS and PPS.
fn avcc(format: &CMFormatDescription) -> Option<Vec<u8>> {
    let mut sets: Vec<Vec<u8>> = Vec::new();
    let mut index = 0;
    loop {
        let (mut data, mut size, mut count, mut header) = (ptr::null(), 0usize, 0usize, 0i32);
        // SAFETY: the out-pointers are live locals
        let status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format,
                index,
                &mut data,
                &mut size,
                &mut count,
                &mut header,
            )
        };
        if status != 0 || data.is_null() || header != 4 {
            return None;
        }
        // SAFETY: the pointer is valid for `size` bytes while `format` is held
        sets.push(unsafe { std::slice::from_raw_parts(data, size) }.to_vec());
        index += 1;
        if index >= count {
            break;
        }
    }
    build_avcc(&sets)
}

/// `sets` is the SPS list then the PPS list as the framework orders them: NAL
/// type 7, then type 8.
pub(super) fn build_avcc(sets: &[Vec<u8>]) -> Option<Vec<u8>> {
    let is = |set: &&Vec<u8>, nal_type: u8| set.first().is_some_and(|b| b & 0x1f == nal_type);
    let sps: Vec<&Vec<u8>> = sets.iter().filter(|s| is(s, 7)).collect();
    let pps: Vec<&Vec<u8>> = sets.iter().filter(|s| is(s, 8)).collect();
    let first = sps.first()?;
    if first.len() < 4 || pps.is_empty() {
        return None;
    }
    let mut out = vec![
        1,
        first[1],
        first[2],
        first[3],
        0xff,
        0xe0 | sps.len() as u8,
    ];
    for set in &sps {
        out.extend((set.len() as u16).to_be_bytes());
        out.extend(set.iter());
    }
    out.push(pps.len() as u8);
    for set in &pps {
        out.extend((set.len() as u16).to_be_bytes());
        out.extend(set.iter());
    }
    // High profiles also state chroma format and bit depths: 4:2:0, 8-bit
    if matches!(first[1], 100 | 110 | 122 | 144) {
        out.extend([0xfd, 0xf8, 0xf8, 0]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use objc2_core_video::{
        CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane,
        CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    };

    use super::*;
    use crate::recording::capture::MuxMessage;

    /// A 4:2:0 frame whose luma stripes slide with `n`, so frames differ.
    fn frame(width: usize, height: usize, n: usize) -> CFRetained<CVImageBuffer> {
        let mut raw = ptr::null_mut();
        // SAFETY: `raw` is a live out-pointer
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                width,
                height,
                kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                None,
                NonNull::from(&mut raw),
            )
        };
        assert_eq!(status, 0);
        // SAFETY: Create returned a +1 buffer
        let buffer = unsafe { CFRetained::from_raw(NonNull::new(raw).unwrap()) };
        let flags = CVPixelBufferLockFlags(0);
        // SAFETY: a plain pixel buffer, locked here and unlocked below
        assert_eq!(unsafe { CVPixelBufferLockBaseAddress(&buffer, flags) }, 0);
        for plane in 0..2 {
            let rows = CVPixelBufferGetHeightOfPlane(&buffer, plane);
            let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane);
            let base = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane).cast::<u8>();
            // SAFETY: the plane is locked and spans `rows * stride` bytes
            let bytes = unsafe { std::slice::from_raw_parts_mut(base, rows * stride) };
            for (i, byte) in bytes.iter_mut().enumerate() {
                let (x, y) = (i % stride, i / stride);
                *byte = if plane == 0 {
                    ((x / 8 + y / 8 + n * 5) % 2 * 160 + 40) as u8
                } else {
                    128
                };
            }
        }
        // SAFETY: the lock above
        assert_eq!(unsafe { CVPixelBufferUnlockBaseAddress(&buffer, flags) }, 0);
        buffer
    }

    #[test]
    fn avcc_carries_the_parameter_sets_and_the_high_profile_extension() {
        let sps = vec![0x67, 100, 0, 40, 0xac];
        let pps = vec![0x68, 0xee, 0x3c, 0x80];
        let avcc = build_avcc(&[sps.clone(), pps.clone()]).unwrap();
        assert_eq!(&avcc[..6], &[1, 100, 0, 40, 0xff, 0xe1]);
        assert_eq!(&avcc[6..8], &[0, 5]);
        assert_eq!(&avcc[8..13], &sps[..]);
        assert_eq!(avcc[13], 1);
        assert_eq!(&avcc[14..16], &[0, 4]);
        assert_eq!(&avcc[16..20], &pps[..]);
        assert_eq!(&avcc[20..], &[0xfd, 0xf8, 0xf8, 0]);
        assert!(build_avcc(&[sps]).is_none());
    }

    /// A capture that resumes after the game's window comes back starts a
    /// new encoder on the same settings; its frames go into the file the
    /// first one began, so both must describe the stream the same way.
    #[test]
    fn a_new_encoder_on_the_same_settings_describes_the_same_stream() {
        let format = |seed: usize| {
            let (tx, rx) = mpsc::channel();
            let mut encoder = match VideoEncoder::new(1920, 1080, 60, 12_441_600, MuxSink::new(tx))
            {
                Ok(encoder) => encoder,
                Err(error) if std::env::var_os("CI").is_some() => {
                    eprintln!("skipped: {error}");
                    return None;
                }
                Err(error) => panic!("{error}"),
            };
            for n in 0..10 {
                encoder
                    .encode(&frame(1920, 1080, seed + n), n as i64 * 16_667)
                    .unwrap();
            }
            encoder.finish().unwrap();
            drop(encoder);
            rx.try_iter().find_map(|m| match m {
                MuxMessage::VideoFormat(format) => Some(format),
                _ => None,
            })
        };
        let (Some(first), Some(second)) = (format(0), format(500)) else {
            return;
        };
        assert_eq!(first, second);
    }

    /// Two seconds of 1080p60 through the hardware encoder.
    #[test]
    fn encodes_1080p60_with_a_keyframe_each_second_and_no_reordering() {
        let (tx, rx) = mpsc::channel();
        let mut encoder = match VideoEncoder::new(1920, 1080, 60, 12_000_000, MuxSink::new(tx)) {
            Ok(encoder) => encoder,
            // Virtual machines may have no hardware encoder
            Err(error) if std::env::var_os("CI").is_some() => {
                eprintln!("skipped: {error}");
                return;
            }
            Err(error) => panic!("{error}"),
        };
        let step_us = 1_000_000 / 60;
        for n in 0..120 {
            encoder
                .encode(&frame(1920, 1080, n), 5_000_000 + n as i64 * step_us)
                .unwrap();
        }
        encoder.finish().unwrap();
        drop(encoder);

        let messages: Vec<MuxMessage> = rx.try_iter().collect();
        let MuxMessage::VideoFormat(format) = &messages[0] else {
            panic!("the format comes first: {:?}", messages[0]);
        };
        assert_eq!((format.width, format.height), (1920, 1080));
        assert_eq!(&format.avcc[..1], &[1]);
        assert_eq!(format.avcc[4], 0xff, "4-byte NAL lengths");
        assert_eq!(format.avcc[5] & 0x1f, 1, "one SPS");

        let packets: Vec<&Packet> = messages[1..]
            .iter()
            .map(|m| match m {
                MuxMessage::Video(p) => p,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(packets.len(), 120);
        let keyframes: Vec<usize> = (0..120).filter(|&i| packets[i].keyframe).collect();
        assert_eq!(keyframes, vec![0, 60]);
        for (n, packet) in packets.iter().enumerate() {
            assert_eq!(packet.pts_us, 5_000_000 + n as i64 * step_us, "frame {n}");
            // Length-prefixed NAL units that tile the access unit, no start codes
            let mut at = 0;
            while at < packet.data.len() {
                let length = u32::from_be_bytes(packet.data[at..at + 4].try_into().unwrap());
                at += 4 + length as usize;
            }
            assert_eq!(at, packet.data.len(), "frame {n} is whole NAL units");
        }
    }

    #[test]
    fn a_stamp_that_does_not_advance_drops_the_frame() {
        let (tx, rx) = mpsc::channel();
        let Ok(mut encoder) = VideoEncoder::new(640, 360, 30, 4_000_000, MuxSink::new(tx)) else {
            return;
        };
        let buffer = frame(640, 360, 0);
        encoder.encode(&buffer, 1_000).unwrap();
        encoder.encode(&buffer, 1_000).unwrap();
        encoder.encode(&buffer, 900).unwrap();
        encoder.finish().unwrap();
        drop(encoder);
        let video = rx
            .try_iter()
            .filter(|m| matches!(m, MuxMessage::Video(_)))
            .count();
        assert_eq!(video, 1);
    }
}
