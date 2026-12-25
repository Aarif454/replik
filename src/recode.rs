//! Encodes a few pictures of a clip again, on the graphics card, so that a cut
//! can start on any of them.

use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, RECT};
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
use crate::video::Converter;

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
        // To resize, one copy is enough: the converter has its own pool.
        let same = piece.size == (piece.width, piece.height);
        let mut pool = Vec::new();
        for _ in 0..if same { POOL } else { 1 } {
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
        let settings = Settings { width: piece.size.0, height: piece.size.1, fps: piece.fps, bitrate: piece.bitrate };
        let from = SizeInt32 { Width: piece.width as i32, Height: piece.height as i32 };
        let all = RECT { left: 0, top: 0, right: from.Width, bottom: from.Height };
        let mut converter = if same { None } else { Some(Converter::new(&device, &context, from, all, &settings, true)?) };
        let encoder = Encoder::new(&device, luid, settings, Box::new(sink))?;

        let step = 10_000_000 / piece.fps as i64;
        let whole = D3D11_BOX { left: 0, top: 0, front: 0, right: piece.width, bottom: piece.height, back: 1 };
        let (mut count, mut sent) = (0, 0);
        while count < piece.count {
            piece.progress.done.store((count * 1000 / piece.count) as u32, Relaxed);
            if piece.progress.stop.load(Relaxed) {
                return Err(failure("annule"));
            }
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err(failure("fin du clip trop tot"));
            }
            // Decoding starts from the keyframe before.
            let Some(sample) = sample.filter(|_| time as f64 / 1e7 > piece.first - 0.002) else { continue };
            count += 1;
            if piece.keep.as_ref().is_some_and(|k| !k[count - 1]) {
                continue;
            }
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
            let texture = &pool[sent % pool.len()];
            context.CopySubresourceRegion(texture, 0, 0, 0, 0, &source, buffer.GetSubresourceIndex()?, Some(&whole));
            let texture = match &mut converter {
                Some(c) => c.convert(texture)?,
                None => texture,
            };
            encoder.submit(texture, sent as i64 * step, step)?;
            sent += 1;
        }
        // Waits for the last pictures.
        drop(encoder);
        let (packets, sets) = std::mem::take(&mut *done.lock().unwrap());
        if packets.len() != sent || !packets[0].0 {
            return Err(failure("images perdues"));
        }
        Ok(Redone { packets, sets })
    }
}

/// The start of the sound of any file that Windows can read.
pub fn sound(path: &Path, seconds: f64) -> Result<crate::chime::Sound> {
    const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        let ask = |kind: &GUID, bits: u32| {
            let format = MFCreateMediaType()?;
            format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            format.SetGUID(&MF_MT_SUBTYPE, kind)?;
            format.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)?;
            reader.SetCurrentMediaType(SOUND, None, &format)
        };
        // Files of sound editors often have more than 16 bits, and stay as they are.
        let formats = [(&MFAudioFormat_PCM, 16), (&MFAudioFormat_Float, 32), (&MFAudioFormat_PCM, 24), (&MFAudioFormat_PCM, 32)];
        let refused = || Error::from(MF_E_INVALIDMEDIATYPE);
        let (kind, bits) = formats.into_iter().find(|(kind, bits)| ask(kind, *bits).is_ok()).ok_or_else(refused)?;
        let format = reader.GetCurrentMediaType(SOUND)?;
        let rate = format.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = format.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
        if rate == 0 || channels == 0 {
            return Err(refused());
        }
        let width = bits as usize / 8;
        let most = (rate as f64 * seconds) as usize * channels * width;
        let mut data = Vec::new();
        while data.len() < most {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(SOUND, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut start, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut start, None, Some(&mut length))?;
                data.extend_from_slice(std::slice::from_raw_parts(start, length as usize));
                buffer.Unlock()?;
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                break;
            }
        }
        let float = *kind == MFAudioFormat_Float;
        let read = |s: &[u8]| match float {
            true => (f32::from_le_bytes([s[0], s[1], s[2], s[3]]).clamp(-1.0, 1.0) * i16::MAX as f32) as i16,
            // The two strongest bytes come last.
            false => i16::from_le_bytes([s[width - 2], s[width - 1]]),
        };
        let mut samples: Vec<i16> = data.chunks_exact(width).map(read).collect();
        if channels <= 2 {
            return Ok(crate::chime::Sound { rate, channels: channels as u16, samples });
        }
        // The sound of a film: everything goes into one channel.
        let mix = |f: &[i16]| (f.iter().map(|s| *s as i32).sum::<i32>() / channels as i32) as i16;
        samples = samples.chunks_exact(channels).map(mix).collect();
        Ok(crate::chime::Sound { rate, channels: 1, samples })
    }
}

/// Compresses the sound that players hear by default. See `share::Resound`.
pub fn resound(path: &Path, bitrate: u32) -> std::io::Result<Vec<Vec<u8>>> {
    const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
    const BLOCK: usize = crate::clip::AUDIO_FRAME as usize * 2;
    let open = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        format.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        format.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(SOUND, None, &format)?;
        Result::Ok(reader)
    };
    let reader = open().map_err(std::io::Error::other)?;
    let (mut waiting, mut ended, mut error) = (Vec::<i16>::new(), false, None);
    let more = || unsafe {
        // The time it gives forgets the delay before the sound: not to be trusted.
        let (mut flags, mut sample) = (0, None);
        reader.ReadSample(SOUND, 0, None, Some(&mut flags), None, Some(&mut sample))?;
        let mut out = Vec::new();
        if let Some(sample) = sample {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            out.extend_from_slice(std::slice::from_raw_parts(data as *const i16, length as usize / 2));
            buffer.Unlock()?;
        }
        Result::Ok((out, flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0))
    };
    let mut read = |block: &mut Vec<i16>| {
        while waiting.len() < BLOCK && !ended {
            match more() {
                Ok((samples, last)) => {
                    waiting.extend(samples);
                    ended = last;
                }
                Err(e) => {
                    error = Some(e);
                    return false;
                }
            }
        }
        if waiting.is_empty() {
            return false;
        }
        waiting.resize(waiting.len().max(BLOCK), 0);
        block.clear();
        block.extend(waiting.drain(..BLOCK));
        true
    };
    let mut packets = Vec::new();
    crate::audio::compress(bitrate, &mut read, &mut |p| packets.push(p.to_vec()))?;
    match error {
        Some(e) => Err(std::io::Error::other(e)),
        None => Ok(packets),
    }
}
