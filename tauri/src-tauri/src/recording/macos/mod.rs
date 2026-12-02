//! macOS capture: ScreenCaptureKit for the game window and per-app audio,
//! VideoToolbox for H.264, AudioToolbox for AAC, AVFoundation for the mic.

mod aac;
mod audio;
pub mod keys;
mod session;
mod stream;
mod video;
mod windows;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSBundle, NSOperatingSystemVersion, NSProcessInfo, ns_string};

use super::capture::{
    AacEncoder, ActiveCapture, AudioDevice, Capabilities, CaptureError, PermissionState, Recorder,
    StartRequest, WindowInfo,
};
use super::permissions::Grant;

/// ScreenCaptureKit audio, which recording needs, arrived in macOS 13.
const MIN_MACOS: isize = 13;
/// How long to wait for the user to answer the microphone prompt.
const MIC_PROMPT_WAIT: Duration = Duration::from_secs(120);

/// This process asked for Screen Recording at least once.
static SCREEN_ASKED: AtomicBool = AtomicBool::new(false);

pub fn recorder() -> Arc<dyn Recorder> {
    Arc::new(MacRecorder)
}

struct MacRecorder;

fn at_least_macos(major: isize) -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: 0,
        patchVersion: 0,
    })
}

fn supported() -> bool {
    at_least_macos(MIN_MACOS)
}

fn screen_state() -> PermissionState {
    if CGPreflightScreenCaptureAccess() {
        PermissionState::Granted
    } else if SCREEN_ASKED.load(Ordering::SeqCst) {
        PermissionState::Denied
    } else {
        PermissionState::NotDetermined
    }
}

/// macOS ends a process that touches the microphone without saying why in
/// its Info.plist. The app bundle carries the reason; a bare debug binary
/// doesn't, and must never ask.
pub(super) fn mic_usage_declared() -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription"))
        .is_some()
}

fn mic_state() -> PermissionState {
    if !mic_usage_declared() {
        return PermissionState::Unsupported;
    }
    let Some(media) = (unsafe { AVMediaTypeAudio }) else {
        return PermissionState::Unsupported;
    };
    // SAFETY: a plain status read
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) } {
        AVAuthorizationStatus::Authorized => PermissionState::Granted,
        AVAuthorizationStatus::NotDetermined => PermissionState::NotDetermined,
        _ => PermissionState::Denied,
    }
}

impl Recorder for MacRecorder {
    fn find_window(&self, title: &str) -> Result<Option<WindowInfo>, CaptureError> {
        windows::find(title)
    }

    fn start(&self, request: StartRequest) -> Result<Box<dyn ActiveCapture>, CaptureError> {
        if !supported() {
            return Err(CaptureError(
                self.capabilities().unsupported_reason.unwrap_or_default(),
            ));
        }
        session::start(request)
    }

    fn new_aac_encoder(&self) -> Result<Box<dyn AacEncoder>, CaptureError> {
        Ok(Box::new(aac::Aac::new()?))
    }

    fn capabilities(&self) -> Capabilities {
        if !supported() {
            let reason = format!("Recording needs macOS {MIN_MACOS} or newer");
            return Capabilities {
                screen: PermissionState::Unsupported,
                microphone: PermissionState::Unsupported,
                keyboard: PermissionState::Unsupported,
                desktop_audio: false,
                desktop_audio_reason: Some(reason.clone()),
                supported: false,
                unsupported_reason: Some(reason),
            };
        }
        Capabilities {
            screen: screen_state(),
            microphone: mic_state(),
            keyboard: keys::access(),
            desktop_audio: true,
            desktop_audio_reason: None,
            supported: true,
            unsupported_reason: None,
        }
    }

    fn request_screen_permission(&self) -> PermissionState {
        SCREEN_ASKED.store(true, Ordering::SeqCst);
        CGRequestScreenCaptureAccess();
        screen_state()
    }

    fn request_keyboard_permission(&self) -> PermissionState {
        keys::request_access()
    }

    /// An entry an older build left in the privacy list still reads as
    /// allowed in System Settings, but no longer matches this build, and
    /// macOS neither prompts nor accepts the switch while it is there.
    fn forget_grant(&self, grant: Grant) {
        let service = match grant {
            Grant::Screen => "ScreenCapture",
            Grant::Microphone => "Microphone",
            Grant::Keyboard => "ListenEvent",
        };
        // A bare debug binary has no bundle id, and so no entry
        let Some(id) = NSBundle::mainBundle().bundleIdentifier() else {
            return;
        };
        let id = id.to_string();
        match std::process::Command::new("/usr/bin/tccutil")
            .args(["reset", service, &id])
            .output()
        {
            Ok(out) if out.status.success() => {
                crate::log::info(format!("Cleared the old {service} entry for {id}"));
            }
            Ok(out) => crate::log::warn(format!(
                "Clearing the old {service} entry failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => crate::log::warn(format!("tccutil didn't run: {err}")),
        }
    }

    fn request_microphone_permission(&self) -> PermissionState {
        if !mic_usage_declared() {
            return PermissionState::Unsupported;
        }
        let Some(media) = (unsafe { AVMediaTypeAudio }) else {
            return PermissionState::Unsupported;
        };
        let (tx, rx) = mpsc::channel();
        let answered = RcBlock::new(move |_granted: Bool| {
            let _ = tx.send(());
        });
        // SAFETY: the block is a valid completion handler
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &answered) };
        let _ = rx.recv_timeout(MIC_PROMPT_WAIT);
        mic_state()
    }

    fn mic_devices(&self) -> Vec<AudioDevice> {
        audio::devices()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_report_this_system() {
        let caps = recorder().capabilities();
        assert!(caps.supported && caps.desktop_audio);
        assert!(caps.unsupported_reason.is_none());
        // Never asked in this process: not granted means not determined
        assert!(matches!(
            caps.screen,
            PermissionState::Granted | PermissionState::NotDetermined
        ));
        assert!(!matches!(caps.microphone, PermissionState::Unsupported));
    }

    #[test]
    fn find_window_says_why_when_titles_are_hidden() {
        match recorder().find_window("no window has this title") {
            Ok(found) => assert!(found.is_none()),
            Err(error) => assert!(error.0.contains("Screen Recording"), "{error}"),
        }
    }

    #[test]
    fn the_aac_encoder_is_ready_without_any_permission() {
        let encoder = recorder().new_aac_encoder().unwrap();
        let format = encoder.format();
        assert_eq!((format.sample_rate, format.channels), (48_000, 2));
    }
}
