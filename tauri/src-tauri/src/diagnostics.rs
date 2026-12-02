//! What a log needs to explain how the app ran on someone's machine: the
//! hardware, displays and settings that decide what recording costs a game,
//! and League's own display settings. Every reader here is best effort: a
//! value that can't be read is left out of the line, never an error.

use std::path::Path;

/// One line for the log at launch: CPU, memory, and on Windows every GPU
/// with the displays it drives, GPU scheduling and the power source.
pub fn system_line() -> String {
    let mut parts = Vec::new();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let cpu = cpu_name().unwrap_or_else(|| "an unknown CPU".into());
    parts.push(format!("{cpu}, {threads} threads"));
    if let Some(bytes) = memory_bytes() {
        parts.push(format!("{} GB of memory", gib(bytes)));
    }
    parts.extend(platform_parts());
    format!("System: {}", parts.join("; "))
}

fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1u32 << 30))
}

/// League's display settings from `Config/game.cfg` in its install folder,
/// as the file has them, or none when no install or file is found.
#[cfg(not(feature = "parity-ca"))]
pub fn league_display_settings() -> Option<String> {
    let roots = crate::lcu::lockfile::InstallRoots::system();
    crate::lcu::lockfile::install_dir_candidates(None, &roots)
        .iter()
        .find_map(|dir| read_league_settings(dir))
}

/// A parity build never reads a real League install.
#[cfg(feature = "parity-ca")]
pub fn league_display_settings() -> Option<String> {
    None
}

#[cfg_attr(feature = "parity-ca", allow(dead_code))]
fn read_league_settings(install: &Path) -> Option<String> {
    let text = std::fs::read_to_string(install.join("Config").join("game.cfg")).ok()?;
    let line = league_settings(&text);
    (!line.is_empty()).then_some(line)
}

/// The display keys of a game.cfg's `[General]` section, in a fixed order.
fn league_settings(text: &str) -> String {
    const KEYS: [&str; 5] = [
        "WindowMode",
        "Width",
        "Height",
        "FrameCapType",
        "WaitForVerticalSync",
    ];
    let mut general = false;
    let mut found: Vec<(usize, String)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line.eq_ignore_ascii_case("[General]");
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| general) else {
            continue;
        };
        if let Some(index) = KEYS.iter().position(|k| *k == key.trim()) {
            found.push((index, format!("{}={}", KEYS[index], value.trim())));
        }
    }
    found.sort_by_key(|(index, _)| *index);
    found
        .into_iter()
        .map(|(_, pair)| pair)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(target_os = "macos")]
fn sysctl_bytes(name: &str) -> Option<Vec<u8>> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut len = 0usize;
    // SAFETY: a null buffer asks only for the length
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    let mut buffer = vec![0u8; len];
    // SAFETY: the buffer is `len` bytes long
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    buffer.truncate(len);
    Some(buffer)
}

