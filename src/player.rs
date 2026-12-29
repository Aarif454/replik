//! Plays a clip inside the window: Windows decodes it, plays its sound, and
//! hands over the pictures.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VT_CLSID;
use windows::core::{BSTR, GUID, HSTRING, Interface, Result, implement};

/// Pixels from left to right and top to bottom.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// Blue, green, red, unused.
    pub pixels: Vec<u8>,
}

/// Largest picture asked for: the window rarely shows more.
const WIDTH: u32 = 1280;

#[implement(IMFMediaEngineNotify)]
struct Listener {
    failed: Arc<AtomicBool>,
}

impl IMFMediaEngineNotify_Impl for Listener_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.failed.store(true, Relaxed);
        }
        Ok(())
    }
}

struct Screen {
    size: (u32, u32),
    /// Where Windows draws, then where we can read.
    drawn: ID3D11Texture2D,
    readable: ID3D11Texture2D,
}

pub struct Player {
    engine: IMFMediaEngine,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    screen: Option<Screen>,
    /// Moment of the last picture taken.
    seen: i64,
    /// Whether the right sound has been chosen.
    tuned: bool,
    /// Where to go once the current jump is over.
    wanted: Option<f64>,
    failed: Arc<AtomicBool>,
}

impl Player {
    pub fn open(path: &Path) -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let (device, context) = crate::recode::device()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&device, token)?;

            let failed = Arc::new(AtomicBool::new(false));
            let listener: IMFMediaEngineNotify = Listener { failed: failed.clone() }.into();
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.unwrap();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &listener)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(0, &attributes)?;
            engine.SetSource(&BSTR::from(path.display().to_string()))?;
            Ok(Self { engine, device, context, screen: None, seen: -1, tuned: false, wanted: None, failed })
        }
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }

    pub fn playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    pub fn play(&self) {
        let _ = unsafe { self.engine.Play() };
    }

    pub fn pause(&self) {
        let _ = unsafe { self.engine.Pause() };
    }

    /// Where the clip is, or is going, in seconds.
    pub fn time(&self) -> f64 {
        self.wanted.unwrap_or_else(|| unsafe { self.engine.GetCurrentTime() })
    }

    /// Jumps asked faster than they are done are merged into the last one.
    pub fn seek(&mut self, time: f64) {
        self.wanted = Some(time);
    }

    /// The new picture to show, if there is one.
    pub fn picture(&mut self) -> Option<Picture> {
        unsafe {
            const METADATA: u16 = 1;
            if self.engine.GetReadyState() < METADATA {
                return None;
            }
            if !std::mem::replace(&mut self.tuned, true)
                && let Err(e) = self.tune()
            {
                crate::log!("choix du son : {e}");
            }
            if let Some(time) = self.wanted
                && !self.engine.IsSeeking().as_bool()
            {
                let _ = self.engine.SetCurrentTime(time);
                self.wanted = None;
            }
            let moment = self.engine.OnVideoStreamTick().ok()?;
            if moment == self.seen {
                return None;
            }
            let picture = self.take().ok()?;
            self.seen = moment;
            Some(picture)
        }
    }

    /// Plays the first sound of the file, which holds all the others. Windows
    /// may choose another one.
    unsafe fn tune(&self) -> Result<()> {
        unsafe {
            let engine: IMFMediaEngineEx = self.engine.cast()?;
            let mut first = true;
            for stream in 0..engine.GetNumberOfStreams()? {
                let kind = engine.GetStreamAttribute(stream, &MF_MT_MAJOR_TYPE)?;
                let kind = &kind.Anonymous.Anonymous;
                if kind.vt != VT_CLSID || *(kind.Anonymous.puuid as *const GUID) != MFMediaType_Audio {
                    continue;
                }
                engine.SetStreamSelection(stream, first)?;
                first = false;
            }
            engine.ApplyStreamSelections()
        }
    }

    /// True while a picture is still expected.
    pub fn busy(&self) -> bool {
        unsafe { self.wanted.is_some() || self.seen < 0 || self.engine.IsSeeking().as_bool() }
    }

    unsafe fn take(&mut self) -> Result<Picture> {
        unsafe {
            if self.screen.is_none() {
                let (mut w, mut h) = (0, 0);
                self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
                if w == 0 || h == 0 {
                    return Err(E_FAIL.into());
                }
                let width = w.min(WIDTH);
                let size = (width, (h as u64 * width as u64 / w as u64).max(1) as u32);
                let mut about = D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let (mut drawn, mut readable) = (None, None);
                self.device.CreateTexture2D(&about, None, Some(&mut drawn))?;
                (about.Usage, about.BindFlags) = (D3D11_USAGE_STAGING, 0);
                about.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                self.device.CreateTexture2D(&about, None, Some(&mut readable))?;
                self.screen = Some(Screen { size, drawn: drawn.unwrap(), readable: readable.unwrap() });
            }
            let Screen { size: (w, h), drawn, readable } = self.screen.as_ref().unwrap();
            let all = RECT { left: 0, top: 0, right: *w as i32, bottom: *h as i32 };
            self.engine.TransferVideoFrame(drawn, None, &all, None)?;
            self.context.CopyResource(readable, drawn);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(readable, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let line = *w as usize * 4;
            let mut pixels = Vec::with_capacity(line * *h as usize);
            for y in 0..*h as usize {
                let start = (map.pData as *const u8).add(y * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(start, line));
            }
            self.context.Unmap(readable, 0);
            Ok(Picture { width: *w as usize, height: *h as usize, pixels })
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Also closes the file, which can then be replaced.
        let _ = unsafe { self.engine.Shutdown() };
    }
}

/// Small pictures spread over a clip, given one by one. Stops when `show` says so.
pub fn strip(path: &Path, seconds: f64, count: usize, height: usize, mut show: impl FnMut(usize, Picture) -> bool) -> Result<()> {
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes)?;
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        format.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(VIDEO, None, &format)?;
        let format = reader.GetCurrentMediaType(VIDEO)?;
        let size = format.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (w, h) = ((size >> 32) as usize, size as u32 as usize);
        let upside_down = format.GetUINT32(&MF_MT_DEFAULT_STRIDE).is_ok_and(|s| (s as i32) < 0);
        let (small_w, small_h) = ((w * height / h.max(1)).max(1), height);
        for i in 0..count {
            let at = seconds * (i as f64 + 0.5) / count as f64;
            reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((at * 1e7) as i64))?;
            let (mut flags, mut sample) = (0, None);
            // Starts from the keyframe before: close enough, and much faster.
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            let Some(sample) = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let from = std::slice::from_raw_parts(data, length as usize);
            let mut pixels = Vec::with_capacity(small_w * small_h * 4);
            if from.len() >= w * h * 4 {
                for y in 0..small_h {
                    let y = y * h / small_h;
                    let line = if upside_down { h - 1 - y } else { y } * w * 4;
                    for x in 0..small_w {
                        let p = line + x * w / small_w * 4;
                        pixels.extend_from_slice(&from[p..p + 4]);
                    }
                }
            }
            buffer.Unlock()?;
            if pixels.len() == small_w * small_h * 4 && !show(i, Picture { width: small_w, height: small_h, pixels }) {
                break;
            }
        }
        Ok(())
    }
}
