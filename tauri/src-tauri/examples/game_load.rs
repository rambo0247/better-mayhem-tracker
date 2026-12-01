//! A stand-in for a game, to measure what recording costs the game itself: a
//! borderless fullscreen D3D11 flip-model window, as League draws, that renders
//! as fast as it can and reports its frame times. Each frame scrolls a picture
//! (`--content blocks`, 16 px tiles that encode about like a game's view, or
//! `noise`, the hardest picture to encode) and does `--gpu` rounds of clears and copies
//! on 4096x4096 surfaces, plus `--cpu-ms` of spinning on the render thread.
//!
//! cargo run --release --example game_load -- [--seconds 30] [--warmup 3]
//!     [--gpu 4] [--cpu-ms 0] [--content blocks|noise] [--windowed]
//!     [--label base] [--out results.txt]
//!
//! Started by a scheduled task with no console, so `--out` appends one line
//! per run: label, frames, fps, and frame time percentiles in ms.

// A load generator times the real world
#![allow(clippy::disallowed_methods)]

#[cfg(not(windows))]
fn main() {
    eprintln!("game_load runs on Windows only");
}

#[cfg(windows)]
fn main() {
    win::main();
}

#[cfg(windows)]
mod win {
    use std::io::Write;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_FEATURE_PRESENT_ALLOW_TEARING,
        DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD,
        DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGIFactory5, IDXGISwapChain1,
    };
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetSystemMetrics, MSG, PM_REMOVE,
        PeekMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN,
        SetForegroundWindow, TranslateMessage, WINDOW_EX_STYLE, WM_DESTROY, WM_QUIT, WNDCLASSW,
        WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::{Interface, w};

    const BIG: u32 = 4096;

    extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: plain window messages for our own window
        unsafe {
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    fn arg(args: &[String], name: &str) -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    }

    fn texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        data: Option<&[u8]>,
    ) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let init = data.map(|bytes| D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        });
        let mut out = None;
        // SAFETY: the description and the initial data outlive the call
        unsafe {
            device
                .CreateTexture2D(&desc, init.as_ref().map(std::ptr::from_ref), Some(&mut out))
                .expect("create a texture");
        }
        out.expect("texture")
    }

    fn target(device: &ID3D11Device, texture: &ID3D11Texture2D) -> ID3D11RenderTargetView {
        let mut view = None;
        // SAFETY: the texture is a render target
        unsafe {
            device
                .CreateRenderTargetView(texture, None, Some(&mut view))
                .expect("create a render target view");
        }
        view.expect("view")
    }

    fn percentile(sorted: &[f64], p: f64) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let index = ((sorted.len() - 1) as f64 * p).round() as usize;
        sorted[index]
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let seconds: f64 = arg(&args, "--seconds").map_or(30.0, |s| s.parse().expect("--seconds"));
        let warmup: f64 = arg(&args, "--warmup").map_or(3.0, |s| s.parse().expect("--warmup"));
        let gpu: u32 = arg(&args, "--gpu").map_or(4, |s| s.parse().expect("--gpu"));
        let cpu_ms: f64 = arg(&args, "--cpu-ms").map_or(0.0, |s| s.parse().expect("--cpu-ms"));
        let windowed = args.iter().any(|a| a == "--windowed");
        let blocks = arg(&args, "--content").as_deref() != Some("noise");
        let label = arg(&args, "--label").unwrap_or_else(|| "run".into());
        let out = arg(&args, "--out");

        // SAFETY: plain Win32 and D3D11 calls on objects created here
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let class = w!("BmtGameLoad");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                lpszClassName: class,
                ..Default::default()
            });
            let (style, width, height) = if windowed {
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE, 1280, 720)
            } else {
                (
                    WS_POPUP | WS_VISIBLE,
                    GetSystemMetrics(SM_CXSCREEN),
                    GetSystemMetrics(SM_CYSCREEN),
                )
            };
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("BMT Game Load"),
                style,
                0,
                0,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .expect("create the window");
            let _ = SetForegroundWindow(hwnd);

            let mut device = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .expect("create the D3D11 device");
            let device: ID3D11Device = device.expect("device");
            let context = context.expect("context");

            let factory: IDXGIFactory2 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("create the DXGI factory");
            let mut allow = 0u32;
            let tearing = factory.cast::<IDXGIFactory5>().is_ok_and(|f5| {
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    std::ptr::from_mut(&mut allow).cast(),
                    4,
                )
                .is_ok()
                    && allow != 0
            });
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
                Flags: if tearing {
                    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32
                } else {
                    0
                },
                ..Default::default()
            };
            let swap: IDXGISwapChain1 = factory
                .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
                .expect("create the swap chain");
            let back: ID3D11Texture2D = swap.GetBuffer(0).expect("the back buffer");
            let mut back_desc = D3D11_TEXTURE2D_DESC::default();
            back.GetDesc(&mut back_desc);
            let (bw, bh) = (back_desc.Width, back_desc.Height);

            // A picture twice the screen's width, scrolled across the back buffer
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            let mut next = move || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed
            };
            let (pw, tile) = (bw * 2, 16);
            let tiles: Vec<u64> = (0..pw.div_ceil(tile) * bh.div_ceil(tile))
                .map(|_| next())
                .collect();
            let noise: Vec<u8> = (0..(pw * bh * 4))
                .map(|i| {
                    if blocks {
                        let (x, y, channel) = ((i / 4) % pw, (i / 4) / pw, i % 4);
                        let t = tiles[(y / tile * pw.div_ceil(tile) + x / tile) as usize];
                        (t >> (channel * 8)) as u8
                    } else {
                        next() as u8
                    }
                })
                .collect();
            let noise = texture(&device, bw * 2, bh, Some(&noise));
            let big_a = texture(&device, BIG, BIG, None);
            let big_b = texture(&device, BIG, BIG, None);
            let big_target = target(&device, &big_a);

            let present = if tearing {
                DXGI_PRESENT_ALLOW_TEARING
            } else {
                DXGI_PRESENT(0)
            };
            let started = Instant::now();
            let measure_from = started + Duration::from_secs_f64(warmup);
            let measure_to = measure_from + Duration::from_secs_f64(seconds);
            let mut last = Instant::now();
            let mut frames_ms: Vec<f64> = Vec::new();
            let mut frame: u32 = 0;
            let mut msg = MSG::default();
            'render: loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        break 'render;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                frame = frame.wrapping_add(1);
                let shade = (frame % 256) as f32 / 255.0;
                for _ in 0..gpu {
                    context.ClearRenderTargetView(&big_target, &[shade, 0.2, 1.0 - shade, 1.0]);
                    context.CopyResource(&big_b, &big_a);
                }
                let offset = (frame * 7) % bw;
                let region = D3D11_BOX {
                    left: offset,
                    top: 0,
                    front: 0,
                    right: offset + bw,
                    bottom: bh,
                    back: 1,
                };
                context.CopySubresourceRegion(&back, 0, 0, 0, 0, &noise, 0, Some(&region));
                if cpu_ms > 0.0 {
                    let spin = Instant::now();
                    while spin.elapsed().as_secs_f64() * 1000.0 < cpu_ms {
                        std::hint::spin_loop();
                    }
                }
                swap.Present(0, present).ok().expect("present");
                let now = Instant::now();
                if now >= measure_from {
                    frames_ms.push((now - last).as_secs_f64() * 1000.0);
                }
                last = now;
                if now >= measure_to {
                    break;
                }
            }

            let count = frames_ms.len();
            let total_s: f64 = frames_ms.iter().sum::<f64>() / 1000.0;
            frames_ms.sort_by(f64::total_cmp);
            let content = if blocks { "blocks" } else { "noise" };
            let line = format!(
                "{label} content={content} frames={count} fps={:.1} p50={:.2} p90={:.2} p99={:.2} p999={:.2} max={:.2} size={bw}x{bh} tearing={tearing} gpu={gpu} cpu_ms={cpu_ms}",
                count as f64 / total_s.max(0.001),
                percentile(&frames_ms, 0.5),
                percentile(&frames_ms, 0.9),
                percentile(&frames_ms, 0.99),
                percentile(&frames_ms, 0.999),
                frames_ms.last().copied().unwrap_or(0.0),
            );
            println!("{line}");
            if let Some(path) = out {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .expect("open --out");
                writeln!(file, "{line}").expect("write --out");
            }
        }
    }
}
