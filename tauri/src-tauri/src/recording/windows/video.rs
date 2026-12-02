//! The window through Windows.Graphics.Capture, scaled and converted to NV12
//! by the D3D11 video processor, encoded by the GPU's H.264 Media Foundation
//! transform. One thread owns the device context and the encoder; the frame
//! pool's handler and the encoder's event queue post to it.
//!
//! Every frame Windows hands over costs the game a copy of its window, so the
//! pool has one buffer and the newest frame is held in it until the encoder
//! asks for input and the frame rate allows another: while a frame is held,
//! Windows copies nothing. A frame is converted only when it will be encoded.

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ::windows::Foundation::{TimeSpan, TypedEventHandler};
use ::windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
    GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use ::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use ::windows::Graphics::DirectX::DirectXPixelFormat;
use ::windows::Graphics::SizeInt32;
use ::windows::Win32::Foundation::{HMODULE, HWND, LUID, RECT};
use ::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEX2D_ARRAY_VPOV, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2DARRAY, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext1,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
};
use ::windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_RATIONAL,
};
use ::windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use ::windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFAttributes,
    IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFSample,
    IMFShutdown, IMFTransform, IMFVideoSampleAllocatorEx, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    METransformDrainComplete, METransformHaveOutput, METransformNeedInput,
    MF_E_SAMPLEALLOCATOR_EMPTY, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_LOW_LATENCY, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_SA_D3D11_BINDFLAGS, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateVideoSampleAllocatorEx, MFMediaType_Video, MFNominalRange_16_235,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnum2, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_UnconstrainedVBR,
    eAVEncH264VProfile_High,
};
use ::windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use ::windows::Win32::System::Variant::VARIANT;
use ::windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use ::windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use ::windows::Win32::UI::WindowsAndMessaging::IsWindow;
use ::windows::core::{GUID, IInspectable, Interface, PWSTR, Ref};

use super::aac::{sample_bytes, take_activates};
use super::clock::{Clock, Pacer, ticks_to_100ns};
use super::com::{Sendable, ensure_mta, fail, mf_startup};
use super::h264;
use super::system::{client_area_in_frame, take_pwstr, window_place};
use crate::recording::capture::{
    CaptureError, CaptureEvent, MuxSink, Packet, Quality, VideoFormat, WindowInfo,
};

type OnEvent = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

enum Msg {
    Frame(Direct3D11CaptureFrame),
    Encoder(u32),
    ItemClosed,
    Stop,
}

/// How long stop waits for the encoder to hand back its last frames.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
/// How often a recording logs where its frames went.
const TALLY_EVERY: Duration = Duration::from_secs(60);
/// Errors in a row before a capture gives up.
const MAX_FAILURES: u32 = 30;

