//! COM and Media Foundation setup every capture thread shares.

use std::sync::OnceLock;

use ::windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
use ::windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use crate::recording::capture::CaptureError;

struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with the CoInitializeEx that succeeded on this thread
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static APARTMENT: Apartment = {
        // SAFETY: no reserved pointer; the thread-local's drop balances it
        // when the thread ends
        Apartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    };
}

/// Joins this thread to the multithreaded apartment for the rest of its life.
/// A thread already in a single-threaded one (the app's main thread) keeps it:
/// the objects used here are free-threaded either way.
pub fn ensure_mta() {
    APARTMENT.with(|_| ());
}

/// Media Foundation, started once for the process and never shut down.
pub fn mf_startup() -> Result<(), CaptureError> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    STARTED
        .get_or_init(|| {
            // SAFETY: plain call; MFShutdown is never called
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
                .map_err(|e| format!("start Media Foundation: {e}"))
        })
        .clone()
        .map_err(CaptureError)
}

/// A COM pointer moved to another thread. Every object wrapped here lives in
/// the multithreaded apartment or is free-threaded, so its methods may be
/// called from any thread; each wrapper is used by one thread at a time.
pub struct Sendable<T>(pub T);

// SAFETY: see the type's comment
unsafe impl<T> Send for Sendable<T> {}

/// Maps a Windows error into a capture error that says what failed.
pub fn fail(context: &'static str) -> impl Fn(::windows::core::Error) -> CaptureError {
    move |error| CaptureError(format!("{context}: {error}"))
}
