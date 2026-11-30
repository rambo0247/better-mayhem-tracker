//! Finding a window by title in the window server's list. Titles of other
//! apps' windows are only visible with Screen Recording allowed.

use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGDisplayCopyDisplayMode, CGDisplayMode, CGGetDisplaysWithRect, CGPreflightScreenCaptureAccess,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerPID,
};

use crate::recording::capture::{CaptureError, WindowInfo};

type Window = CFDictionary<CFString, CFType>;

fn list(options: CGWindowListOption, relative_to: u32) -> Option<CFRetained<CFArray<Window>>> {
    CGWindowListCopyWindowInfo(options, relative_to)
        // SAFETY: the window server's list is an array of dictionaries
        .map(|array| unsafe { CFRetained::cast_unchecked::<CFArray<Window>>(array) })
}

fn number(window: &Window, key: &CFString) -> Option<f64> {
    window.get(key)?.downcast_ref::<CFNumber>()?.as_f64()
}

/// The window's bounds in points, in global display coordinates.
fn bounds(window: &Window) -> Option<CGRect> {
    // SAFETY: a framework constant
    let value = window.get(unsafe { kCGWindowBounds })?;
    let dictionary = value.downcast::<CFDictionary>().ok()?;
    // SAFETY: the bounds dictionary maps X, Y, Width and Height to CFNumbers
    let dictionary =
        unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFNumber>>(dictionary) };
    let get = |key: &'static str| dictionary.get(&CFString::from_static_str(key))?.as_f64();
    Some(CGRect {
        origin: CGPoint {
            x: get("X")?,
            y: get("Y")?,
        },
        size: CGSize {
            width: get("Width")?,
            height: get("Height")?,
        },
    })
}

/// The largest on-screen window titled `title`, sized in pixels. Any level:
/// League's fullscreen game window sits at the shielding level, far above
/// ordinary windows, and is only at level 0 for a moment as the game loads.
pub fn find(title: &str) -> Result<Option<WindowInfo>, CaptureError> {
    if !CGPreflightScreenCaptureAccess() {
        return Err(CaptureError(
            "Screen Recording isn't allowed, so window titles are hidden".into(),
        ));
    }
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(windows) = list(options, 0) else {
        return Ok(None);
    };
    let mut best: Option<WindowInfo> = None;
    for window in windows.iter() {
        // SAFETY: framework constants
        let (name, owner, layer, id) = unsafe {
            (
                kCGWindowName,
                kCGWindowOwnerPID,
                kCGWindowLayer,
                kCGWindowNumber,
            )
        };
        let titled = window
            .get(name)
            .and_then(|v| v.downcast_ref::<CFString>().map(ToString::to_string))
            .is_some_and(|t| t == title);
        if !titled || number(&window, layer).is_none_or(|level| level < 0.0) {
            continue;
        }
        let (Some(id), Some(pid), Some(rect)) =
            (number(&window, id), number(&window, owner), bounds(&window))
        else {
            continue;
        };
        let scale = backing_scale(rect);
        let found = WindowInfo {
            id: id as i64,
            pid: pid as u32,
            width: (rect.size.width * scale).round() as u32,
            height: (rect.size.height * scale).round() as u32,
        };
        let area = |w: &WindowInfo| u64::from(w.width) * u64::from(w.height);
        if best.as_ref().is_none_or(|b| area(&found) > area(b)) {
            best = Some(found);
        }
    }
    Ok(best)
}

/// Whether the window server still has window `id`.
pub fn exists(id: u32) -> bool {
    list(CGWindowListOption::OptionIncludingWindow, id).is_some_and(|w| !w.is_empty())
}

/// Pixels per point on the display under `rect`.
fn backing_scale(rect: CGRect) -> f64 {
    let mut display = 0u32;
    let mut count = 0u32;
    // SAFETY: the out-pointers are live locals, with room for one display
    let status = unsafe { CGGetDisplaysWithRect(rect, 1, &mut display, &mut count) };
    if status.0 != 0 || count == 0 {
        return 1.0;
    }
    let mode: Option<CFRetained<CGDisplayMode>> = CGDisplayCopyDisplayMode(display);
    let points = CGDisplayMode::width(mode.as_deref());
    let pixels = CGDisplayMode::pixel_width(mode.as_deref());
    if points == 0 {
        1.0
    } else {
        pixels as f64 / points as f64
    }
}