pub struct Video {
    posts: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Video {
    pub fn start(
        window: &WindowInfo,
        quality: Quality,
        size: (u32, u32),
        t0: Instant,
        sink: MuxSink,
        on_event: OnEvent,
    ) -> Result<Self, CaptureError> {
        mf_startup()?;
        let (posts, inbox) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let window = window.clone();
        let handler_posts = posts.clone();
        let thread = std::thread::Builder::new()
            .name("bmt-video".into())
            .spawn(move || {
                ensure_mta();
                match Capture::open(&window, quality, size, t0, sink, handler_posts) {
                    Ok(mut capture) => {
                        let _ = ready.send(Ok(()));
                        capture.run(&inbox, &*on_event);
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                }
            })
            .map_err(|e| CaptureError(format!("start the video thread: {e}")))?;
        match started.recv() {
            Ok(Ok(())) => Ok(Self {
                posts,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                thread.join().ok();
                Err(e)
            }
            Err(_) => {
                thread.join().ok();
                Err(CaptureError("the video thread ended while starting".into()))
            }
        }
    }

    /// Stops capture, drains the encoder into the sink, releases everything.
    /// Safe to call twice.
    pub fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = self.posts.send(Msg::Stop);
            thread.join().ok();
        }
    }
}

/// `inner` fitted inside `outer`, aspect kept, centered, even sides.
pub fn fit_rect(inner: (u32, u32), outer: (u32, u32)) -> RECT {
    let (iw, ih) = (f64::from(inner.0.max(1)), f64::from(inner.1.max(1)));
    let (ow, oh) = (f64::from(outer.0), f64::from(outer.1));
    let scale = (ow / iw).min(oh / ih);
    let width = ((iw * scale).round() as i32 & !1).min(outer.0 as i32);
    let height = ((ih * scale).round() as i32 & !1).min(outer.1 as i32);
    let left = ((outer.0 as i32 - width) / 2) & !1;
    let top = ((outer.1 as i32 - height) / 2) & !1;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

/// The client area inside a captured frame of `content` pixels, or the whole
/// frame when the client area is unknown or falls outside it.
pub fn crop_rect(content: (u32, u32), client: Option<(i32, i32, u32, u32)>) -> RECT {
    let (cw, ch) = (content.0 as i32, content.1 as i32);
    let whole = RECT {
        left: 0,
        top: 0,
        right: cw,
        bottom: ch,
    };
    let Some((x, y, w, h)) = client else {
        return whole;
    };
    let rect = RECT {
        left: x.clamp(0, cw),
        top: y.clamp(0, ch),
        right: x.saturating_add(w as i32).clamp(0, cw),
        bottom: y.saturating_add(h as i32).clamp(0, ch),
    };
    if rect.right - rect.left < 2 || rect.bottom - rect.top < 2 {
        whole
    } else {
        rect
    }
}

fn set_codec(codec: &ICodecAPI, api: &GUID, value: VARIANT) -> bool {
    // SAFETY: the variant outlives the call
    unsafe { codec.SetValue(api, &value) }.is_ok()
}

fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

struct Processor {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: (u32, u32),
}

struct Encoder {
    transform: IMFTransform,
    codec: Option<ICodecAPI>,
    allocator: IMFVideoSampleAllocatorEx,
    input_id: u32,
    output_id: u32,
    name: String,
    /// NeedInput events not yet answered
    wanted: u32,
}

/// The newest frame, still in the pool's one buffer.
struct Held {
    frame: Direct3D11CaptureFrame,
    /// SystemRelativeTime, in 100 ns units
    time: i64,
    /// When the frame rate allows it to be encoded
    ready: Instant,
}

struct Capture {
    hwnd: HWND,
    out: (u32, u32),
    fps: u32,
    _manager: IMFDXGIDeviceManager,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    winrt_device: IDirect3DDevice,
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    pool_size: SizeInt32,
    crop: RECT,
    processor: Option<Processor>,
    encoder: Encoder,
    held: Option<Held>,
    pump: Option<JoinHandle<()>>,
    clock: Clock,
    pacer: Pacer,
    sink: MuxSink,
    last_pts_us: i64,
    last_key_us: Option<i64>,
    params: Option<(Vec<u8>, Vec<u8>)>,
    failures: u32,
    failed: bool,
    tally: Tally,
}

/// The app's own load at one moment, to log what a stretch of recording cost.
struct Usage {
    at: Instant,
    encoded: u64,
    process: Option<(Duration, u64)>,
}

impl Usage {
    fn now(encoded: u64) -> Self {
        Self {
            at: Instant::now(),
            encoded,
            process: crate::diagnostics::process_usage(),
        }
    }

    fn since(&self, earlier: &Usage) -> String {
        let seconds = (self.at - earlier.at).as_secs_f64().max(0.001);
        let fps = (self.encoded - earlier.encoded) as f64 / seconds;
        let mut line = format!("{fps:.1} fps encoded in the last {seconds:.0} s");
        if let (Some((cpu, memory)), Some((cpu_before, _))) = (self.process, earlier.process) {
            let share = (cpu.saturating_sub(cpu_before)).as_secs_f64() / seconds * 100.0;
            line.push_str(&format!(
                ", the app used {share:.0}% of a CPU core and {} MB",
                memory >> 20
            ));
        }
        line
    }
}

/// Where each frame the window delivered went, for the log.
#[derive(Default)]
struct Tally {
    arrived: u64,
    /// Held back by the frame rate cap before being encoded
    paced: u64,
    /// Every NV12 surface still with the encoder
    no_surface: u64,
    encoded: u64,
}

fn d3d_device() -> ::windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: the out-pointers are live locals
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device = device.ok_or_else(::windows::core::Error::empty)?;
    let context = context.ok_or_else(::windows::core::Error::empty)?;
    // The encoder works the device from its own threads
    // SAFETY: plain call
    let _ = unsafe {
        context
            .cast::<ID3D11Multithread>()?
            .SetMultithreadProtected(true)
    };
    Ok((device, context))
}

/// The first hardware H.264 encoder on the device's adapter, and its name.
fn find_encoder(
    adapter: LUID,
) -> Result<
    (
        ::windows::Win32::Media::MediaFoundation::IMFActivate,
        String,
    ),
    CaptureError,
> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut luid = adapter.LowPart.to_le_bytes().to_vec();
    luid.extend_from_slice(&adapter.HighPart.to_le_bytes());
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: every pointer is a live local; the array is taken below
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 1).map_err(fail("find the H.264 encoder"))?;
        let attributes = attributes.ok_or_else(|| CaptureError("no attribute store".into()))?;
        attributes
            .SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid)
            .map_err(fail("find the H.264 encoder"))?;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
            Some(&input),
            Some(&output),
            &attributes,
            &mut list,
            &mut count,
        )
        .map_err(fail("find the H.264 encoder"))?;
    }
    let activate = take_activates(list, count).into_iter().next().ok_or_else(|| {
        CaptureError(
            "This GPU has no hardware H.264 encoder, which recording needs (Media Foundation lists none)"
                .into(),
        )
    })?;
    let mut name = PWSTR::null();
    let mut len = 0;
    // SAFETY: the string is freed by take_pwstr
    let name = match unsafe {
        activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut len)
    } {
        Ok(()) => take_pwstr(name),
        Err(_) => "an unnamed hardware H.264 encoder".into(),
    };
    Ok((activate, name))
}