#[cfg(target_os = "macos")]
fn cpu_name() -> Option<String> {
    let bytes = sysctl_bytes("machdep.cpu.brand_string")?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_end_matches('\0').trim().to_string())
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> Option<u64> {
    let bytes = sysctl_bytes("hw.memsize")?;
    Some(u64::from_ne_bytes(bytes.get(..8)?.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn platform_parts() -> Vec<String> {
    Vec::new()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn cpu_name() -> Option<String> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
fn memory_bytes() -> Option<u64> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_parts() -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
pub use windows_parts::{display_mode, process_usage};

#[cfg(windows)]
use windows_parts::{cpu_name, memory_bytes, platform_parts};

#[cfg(windows)]
mod windows_parts {
    use std::time::Duration;

    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIDevice, IDXGIFactory1,
    };
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::core::{HSTRING, Interface, PCWSTR};

    fn wide(text: &[u16]) -> String {
        let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..len])
    }

    fn registry_string(key: &str, value: &str) -> Option<String> {
        let mut text = [0u16; 256];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the buffer and its size in bytes describe the same live array
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(key),
                &HSTRING::from(value),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then(|| wide(&text))
    }

    fn registry_dword(key: &str, value: &str) -> Option<u32> {
        let mut number = 0u32;
        let mut size = size_of_val(&number) as u32;
        // SAFETY: the out-pointer is a live u32 of the size given
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(key),
                &HSTRING::from(value),
                RRF_RT_REG_DWORD,
                None,
                Some(std::ptr::from_mut(&mut number).cast()),
                Some(&mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(number)
    }

    pub fn cpu_name() -> Option<String> {
        registry_string(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
        .map(|name| name.trim().to_string())
    }

    pub fn memory_bytes() -> Option<u64> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: the struct says its own size, as the call requires
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullTotalPhys)
        }
    }

    /// Width, height and refresh rate of the display Windows names `device`
    /// (as in `\\.\DISPLAY1`).
    pub fn display_mode(device: &[u16]) -> Option<(u32, u32, u32)> {
        let mut name: Vec<u16> = device.iter().copied().take_while(|c| *c != 0).collect();
        name.push(0);
        let mut mode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: the name is NUL-terminated and the mode says its own size
        unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) }
            .as_bool()
            .then_some((mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency))
    }

    /// Every hardware GPU with its memory, driver and displays.
    fn gpus() -> Vec<String> {
        // SAFETY: plain DXGI enumeration on objects created here
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
                return Vec::new();
            };
            let mut found = Vec::new();
            for index in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(index) else {
                    break;
                };
                let Ok(desc) = adapter.GetDesc1() else {
                    continue;
                };
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let mut line = format!(
                    "GPU {} ({} GB",
                    wide(&desc.Description),
                    super::gib(desc.DedicatedVideoMemory as u64)
                );
                if let Ok(version) = adapter.CheckInterfaceSupport(&IDXGIDevice::IID) {
                    let v = version as u64;
                    line.push_str(&format!(
                        ", driver {}.{}.{}.{}",
                        v >> 48,
                        (v >> 32) & 0xffff,
                        (v >> 16) & 0xffff,
                        v & 0xffff
                    ));
                }
                line.push(')');
                let mut displays = Vec::new();
                for output_index in 0.. {
                    let Ok(output) = adapter.EnumOutputs(output_index) else {
                        break;
                    };
                    if let Ok(out) = output.GetDesc()
                        && let Some((w, h, hz)) = display_mode(&out.DeviceName)
                    {
                        displays.push(format!("{w}x{h} at {hz} Hz"));
                    }
                }
                if displays.is_empty() {
                    line.push_str(" with no display");
                } else {
                    line.push_str(&format!(" driving {}", displays.join(" and ")));
                }
                found.push(line);
            }
            found
        }
    }

    fn gpu_scheduling() -> &'static str {
        match registry_dword(
            r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers",
            "HwSchMode",
        ) {
            Some(2) => "hardware-accelerated GPU scheduling on",
            _ => "hardware-accelerated GPU scheduling off",
        }
    }

    fn power() -> Option<String> {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        // SAFETY: the out-pointer is a live struct of the right type
        let status = unsafe {
            let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
            (GetSystemPowerStatus(&mut status) != 0).then_some(status)
        }?;
        // 128: no system battery
        if status.BatteryFlag & 128 != 0 {
            return None;
        }
        Some(if status.ACLineStatus == 1 {
            "plugged in".into()
        } else {
            format!("on battery at {}%", status.BatteryLifePercent)
        })
    }

    pub fn platform_parts() -> Vec<String> {
        let mut parts = gpus();
        parts.push(gpu_scheduling().into());
        parts.extend(power());
        parts
    }

    /// This process's CPU time and working set.
    pub fn process_usage() -> Option<(Duration, u64)> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo-handle is always valid and every out-pointer is a
        // live local of the size given
        unsafe {
            if GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            ) == 0
            {
                return None;
            }
            let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            memory.cb = size;
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size) == 0 {
                return None;
            }
            let ticks =
                |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
            Some((
                Duration::from_nanos((ticks(kernel) + ticks(user)) * 100),
                memory.WorkingSetSize as u64,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn league_settings_come_from_the_general_section_in_order() {
        let cfg = "[General]\r\nWaitForVerticalSync=0\r\nWindowMode=2\r\nWidth=1920\r\nHeight=1080\r\nFrameCapType=10\r\nCfgVersion=1\r\n[Performance]\r\nWindowMode=9\r\n";
        assert_eq!(
            league_settings(cfg),
            "WindowMode=2, Width=1920, Height=1080, FrameCapType=10, WaitForVerticalSync=0"
        );
        assert_eq!(league_settings("[HUD]\nWindowMode=1\n"), "");
    }

    #[test]
    fn the_system_line_names_the_cpu_and_threads() {
        let line = system_line();
        assert!(line.starts_with("System: "), "{line}");
        assert!(line.contains(" threads"), "{line}");
    }
}
