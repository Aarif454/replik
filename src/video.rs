//! Captures one window with Windows Graphics Capture and feeds the encoder.
//! Frames never leave the graphics card before they are compressed.

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, Result};
use windows_time::TimeSpan;

use crate::encoder::{Encoder, Settings, Sink};

/// Textures handed to the encoder in turn.
const POOL: usize = 8;
/// A pause this long on screen is a freeze worth noting, in 100 ns units.
const FREEZE: i64 = 1_000_000;

#[derive(Default)]
pub struct Stats {
    pub encoded: AtomicU64,
    pub dropped: AtomicU64,
    /// Longest gap between two captured frames, in 100 ns units.
    pub worst_gap: AtomicU64,
}

/// Scales the captured picture and converts it to the encoder's format.
pub struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    targets: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl Converter {
    /// `video`: the source is already in the format of videos, and not of screens.
    pub unsafe fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: SizeInt32,
        to: &Settings,
        video: bool,
    ) -> Result<Self> {
        unsafe {
            const BT709_LIMITED: u32 = 1 << 2 | 1 << 4;
            let source = if video { BT709_LIMITED } else { 0 };
            let video: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: to.fps, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.Width as u32,
                InputHeight: from.Height as u32,
                OutputFrameRate: rate,
                OutputWidth: to.width,
                OutputHeight: to.height,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let enumerator = video.CreateVideoProcessorEnumerator(&content)?;
            let processor = video.CreateVideoProcessor(&enumerator, 0)?;
            context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // Screens are full-range RGB. Out comes limited-range BT.709.
            context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: source as _ });
            context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: BT709_LIMITED as _ });
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);

            // Keep the picture's shape, with black bars if the window is not 16:9.
            let scale = (to.width as f64 / from.Width as f64).min(to.height as f64 / from.Height as f64);
            let (w, h) = ((from.Width as f64 * scale).round() as i32, (from.Height as f64 * scale).round() as i32);
            let (x, y) = ((to.width as i32 - w) / 2, (to.height as i32 - h) / 2);
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&RECT { left: 0, top: 0, right: from.Width, bottom: from.Height }));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&RECT { left: x, top: y, right: x + w, bottom: y + h }));

            let texture = D3D11_TEXTURE2D_DESC {
                Width: to.width,
                Height: to.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                ..Default::default()
            };
            let view = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut targets = Vec::with_capacity(POOL);
            for _ in 0..POOL {
                let (mut t, mut v) = (None, None);
                device.CreateTexture2D(&texture, None, Some(&mut t))?;
                let t = t.unwrap();
                video.CreateVideoProcessorOutputView(&t, &enumerator, &view, Some(&mut v))?;
                targets.push((t, v.unwrap()));
            }
            Ok(Self { device: video, context, enumerator, processor, targets, next: 0 })
        }
    }

    pub unsafe fn convert(&mut self, source: &ID3D11Texture2D) -> Result<&ID3D11Texture2D> {
        unsafe {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut input = None;
            self.device.CreateVideoProcessorInputView(source, &self.enumerator, &desc, Some(&mut input))?;
            let slot = self.next;
            self.next = (self.next + 1) % POOL;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let done = self.context.VideoProcessorBlt(&self.processor, &self.targets[slot].1, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            done?;
            Ok(&self.targets[slot].0)
        }
    }
}

pub struct Config {
    pub fps: u32,
    pub height: u32,
    pub bitrate: u32,
}

fn output_size(from: SizeInt32, height: u32) -> (u32, u32) {
    let height = height.min(from.Height as u32) & !1;
    ((from.Width as f64 * height as f64 / from.Height as f64 / 2.0).round() as u32 * 2, height)
}

/// Runs until `stop` is set or the window goes away. `opened` receives the
/// final picture size and returns where the encoded packets must go.
pub fn run(
    window: HWND,
    config: &Config,
    epoch: i64,
    stats: Arc<Stats>,
    stop: &AtomicBool,
    opened: impl FnOnce(u32, u32) -> Sink,
) -> Result<()> {
    unsafe {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context) = (device.unwrap(), context.unwrap());
        let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let dxgi: IDXGIDevice = device.cast()?;
        let adapter = dxgi.GetAdapter()?.GetDesc()?;
        let winrt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;

        let item: GraphicsCaptureItem =
            windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(window)?;
        let mut size = item.Size()?;
        let (width, height) = output_size(size, config.height);
        let settings = Settings { width, height, fps: config.fps, bitrate: config.bitrate };
        let encoder = Encoder::new(&device, adapter.AdapterLuid, settings, opened(width, height))?;
        let gpu = String::from_utf16_lossy(&adapter.Description);
        crate::log!(
            "capture {}x{} -> {width}x{height} a {} i/s | {} | {}",
            size.Width, size.Height, config.fps, gpu.trim_end_matches('\0'), encoder.name
        );

        const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt, FORMAT, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let interval = 10_000_000 / config.fps as i64;
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(true);
        // Ask Windows not to copy every frame of a 240 Hz screen.
        if session.SetMinUpdateInterval(TimeSpan { duration: interval / 2 }).is_err() {
            crate::log!("cette version de Windows ne sait pas limiter la capture");
        }

        let arrived = CreateEventW(None, false, false, None)?;
        let closed = Arc::new(AtomicBool::new(false));
        let raw = arrived.0 as isize;
        pool.FrameArrived(&TypedEventHandler::new(move |_, _| SetEvent(HANDLE(raw as _))))?;
        let flag = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Relaxed);
            SetEvent(HANDLE(raw as _))
        }))?;
        session.StartCapture()?;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);

        let mut converter = Converter::new(&device, &context, size, &settings, false)?;
        let (mut due, mut last) = (0i64, 0i64);
        while !stop.load(Relaxed) && !closed.load(Relaxed) {
            WaitForSingleObject(arrived, 500);
            while let Ok(frame) = pool.TryGetNextFrame() {
                let time = frame.SystemRelativeTime()?.duration;
                if last > 0 {
                    stats.worst_gap.fetch_max((time - last) as u64, Relaxed);
                    if time - last > FREEZE {
                        crate::log!("rien d'affiche pendant {} ms, a {} s", (time - last) / 10_000, (last - epoch) / 10_000_000);
                    }
                }
                last = time;
                let now = frame.ContentSize()?;
                if now.Width != size.Width || now.Height != size.Height {
                    let _ = frame.Close();
                    if now.Width > 0 && now.Height > 0 {
                        size = now;
                        pool.Recreate(&winrt, FORMAT, 2, size)?;
                        converter = Converter::new(&device, &context, size, &settings, false)?;
                    }
                    continue;
                }
                if time + interval / 10 < due {
                    let _ = frame.Close();
                    continue;
                }
                due = if time - due > interval { time + interval } else { due + interval };
                if !encoder.ready(POOL as u32 - 2) {
                    stats.dropped.fetch_add(1, Relaxed);
                    let _ = frame.Close();
                    continue;
                }
                let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                let source: ID3D11Texture2D = access.GetInterface()?;
                encoder.submit(converter.convert(&source)?, time - epoch, interval)?;
                stats.encoded.fetch_add(1, Relaxed);
                let _ = frame.Close();
            }
        }
        let _ = session.Close();
        let _ = pool.Close();
        drop(encoder);
        let _ = CloseHandle(arrived);
        Ok(())
    }
}