impl Encoder {
    fn new(
        manager: &IMFDXGIDeviceManager,
        adapter: LUID,
        out: (u32, u32),
        quality: Quality,
    ) -> Result<Self, CaptureError> {
        let (activate, name) = find_encoder(adapter)?;
        let fps = quality.fps();
        let bitrate = quality.bitrate(out.0, out.1);
        // SAFETY: plain COM calls on the new transform; the manager outlives it
        unsafe {
            let transform: IMFTransform = activate
                .ActivateObject()
                .map_err(fail("create the H.264 encoder"))?;
            let attributes = transform
                .GetAttributes()
                .map_err(fail("set up the H.264 encoder"))?;
            if attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
                return Err(CaptureError(format!(
                    "{name} isn't an asynchronous transform, which a hardware encoder must be"
                )));
            }
            attributes
                .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                .map_err(fail("unlock the H.264 encoder"))?;
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)
                .map_err(fail("give the H.264 encoder the GPU"))?;
            let mut inputs = [0];
            let mut outputs = [0];
            if transform.GetStreamIDs(&mut inputs, &mut outputs).is_err() {
                // E_NOTIMPL: fixed streams, numbered from zero
                (inputs, outputs) = ([0], [0]);
            }
            let codec = transform.cast::<ICodecAPI>().ok();
            let configure = |codec: &Option<ICodecAPI>| {
                if let Some(codec) = codec {
                    set_codec(codec, &CODECAPI_AVLowLatencyMode, true.into());
                    set_codec(
                        codec,
                        &CODECAPI_AVEncCommonRateControlMode,
                        (eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32).into(),
                    );
                    set_codec(codec, &CODECAPI_AVEncCommonMeanBitRate, bitrate.into());
                    set_codec(codec, &CODECAPI_AVEncMPVGOPSize, fps.into());
                    set_codec(codec, &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
                }
            };
            configure(&codec);

            let video_type = |subtype: &GUID| -> ::windows::core::Result<IMFMediaType> {
                let media = MFCreateMediaType()?;
                media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                media.SetUINT64(&MF_MT_FRAME_SIZE, pack(out.0, out.1))?;
                media.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
                media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                // BT.709 limited range, as the video processor writes it
                let _ = media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
                let _ = media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
                let _ = media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
                let _ = media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
                Ok(media)
            };
            let encoded = video_type(&MFVideoFormat_H264).map_err(fail("describe H.264"))?;
            encoded
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
                .and_then(|()| {
                    encoded.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
                })
                .map_err(fail("describe H.264"))?;
            transform
                .SetOutputType(outputs[0], &encoded, 0)
                .map_err(fail("set the H.264 output type"))?;
            let raw = video_type(&MFVideoFormat_NV12).map_err(fail("describe NV12"))?;
            transform
                .SetInputType(inputs[0], &raw, 0)
                .map_err(fail("set the H.264 input type"))?;
            // Some encoders reset their settings with the media types
            configure(&codec);

            let allocator = sample_allocator(manager, &raw)?;
            transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)
                .and_then(|()| transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0))
                .and_then(|()| transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0))
                .map_err(fail("start the H.264 encoder"))?;
            crate::log::info(format!(
                "recording: H.264 on {name}, {}x{} at {fps} fps, {bitrate} bit/s",
                out.0, out.1
            ));
            Ok(Self {
                transform,
                codec,
                allocator,
                input_id: inputs[0],
                output_id: outputs[0],
                name,
                wanted: 0,
            })
        }
    }
}

/// GPU NV12 surfaces the video processor writes and the encoder reads, each
/// back in the pool once the encoder lets go of it.
fn sample_allocator(
    manager: &IMFDXGIDeviceManager,
    raw: &IMFMediaType,
) -> Result<IMFVideoSampleAllocatorEx, CaptureError> {
    let try_flags = |flags: u32| -> ::windows::core::Result<IMFVideoSampleAllocatorEx> {
        // SAFETY: the out-pointer becomes the allocator's one reference
        unsafe {
            let mut raw_allocator = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw_allocator)?;
            let allocator = IMFVideoSampleAllocatorEx::from_raw(raw_allocator);
            allocator.SetDirectXManager(manager)?;
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or_else(::windows::core::Error::empty)?;
            attributes.SetUINT32(&MF_SA_D3D11_BINDFLAGS, flags)?;
            allocator.InitializeSampleAllocatorEx(4, 12, &attributes, raw)?;
            Ok(allocator)
        }
    };
    let target = D3D11_BIND_RENDER_TARGET.0 as u32;
    try_flags(target | D3D11_BIND_VIDEO_ENCODER.0 as u32)
        .or_else(|_| try_flags(target))
        .map_err(fail("allocate the encoder's input surfaces"))
}

