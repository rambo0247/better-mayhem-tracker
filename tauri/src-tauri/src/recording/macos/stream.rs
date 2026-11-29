//! A ScreenCaptureKit stream: shareable content in, sample buffers out on a
//! private queue. Nothing here panics across the framework boundary.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType,
};

use crate::recording::capture::CaptureError;

const WAIT: Duration = Duration::from_secs(10);

type OnBuffer = Box<dyn Fn(&CMSampleBuffer, SCStreamOutputType) + Send + Sync>;
type OnStop = Box<dyn Fn(String) + Send + Sync>;

pub struct Callbacks {
    pub on_buffer: OnBuffer,
    /// The stream ended on its own, with the framework's description.
    pub on_stop: OnStop,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "BmtStreamHandler"]
    #[ivars = Callbacks]
    struct Handler;

    unsafe impl NSObjectProtocol for Handler {}

    unsafe impl SCStreamOutput for Handler {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            let _ = catch_unwind(AssertUnwindSafe(|| (self.ivars().on_buffer)(sample, kind)));
        }
    }

    unsafe impl SCStreamDelegate for Handler {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            let message = error.localizedDescription().to_string();
            let _ = catch_unwind(AssertUnwindSafe(|| (self.ivars().on_stop)(message)));
        }
    }
);

impl Handler {
    fn new(callbacks: Callbacks) -> Retained<Self> {
        let this = Self::alloc().set_ivars(callbacks);
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }
}

/// A moved-across-threads wrapper for framework objects that are documented
/// thread safe and used here only through their own methods.
struct Handoff<T>(T);
// SAFETY: see above; used for ScreenCaptureKit and AVFoundation objects
unsafe impl<T> Send for Handoff<T> {}

pub struct Stream {
    stream: Retained<SCStream>,
    stopped: AtomicBool,
    _handler: Retained<Handler>,
    _queue: DispatchRetained<DispatchQueue>,
}

// SAFETY: SCStream's start and stop calls may be made from any thread
unsafe impl Send for Stream {}

/// The current shareable content: windows, displays and applications.
pub fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the pointers are the framework's for the call; retained to outlive it
            let result = match unsafe { Retained::retain(content) } {
                Some(content) => Ok(Handoff(content)),
                None => Err(describe(error)),
            };
            let _ = tx.send(result);
        },
    );
    // SAFETY: the block is a valid completion handler
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
    match rx.recv_timeout(WAIT) {
        Ok(Ok(Handoff(content))) => Ok(content),
        Ok(Err(message)) => Err(CaptureError(format!(
            "Could not list what can be captured: {message}. Check that Screen Recording is allowed."
        ))),
        Err(_) => Err(CaptureError(
            "Timed out listing what can be captured".into(),
        )),
    }
}

fn describe(error: *mut NSError) -> String {
    // SAFETY: a non-null error is valid for the call
    match unsafe { error.as_ref() } {
        Some(error) => error.localizedDescription().to_string(),
        None => "no reason given".into(),
    }
}

/// Waits for a ScreenCaptureKit completion handler that reports an error.
fn wait(what: &str, call: impl FnOnce(&RcBlock<dyn Fn(*mut NSError)>)) -> Result<(), CaptureError> {
    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(move |error: *mut NSError| {
        let _ = tx.send(if error.is_null() {
            Ok(())
        } else {
            Err(describe(error))
        });
    });
    call(&block);
    match rx.recv_timeout(WAIT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => Err(CaptureError(format!("{what}: {message}"))),
        Err(_) => Err(CaptureError(format!("{what}: timed out"))),
    }
}

impl Stream {
    /// Starts capturing `filter` as `config` says, delivering the `outputs` to
    /// `callbacks`.
    pub fn start(
        filter: &SCContentFilter,
        config: &SCStreamConfiguration,
        outputs: &[SCStreamOutputType],
        callbacks: Callbacks,
    ) -> Result<Self, CaptureError> {
        let handler = Handler::new(callbacks);
        let queue = DispatchQueue::new("better-mayhem-tracker.capture", None);
        let delegate = ProtocolObject::<dyn SCStreamDelegate>::from_ref(&*handler);
        let output = ProtocolObject::<dyn SCStreamOutput>::from_ref(&*handler);
        // SAFETY: the filter and configuration are valid, and the handler is
        // kept alive by `Stream`
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                filter,
                config,
                Some(delegate),
            )
        };
        for kind in outputs {
            // SAFETY: the handler implements SCStreamOutput, and `queue` is a serial queue
            unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(output, *kind, Some(&queue))
            }
            .map_err(|e| {
                CaptureError(format!(
                    "Adding a capture output: {}",
                    e.localizedDescription()
                ))
            })?;
        }
        wait("Starting the capture", |block| {
            // SAFETY: the block is a valid completion handler
            unsafe { stream.startCaptureWithCompletionHandler(Some(block)) }
        })?;
        Ok(Self {
            stream,
            stopped: AtomicBool::new(false),
            _handler: handler,
            _queue: queue,
        })
    }

    /// Stops the stream. Safe to call twice.
    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = wait("Stopping the capture", |block| {
            // SAFETY: the block is a valid completion handler
            unsafe { self.stream.stopCaptureWithCompletionHandler(Some(block)) }
        });
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}
