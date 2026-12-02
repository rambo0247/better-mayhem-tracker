//! What the recorder asks of Windows outside a capture: the window, the
//! microphone consent switches, and the audio devices.

use ::windows::Graphics::Capture::GraphicsCaptureSession;
use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, POINT, RECT};
use ::windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use ::windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow,
};
use ::windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
    eRender,
};
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use ::windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use ::windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use ::windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible,
};
use ::windows::core::{BOOL, HSTRING, PWSTR};

use super::com::ensure_mta;
use crate::recording::capture::{
    AudioDevice, Capabilities, CaptureError, PermissionState, WindowInfo,
};

/// Runs `f` with this thread per-monitor DPI aware, so window and client
/// rectangles come back in physical pixels whatever the process declared.
fn in_physical_pixels<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: plain calls; the previous context is put back
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let result = f();
    if !previous.0.is_null() {
        // SAFETY: as above
        unsafe { SetThreadDpiAwarenessContext(previous) };
    }
    result
}

struct Search {
    title: Vec<u16>,
    found: Option<HWND>,
}

unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: find_window passes a live &mut Search for the length of EnumWindows
    let search = unsafe { &mut *(lparam.0 as *mut Search) };
    // SAFETY: plain queries on a window EnumWindows handed over
    unsafe {
        if GetWindowTextLengthW(hwnd) as usize != search.title.len() {
            return true.into();
        }
        let mut text = vec![0u16; search.title.len() + 1];
        let read = GetWindowTextW(hwnd, &mut text) as usize;
        if text[..read] != search.title[..]
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || cloaked(hwnd)
        {
            return true.into();
        }
    }
    search.found = Some(hwnd);
    false.into()
}

/// A window on another virtual desktop, or a suspended UWP frame, is cloaked:
/// visible to the API, never painted.
fn cloaked(hwnd: HWND) -> bool {
    let mut value = 0u32;
    // SAFETY: the out-pointer is a live u32 of the size given
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut value).cast(),
            size_of::<u32>() as u32,
        )
    };
    read.is_ok() && value != 0
}

pub fn find_window(title: &str) -> Result<Option<WindowInfo>, CaptureError> {
    let mut search = Search {
        title: title.encode_utf16().collect(),
        found: None,
    };
    // SAFETY: the callback only reads through the pointer while EnumWindows
    // runs; it stops early by returning false, which EnumWindows reports as
    // an error that means nothing here
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut search) as isize)) };
    let Some(hwnd) = search.found else {
        return Ok(None);
    };
    let mut pid = 0;
    // SAFETY: the out-pointer is a live u32
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let Some((width, height)) = client_size(hwnd) else {
        return Ok(None);
    };
    Ok(Some(WindowInfo {
        id: hwnd.0 as i64,
        pid,
        width,
        height,
    }))
}

fn client_size(hwnd: HWND) -> Option<(u32, u32)> {
    let mut rect = RECT::default();
    // SAFETY: the out-pointer is a live RECT
    in_physical_pixels(|| unsafe { GetClientRect(hwnd, &mut rect) }).ok()?;
    let width = u32::try_from(rect.right - rect.left).ok()?;
    let height = u32::try_from(rect.bottom - rect.top).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

/// Where the window sits, for the log: whether it covers its display, as a
/// fullscreen or borderless game does, and that display's mode.
pub fn window_place(hwnd: HWND) -> Option<String> {
    in_physical_pixels(|| {
        let mut frame = RECT::default();
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the out-pointers are live locals that say their sizes
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut frame).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                return None;
            }
        }
        let screen = info.monitorInfo.rcMonitor;
        let (w, h, hz) = crate::diagnostics::display_mode(&info.szDevice)?;
        let covers = frame.left <= screen.left
            && frame.top <= screen.top
            && frame.right >= screen.right
            && frame.bottom >= screen.bottom;
        Some(if covers {
            format!("the game covers its {w}x{h} {hz} Hz display")
        } else {
            format!(
                "the game is a {}x{} window on a {w}x{h} {hz} Hz display",
                frame.right - frame.left,
                frame.bottom - frame.top
            )
        })
    })
}