/// Forwards the encoder's events until it drains or shuts down.
fn pump(events: Sendable<IMFMediaEventGenerator>, posts: Sender<Msg>) -> Option<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("bmt-video-events".into())
        .spawn(move || {
            ensure_mta();
            let events = events;
            loop {
                // SAFETY: blocks until an event or shutdown; the generator is
                // free-threaded
                let Ok(event) =
                    (unsafe { events.0.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) })
                else {
                    return;
                };
                // SAFETY: plain query
                let kind = unsafe { event.GetType() }.unwrap_or(0);
                if posts.send(Msg::Encoder(kind)).is_err()
                    || kind == METransformDrainComplete.0 as u32
                {
                    return;
                }
            }
        })
        .ok()
}

impl Capture {
    fn open(
        window: &WindowInfo,
        quality: Quality,
        out: (u32, u32),
        t0: Instant,
        sink: MuxSink,
        posts: Sender<Msg>,
    ) -> Result<Self, CaptureError> {
        let hwnd = HWND(window.id as *mut _);
        let fps = quality.fps();
        let (device, context) = d3d_device().map_err(fail("create the D3D11 device"))?;
        // SAFETY: plain COM and WinRT calls on objects created here
        unsafe {
            let video_device: ID3D11VideoDevice =
                device.cast().map_err(fail("open the video processor"))?;
            let video_context: ID3D11VideoContext1 =
                context.cast().map_err(fail("open the video processor"))?;
            let dxgi: IDXGIDevice = device.cast().map_err(fail("read the GPU"))?;
            let adapter_desc = dxgi
                .GetAdapter()
                .and_then(|a| a.GetDesc())
                .map_err(fail("read the GPU"))?;
            let adapter = adapter_desc.AdapterLuid;
            let gpu_len = adapter_desc
                .Description
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(adapter_desc.Description.len());
            let gpu = String::from_utf16_lossy(&adapter_desc.Description[..gpu_len]);
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)
                .map_err(fail("share the GPU with Media Foundation"))?;
            let manager: IMFDXGIDeviceManager =
                manager.ok_or_else(|| CaptureError("no device manager".into()))?;
            manager
                .ResetDevice(&device, token)
                .map_err(fail("share the GPU with Media Foundation"))?;
            let encoder = Encoder::new(&manager, adapter, out, quality)?;

            let winrt_device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
                .and_then(|d: IInspectable| d.cast())
                .map_err(fail("share the GPU with window capture"))?;
            let interop =
                ::windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                    .map_err(fail("open window capture"))?;
            let item: GraphicsCaptureItem = interop
                .CreateForWindow(hwnd)
                .map_err(fail("capture the window"))?;
            let pool_size = item.Size().map_err(fail("capture the window"))?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                1,
                pool_size,
            )
            .map_err(fail("capture the window"))?;
            let session = pool
                .CreateCaptureSession(&item)
                .map_err(fail("capture the window"))?;
            let pacer = Pacer::new(fps);
            // Each of these is missing on some Windows builds; capture works
            // without them
            let _ = session.SetIsCursorCaptureEnabled(true);
            let _ =
                GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
                    .and_then(|request| request.join());
            let border_off = session.SetIsBorderRequired(false).is_ok();
            let capped = session
                .SetMinUpdateInterval(TimeSpan {
                    Duration: pacer.interval() * 3 / 4,
                })
                .is_ok();
            // What this Windows lets capture skip; older builds draw a border
            // over the game and hand over a frame at every refresh
            crate::log::info(format!(
                "recording: window capture on {gpu} with {}, {}; {}",
                if border_off { "no border" } else { "a border" },
                if capped {
                    "frames capped by Windows"
                } else {
                    "frames at every refresh"
                },
                window_place(hwnd).unwrap_or_else(|| "the game's display is unknown".into()),
            ));

