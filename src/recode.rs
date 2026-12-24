//! Encodes a few pictures of a clip again, on the graphics card, so that a cut
//! can start on any of them.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{Error, GUID, HSTRING, Interface, Result};

use crate::cut::{Piece, Redone};
use crate::encoder::{Encoder, Settings};
use crate::mp4::{ParameterSets, annexb_to_mp4};

/// Pictures handed to the encoder and not finished yet.
const POOL: usize = 8;

pub fn recode(path: &Path, piece: &Piece) -> std::io::Result<Redone> {
    unsafe { run(path, piece) }.map_err(std::io::Error::other)
}

pub fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    unsafe {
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
        let context = context.unwrap();
        let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok((device.unwrap(), context))
    }
}

unsafe fn run(path: &Path, piece: &Piece) -> Result<Redone> {
    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let failure = |text: &str| Error::new(MF_E_INVALIDREQUEST, text);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let (device, context) = device()?;
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&device, token)?;

        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 2)?;
        let attributes = attributes.unwrap();
        attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attributes)?;
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        format.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(VIDEO, None, &format)?;
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((piece.first * 1e7) as i64))?;

        let about = D3D11_TEXTURE2D_DESC {
            Width: piece.width,
            Height: piece.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut pool = Vec::new();
        for _ in 0..POOL {
            let mut texture = None;
            device.CreateTexture2D(&about, None, Some(&mut texture))?;
            pool.push(texture.unwrap());
        }

        let luid = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?.AdapterLuid;
        let done = Arc::new(Mutex::new((Vec::new(), ParameterSets::default())));
        let output = done.clone();
        let sink = move |_: i64, key: bool, data: &[u8]| {
            let mut output = output.lock().unwrap();
            let (packets, sets) = &mut *output;
            packets.push((key, annexb_to_mp4(data, sets)));
        };
        let settings = Settings { width: piece.width, height: piece.height, fps: piece.fps, bitrate: piece.bitrate };
        let encoder = Encoder::new(&device, luid, settings, Box::new(sink))?;

        let step = 10_000_000 / piece.fps as i64;
        let whole = D3D11_BOX { left: 0, top: 0, front: 0, right: piece.width, bottom: piece.height, back: 1 };
        let mut count = 0;
        while count < piece.count {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err(failure("fin du clip trop tot"));
            }
            // Decoding starts from the keyframe before.
            let Some(sample) = sample.filter(|_| time as f64 / 1e7 > piece.first - 0.002) else { continue };
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut source = None::<ID3D11Texture2D>;
            buffer.GetResource(&ID3D11Texture2D::IID, &mut source as *mut _ as _)?;
            let source = source.ok_or_else(|| failure("image illisible"))?;

            let asked = Instant::now();
            while !encoder.ready(POOL as u32 - 2) {
                if asked.elapsed() > Duration::from_secs(5) {
                    return Err(failure("encodeur bloque"));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let texture = &pool[count % POOL];
            context.CopySubresourceRegion(texture, 0, 0, 0, 0, &source, buffer.GetSubresourceIndex()?, Some(&whole));
            encoder.submit(texture, count as i64 * step, step)?;
            count += 1;
        }
        // Waits for the last pictures.
        drop(encoder);
        let (packets, sets) = std::mem::take(&mut *done.lock().unwrap());
        if packets.len() != piece.count || !packets[0].0 {
            return Err(failure("images perdues"));
        }
        Ok(Redone { packets, sets })
    }
}