/// The client area within what Windows.Graphics.Capture delivers for the
/// window, its extended frame bounds: (x, y, width, height) in physical
/// pixels. A windowed game's title bar and borders lie outside it.
pub fn client_area_in_frame(hwnd: HWND) -> Option<(i32, i32, u32, u32)> {
    in_physical_pixels(|| {
        let mut frame = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: the out-pointers are live locals of the sizes given
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut frame).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
            ClientToScreen(hwnd, &mut origin).ok().ok()?;
        }
        let (width, height) = client_size(hwnd)?;
        Some((origin.x - frame.left, origin.y - frame.top, width, height))
    })
}

pub fn capabilities() -> Capabilities {
    let supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
    Capabilities {
        screen: PermissionState::NotNeeded,
        microphone: microphone_state(),
        // RegisterHotKey reaches past fullscreen games with no grant
        keyboard: PermissionState::NotNeeded,
        // Loopback of an output device works on every Windows recording supports
        desktop_audio: true,
        desktop_audio_reason: None,
        supported,
        unsupported_reason: (!supported).then(|| {
            "Window capture (Windows.Graphics.Capture) isn't available on this system".into()
        }),
    }
}

const CONSENT_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

/// "Deny" in a consent switch; "Allow", or no value, lets the mic through.
pub fn consent_denies(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("deny"))
}

/// Denied when any switch that covers a desktop app is off: "Microphone
/// access" for the device (HKLM) or this user (HKCU), and "Let desktop apps
/// access your microphone" (NonPackaged).
pub fn microphone_state() -> PermissionState {
    let nonpackaged = format!(r"{CONSENT_KEY}\NonPackaged");
    let denied = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .flat_map(|root| [(root, CONSENT_KEY), (root, nonpackaged.as_str())])
        .any(|(root, key)| consent_denies(registry_string(root, key, "Value").as_deref()));
    if denied {
        PermissionState::Denied
    } else {
        PermissionState::Granted
    }
}

fn registry_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut text = [0u16; 64];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the buffer and its size in bytes describe the same live array
    let status = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    Some(String::from_utf16_lossy(&text[..len]))
}

/// A string COM allocated, copied out and freed.
pub fn take_pwstr(text: PWSTR) -> String {
    // SAFETY: COM handed over a null-terminated string it allocated
    let copy = unsafe { text.to_string() }.unwrap_or_default();
    // SAFETY: freed once, after the copy
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    copy
}

pub fn mic_devices() -> Vec<AudioDevice> {
    ensure_mta();
    list_devices(eCapture).unwrap_or_default()
}

/// Output devices, whose loopback is desktop audio.
pub fn output_devices() -> Vec<AudioDevice> {
    ensure_mta();
    list_devices(eRender).unwrap_or_default()
}

fn list_devices(flow: EDataFlow) -> ::windows::core::Result<Vec<AudioDevice>> {
    // SAFETY: COM is initialized on this thread
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    // SAFETY: plain COM calls; each id string is freed after its copy
    unsafe {
        let default = enumerator
            .GetDefaultAudioEndpoint(flow, eConsole)
            .and_then(|device| device.GetId())
            .map(take_pwstr)
            .ok();
        let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let mut mics = Vec::new();
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let id = take_pwstr(device.GetId()?);
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .map(|value| value.to_string())
                .unwrap_or_else(|_| id.clone());
            mics.push(AudioDevice {
                is_default: default.as_deref() == Some(id.as_str()),
                id,
                name,
            });
        }
        Ok(mics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_deny_turns_the_mic_off() {
        assert!(consent_denies(Some("Deny")));
        assert!(consent_denies(Some("deny ")));
        assert!(!consent_denies(Some("Allow")));
        assert!(!consent_denies(Some("")));
        assert!(!consent_denies(None));
    }
}