            let frames = posts.clone();
            pool.FrameArrived(
                &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                    move |pool: Ref<Direct3D11CaptureFramePool>, _| {
                        if let Some(pool) = pool.as_ref()
                            && let Ok(frame) = pool.TryGetNextFrame()
                        {
                            let _ = frames.send(Msg::Frame(frame));
                        }
                        Ok(())
                    },
                ),
            )
            .map_err(fail("capture the window"))?;
            let closed = posts.clone();
            item.Closed(
                &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                    let _ = closed.send(Msg::ItemClosed);
                    Ok(())
                }),
            )
            .map_err(fail("capture the window"))?;

            let events: IMFMediaEventGenerator = encoder
                .transform
                .cast()
                .map_err(fail("listen to the H.264 encoder"))?;
            let pump = pump(Sendable(events), posts);

            let mut frequency = 0;
            let mut now = 0;
            QueryPerformanceFrequency(&mut frequency).map_err(fail("read the clock"))?;
            QueryPerformanceCounter(&mut now).map_err(fail("read the clock"))?;
            let clock = Clock::new(ticks_to_100ns(now, frequency), t0.elapsed());

            session
                .StartCapture()
                .map_err(fail("start window capture"))?;
            let crop = crop_rect(
                (pool_size.Width as u32, pool_size.Height as u32),
                client_area_in_frame(hwnd),
            );
            Ok(Self {
                hwnd,
                out,
                fps,
                _manager: manager,
                video_device,
                video_context,
                winrt_device,
                _item: item,
                pool,
                session,
                pool_size,
                crop,
                processor: None,
                encoder,
                held: None,
                pump,
                clock,
                pacer,
                sink,
                last_pts_us: -1,
                last_key_us: None,
                params: None,
                failures: 0,
                failed: false,
                tally: Tally::default(),
            })
        }
    }

    fn run(&mut self, inbox: &Receiver<Msg>, on_event: &(dyn Fn(CaptureEvent) + Send + Sync)) {
        let mut closed = false;
        let mut checked = Instant::now();
        let mut reported = Instant::now();
        let mut last = Usage::now(self.tally.encoded);
        let mut draining: Option<Instant> = None;
        loop {
            match inbox.recv_timeout(self.idle_wait()) {
                Ok(Msg::Frame(frame)) => {
                    if draining.is_none() && !self.failed {
                        let result = self.hold(frame);
                        self.count(result, on_event);
                    } else {
                        let _ = frame.Close();
                    }
                }
                Ok(Msg::Encoder(kind)) => {
                    if kind == METransformNeedInput.0 as u32 {
                        self.encoder.wanted += 1;
                    } else if kind == METransformHaveOutput.0 as u32 {
                        let result = self.on_output();
                        self.count(result, on_event);
                    } else if kind == METransformDrainComplete.0 as u32 && draining.is_some() {
                        break;
                    }
                }
                Ok(Msg::ItemClosed) => {
                    if !closed {
                        closed = true;
                        on_event(CaptureEvent::WindowClosed);
                    }
                }
                Ok(Msg::Stop) => {
                    if draining.is_none() {
                        draining = Some(Instant::now());
                        self.begin_drain();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if draining.is_none()
                && !self.failed
                && let Some(result) = self.feed()
            {
                self.count(result, on_event);
            }
            // A recording cut short never logs its stop: count it as it goes
            if reported.elapsed() >= TALLY_EVERY {
                reported = Instant::now();
                let now = Usage::now(self.tally.encoded);
                crate::log::info(format!(
                    "recording: so far {}; {}",
                    self.tally_line(),
                    now.since(&last)
                ));
                last = now;
            }
            if !closed && checked.elapsed() >= Duration::from_secs(1) {
                checked = Instant::now();
                // SAFETY: plain query; a stale handle answers false
                if !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                    closed = true;
                    on_event(CaptureEvent::WindowClosed);
                }
            }
            if draining.is_some_and(|since| since.elapsed() > DRAIN_TIMEOUT) {
                crate::log::warn("recording: the H.264 encoder didn't finish draining");
                break;
            }
        }
        self.shut_down(draining.is_some());
    }

    /// Too many errors in a row end the capture with one Failed event.
    fn count(
        &mut self,
        result: Result<(), CaptureError>,
        on_event: &(dyn Fn(CaptureEvent) + Send + Sync),
    ) {
        match result {
            Ok(()) => self.failures = 0,
            Err(e) => {
                self.failures += 1;
                if self.failures == 1 {
                    crate::log::warn(format!("recording: {e}"));
                }
                if self.failures >= MAX_FAILURES && !self.failed {
                    self.failed = true;
                    // Nothing is encoded any more: give the pool back
                    self.let_go();
                    on_event(CaptureEvent::Failed(e.0));
                }
            }
        }
    }

    /// How long the loop may sleep: until the held frame is due when the
    /// encoder is waiting for it, else a while.
    fn idle_wait(&self) -> Duration {
        match &self.held {
            Some(held) if self.encoder.wanted > 0 => {
                held.ready.saturating_duration_since(Instant::now())
            }
            _ => Duration::from_millis(250),
        }
    }

    /// Keeps a new frame in the pool until [`Self::feed`] encodes it.
    fn hold(&mut self, frame: Direct3D11CaptureFrame) -> Result<(), CaptureError> {
        self.tally.arrived += 1;
        let time = match frame.SystemRelativeTime() {
            Ok(time) => time.Duration,
            Err(e) => {
                let _ = frame.Close();
                return Err(fail("read a frame")(e));
            }
        };
        let early = self.pacer.early_by(time);
        if early > 0 {
            self.tally.paced += 1;
        }
        let ready = Instant::now() + Duration::from_nanos(early as u64 * 100);
        // The pool has one buffer, so a frame is never held twice; a frame
        // from before a resize is let go
        if let Some(old) = self.held.replace(Held { frame, time, ready }) {
            let _ = old.frame.Close();
        }
        Ok(())
    }

    /// Gives the held frame's buffer back to the pool unencoded.
    fn let_go(&mut self) {
        if let Some(held) = self.held.take() {
            let _ = held.frame.Close();
        }
    }

    /// Encodes the held frame once the encoder wants input and the frame rate
    /// allows it, then lets Windows fill the pool again. None when there was
    /// nothing to do.
    fn feed(&mut self) -> Option<Result<(), CaptureError>> {
        if self.encoder.wanted == 0 {
            return None;
        }
        if self.held.as_ref()?.ready > Instant::now() {
            return None;
        }
        let held = self.held.take()?;
        let result = self.encode_frame(&held.frame, held.time);
        let _ = held.frame.Close();
        Some(result)
    }

    fn encode_frame(
        &mut self,
        frame: &Direct3D11CaptureFrame,
        time: i64,
    ) -> Result<(), CaptureError> {
        self.pacer.take(time);
        let content = frame.ContentSize().map_err(fail("read a frame"))?;
        if content != self.pool_size && content.Width > 0 && content.Height > 0 {
            // The window was resized: capture at its new size, scale into the
            // output size the recording started with
            self.pool
                .Recreate(
                    &self.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    1,
                    content,
                )
                .map_err(fail("follow the window's new size"))?;
            self.pool_size = content;
            self.crop = crop_rect(
                (content.Width as u32, content.Height as u32),
                client_area_in_frame(self.hwnd),
            );
        }
        // SAFETY: plain COM calls on the frame's surface
        let texture: ID3D11Texture2D = unsafe {
            frame
                .Surface()
                .and_then(|surface| surface.cast::<IDirect3DDxgiInterfaceAccess>())
                .and_then(|access| access.GetInterface())
                .map_err(fail("read a frame"))?
        };
        let Some(sample) = self.convert(&texture)? else {
            // Every surface is still with the encoder: this frame is dropped
            self.tally.no_surface += 1;
            return Ok(());
        };
        let mut pts_us = self.clock.micros(time).max(0);
        if pts_us <= self.last_pts_us {
            pts_us = self.last_pts_us + 1;
        }
        self.last_pts_us = pts_us;
        // SAFETY: plain attribute writes on our own sample
        unsafe {
            sample
                .SetSampleTime(pts_us * 10)
                .and_then(|()| sample.SetSampleDuration(10_000_000 / i64::from(self.fps)))
                .map_err(fail("stamp a frame"))?;
        }
        self.encoder.wanted -= 1;
        self.submit(&sample, pts_us)
    }

    fn submit(&mut self, sample: &IMFSample, pts_us: i64) -> Result<(), CaptureError> {
        // A window that paints slower than the frame rate stretches the GOP
        // past a second; a keyframe is forced to keep every second cuttable
        let interval_us = 1_000_000 / i64::from(self.fps);
        if let (Some(codec), Some(last)) = (&self.encoder.codec, self.last_key_us)
            && pts_us - last > 1_000_000 + interval_us
        {
            set_codec(codec, &CODECAPI_AVEncVideoForceKeyFrame, 1u32.into());
            self.last_key_us = Some(pts_us);
        }
        // SAFETY: plain COM call; the encoder asked for input
        unsafe {
            self.encoder
                .transform
                .ProcessInput(self.encoder.input_id, sample, 0)
        }
        .map_err(fail("encode a frame"))
    }

    /// The frame scaled into a fresh NV12 surface, or none when the pool is
    /// empty.
    fn convert(&mut self, texture: &ID3D11Texture2D) -> Result<Option<IMFSample>, CaptureError> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the out-pointer is a live local
        unsafe { texture.GetDesc(&mut desc) };
        if self.processor.as_ref().map(|p| p.input) != Some((desc.Width, desc.Height)) {
            self.processor = Some(self.new_processor(desc.Width, desc.Height)?);
        }
        let processor = self.processor.as_ref().expect("processor");
        // SAFETY: plain COM and D3D11 calls on objects this capture owns; the
        // stream's view reference is released after the blit
        unsafe {
            let sample = match self.encoder.allocator.AllocateSample() {
                Ok(sample) => sample,
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                Err(e) => return Err(fail("allocate a frame")(e)),
            };
            let buffer: IMFDXGIBuffer = sample
                .GetBufferByIndex(0)
                .and_then(|b| b.cast())
                .map_err(fail("allocate a frame"))?;
            let mut raw = std::ptr::null_mut();
            buffer
                .GetResource(&ID3D11Texture2D::IID, &mut raw)
                .map_err(fail("allocate a frame"))?;
            let target = ID3D11Texture2D::from_raw(raw);
            let slice = buffer.GetSubresourceIndex().unwrap_or(0);
            let mut target_desc = D3D11_TEXTURE2D_DESC::default();
            target.GetDesc(&mut target_desc);
            let output_desc = if target_desc.ArraySize > 1 {
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2DArray: D3D11_TEX2D_ARRAY_VPOV {
                            MipSlice: 0,
                            FirstArraySlice: slice,
                            ArraySize: 1,
                        },
                    },
                }
            } else {
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                }
            };
            let mut output_view = None;
            self.video_device
                .CreateVideoProcessorOutputView(
                    &target,
                    &processor.enumerator,
                    &output_desc,
                    Some(&mut output_view),
                )
                .map_err(fail("scale a frame"))?;
            let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut input_view = None;
            self.video_device
                .CreateVideoProcessorInputView(
                    texture,
                    &processor.enumerator,
                    &input_desc,
                    Some(&mut input_view),
                )
                .map_err(fail("scale a frame"))?;
            let crop = crop_rect((desc.Width, desc.Height), Some(rect_area(self.crop)));
            let dest = fit_rect(
                (
                    (crop.right - crop.left) as u32,
                    (crop.bottom - crop.top) as u32,
                ),
                self.out,
            );
            let context = &self.video_context;
            let vp = &processor.processor;
            context.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&crop));
            context.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&dest));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input_view),
                ..Default::default()
            };
            let result = context.VideoProcessorBlt(
                vp,
                output_view.as_ref(),
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result.map_err(fail("scale a frame"))?;
            Ok(Some(sample))
        }
    }

    fn new_processor(&self, width: u32, height: u32) -> Result<Processor, CaptureError> {
        let rate = DXGI_RATIONAL {
            Numerator: self.fps,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: rate,
            OutputWidth: self.out.0,
            OutputHeight: self.out.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: plain D3D11 calls on objects this capture owns
        unsafe {
            let enumerator = self
                .video_device
                .CreateVideoProcessorEnumerator(&desc)
                .map_err(fail("set up the video processor"))?;
            let processor = self
                .video_device
                .CreateVideoProcessor(&enumerator, 0)
                .map_err(fail("set up the video processor"))?;
            let context = &self.video_context;
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            let full = RECT {
                left: 0,
                top: 0,
                right: self.out.0 as i32,
                bottom: self.out.1 as i32,
            };
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&full));
            // Letterbox bars, when the window's shape changes, are black
            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    RGBA: D3D11_VIDEO_COLOR_RGBA {
                        R: 0.0,
                        G: 0.0,
                        B: 0.0,
                        A: 1.0,
                    },
                },
            };
            context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            Ok(Processor {
                enumerator,
                processor,
                input: (width, height),
            })
        }
    }

    fn on_output(&mut self) -> Result<(), CaptureError> {
        let transform = &self.encoder.transform;
        let output_id = self.encoder.output_id;
        // SAFETY: the output buffer struct owns its sample and events, both
        // taken back out after the call
        let (result, sample) = unsafe {
            let info = transform
                .GetOutputStreamInfo(output_id)
                .map_err(fail("read the encoder's output"))?;
            let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
                | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
            let sample = if info.dwFlags & provides != 0 {
                None
            } else {
                let sample = MFCreateSample().map_err(fail("read the encoder's output"))?;
                let buffer = MFCreateMemoryBuffer(info.cbSize.max(4 << 20))
                    .map_err(fail("read the encoder's output"))?;
                sample
                    .AddBuffer(&buffer)
                    .map_err(fail("read the encoder's output"))?;
                Some(sample)
            };
            let mut output = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: output_id,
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
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // SAFETY: plain COM calls renegotiating the output type
                return unsafe {
                    transform
                        .GetOutputAvailableType(output_id, 0)
                        .and_then(|media| transform.SetOutputType(output_id, &media, 0))
                }
                .map_err(fail("follow the encoder's format change"));
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
            Err(e) => return Err(fail("read the encoder's output")(e)),
            Ok(()) => {}
        }
        let Some(sample) = sample else {
            return Ok(());
        };
        // SAFETY: plain query on the encoder's sample
        let pts_us = unsafe { sample.GetSampleTime() }.unwrap_or(0) / 10;
        let bytes = sample_bytes(&sample).map_err(fail("read the encoder's output"))?;
        self.emit(pts_us, &bytes);
        Ok(())
    }

    /// Sends one access unit, after its format when the parameter sets are new.
    fn emit(&mut self, pts_us: i64, annex_b: &[u8]) {
        let unit = h264::access_unit(annex_b);
        let params = match (unit.sps, unit.pps) {
            (Some(sps), Some(pps)) => Some((sps, pps)),
            _ if self.params.is_none() => self.sequence_header(),
            _ => None,
        };
        if let Some((sps, pps)) = params
            && self.params.as_ref() != Some(&(sps.clone(), pps.clone()))
        {
            match h264::avcc_record(&sps, &pps) {
                Some(avcc) => {
                    self.sink.video_format(VideoFormat {
                        width: self.out.0,
                        height: self.out.1,
                        avcc,
                    });
                    self.params = Some((sps, pps));
                }
                None => crate::log::warn("recording: the encoder wrote an unreadable SPS"),
            }
        }
        // Nothing decodes before the first parameter sets
        if self.params.is_none() || unit.data.is_empty() {
            return;
        }
        if unit.keyframe {
            self.last_key_us = Some(pts_us);
        }
        self.tally.encoded += 1;
        self.sink.video(Packet {
            pts_us,
            keyframe: unit.keyframe,
            data: unit.data,
        });
    }

    /// The parameter sets from the output type, for an encoder that keeps
    /// them out of band.
    fn sequence_header(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        // SAFETY: plain attribute reads into a buffer of the size asked
        let header = unsafe {
            let media = self
                .encoder
                .transform
                .GetOutputCurrentType(self.encoder.output_id)
                .ok()?;
            let size = media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
            let mut header = vec![0; size as usize];
            media
                .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)
                .ok()?;
            header
        };
        let unit = h264::access_unit(&header);
        Some((unit.sps?, unit.pps?))
    }

    fn begin_drain(&mut self) {
        self.let_go();
        let _ = self.session.Close();
        let _ = self.pool.Close();
        let transform = &self.encoder.transform;
        // SAFETY: plain COM calls
        unsafe {
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
    }

    fn shut_down(&mut self, drained: bool) {
        self.let_go();
        let _ = self.session.Close();
        let _ = self.pool.Close();
        let transform = &self.encoder.transform;
        // SAFETY: plain COM calls; shutdown ends the event pump's wait
        let shut = unsafe {
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            transform
                .cast::<IMFShutdown>()
                .and_then(|shutdown| shutdown.Shutdown())
                .is_ok()
        };
        if let Some(pump) = self.pump.take()
            && (drained || shut)
        {
            pump.join().ok();
        }
        crate::log::info(format!(
            "recording: {} stopped: {}",
            self.encoder.name,
            self.tally_line()
        ));
    }

    fn tally_line(&self) -> String {
        let t = &self.tally;
        format!(
            "the window delivered {} frames, {} encoded, {} held back for the frame rate, {} with no free surface",
            t.arrived, t.encoded, t.paced, t.no_surface
        )
    }
}

fn rect_area(rect: RECT) -> (i32, i32, u32, u32) {
    (
        rect.left,
        rect.top,
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn fit_fills_a_same_shape_output() {
        assert_eq!(fit_rect((2560, 1440), (1920, 1080)), rect(0, 0, 1920, 1080));
        assert_eq!(fit_rect((1920, 1080), (1920, 1080)), rect(0, 0, 1920, 1080));
    }

    #[test]
    fn fit_letterboxes_a_new_shape() {
        // Resized to 4:3 inside a 16:9 recording: bars left and right
        assert_eq!(fit_rect((1024, 768), (1280, 720)), rect(160, 0, 1120, 720));
        // Resized wider: bars top and bottom
        assert_eq!(fit_rect((2560, 720), (1280, 720)), rect(0, 180, 1280, 540));
    }

    #[test]
    fn crop_keeps_the_client_area_inside_the_frame() {
        // A windowed game: 1 px border and a 31 px title bar around 1280x720
        assert_eq!(
            crop_rect((1282, 752), Some((1, 31, 1280, 720))),
            rect(1, 31, 1281, 751)
        );
        // Borderless: the client area is the frame
        assert_eq!(
            crop_rect((1920, 1080), Some((0, 0, 1920, 1080))),
            rect(0, 0, 1920, 1080)
        );
        // Larger than the frame (mid-resize): clamped
        assert_eq!(
            crop_rect((800, 600), Some((0, 0, 1024, 768))),
            rect(0, 0, 800, 600)
        );
        // Unknown or empty: the whole frame
        assert_eq!(crop_rect((800, 600), None), rect(0, 0, 800, 600));
        assert_eq!(
            crop_rect((800, 600), Some((900, 0, 10, 10))),
            rect(0, 0, 800, 600)
        );
    }
}
