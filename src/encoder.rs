//! H.264 encoding on the graphics card, through Media Foundation. The same code
//! drives the AMD, NVIDIA and Intel encoders.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface, PWSTR, Result};

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

/// Media Foundation objects are free-threaded, which the bindings do not know.
struct Shared<T>(T);
unsafe impl<T> Send for Shared<T> {}
unsafe impl<T> Sync for Shared<T> {}

struct Inner {
    transform: IMFTransform,
    input: u32,
    output: u32,
    /// How many frames the encoder is ready to accept.
    credits: AtomicU32,
    in_flight: AtomicU32,
    /// Serialises calls into the encoder.
    gate: Mutex<()>,
}

pub struct Encoder {
    inner: Arc<Shared<Inner>>,
    _manager: IMFDXGIDeviceManager,
    events: Option<JoinHandle<()>>,
    pub name: String,
}

fn pack(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

/// Hardware encoders of the graphics card that owns `luid`.
unsafe fn find_encoder(luid: LUID) -> Result<(IMFTransform, String)> {
    unsafe {
        let nv12 = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let h264 = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        let bytes = std::slice::from_raw_parts(&luid as *const LUID as *const u8, size_of::<LUID>());
        attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, bytes)?;
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&nv12),
            Some(&h264),
            &attributes,
            &mut list,
            &mut count,
        )?;
        let mut found = Err(MF_E_TOPO_CODEC_NOT_FOUND.into());
        for i in 0..count as usize {
            let Some(activate) = (*list.add(i)).take() else { continue };
            if found.is_ok() {
                continue;
            }
            let mut name = PWSTR::null();
            let mut length = 0;
            let _ = activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name, &mut length);
            let label = if name.is_null() { String::new() } else { name.to_string().unwrap_or_default() };
            CoTaskMemFree(Some(name.0 as _));
            found = activate.ActivateObject::<IMFTransform>().map(|t| (t, label));
        }
        CoTaskMemFree(Some(list as _));
        found
    }
}

/// Sets an encoder option. Drivers support different subsets, so a refusal is not fatal.
unsafe fn option(api: &ICodecAPI, key: &GUID, value: u32) -> bool {
    #[repr(C)]
    struct Raw {
        kind: u16,
        reserved: [u16; 3],
        value: u64,
        padding: u64,
    }
    const _: () = assert!(size_of::<Raw>() == size_of::<VARIANT>());
    const VT_UI4: u16 = 19;
    let raw = Raw { kind: VT_UI4, reserved: [0; 3], value: value as u64, padding: 0 };
    unsafe { api.SetValue(key, &raw as *const Raw as *const VARIANT) }.is_ok()
}

unsafe fn video_type(format: &GUID, s: &Settings) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(s.width, s.height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(s.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        Ok(t)
    }
}

/// Receives (time, is a keyframe, Annex B data).
pub type Sink = Box<dyn FnMut(i64, bool, &[u8]) + Send>;

impl Encoder {
    pub fn new(device: &ID3D11Device, luid: LUID, s: Settings, sink: Sink) -> Result<Self> {
        unsafe {
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;

            let (transform, name) = find_encoder(luid)?;
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let (mut ins, mut outs) = ([0u32], [0u32]);
            let _ = transform.GetStreamIDs(&mut ins, &mut outs);
            let (input, output) = (ins[0], outs[0]);

            let api: ICodecAPI = transform.cast()?;
            let peak = s.bitrate + s.bitrate / 2;
            for (label, key, value) in [
                ("debit variable", CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32),
                ("debit moyen", CODECAPI_AVEncCommonMeanBitRate, s.bitrate),
                ("debit max", CODECAPI_AVEncCommonMaxBitRate, peak),
                ("images cles", CODECAPI_AVEncMPVGOPSize, s.fps * 2),
                ("sans images B", CODECAPI_AVEncMPVDefaultBPictureCount, 0),
            ] {
                if !option(&api, &key, value) {
                    crate::log!("encodeur : option « {label} » refusee");
                }
            }

            let out = video_type(&MFVideoFormat_H264, &s)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, s.bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            transform.SetOutputType(output, &out, 0)?;
            transform.SetInputType(input, &video_type(&MFVideoFormat_NV12, &s)?, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let inner = Arc::new(Shared(Inner {
                transform,
                input,
                output,
                credits: AtomicU32::new(0),
                in_flight: AtomicU32::new(0),
                gate: Mutex::new(()),
            }));
            let worker = inner.clone();
            let events = std::thread::Builder::new()
                .name("encodeur".into())
                .spawn(move || {
                    let worker = worker;
                    if let Err(e) = event_loop(&worker.0, sink) {
                        crate::log!("encodeur arrete : {e}");
                    }
                })
                .expect("thread");
            Ok(Self { inner, _manager: manager, events: Some(events), name })
        }
    }

    /// False when the encoder is saturated: the caller must drop the frame.
    pub fn ready(&self, limit: u32) -> bool {
        self.inner.0.credits.load(Relaxed) > 0 && self.inner.0.in_flight.load(Relaxed) < limit
    }

    pub fn submit(&self, texture: &ID3D11Texture2D, time: i64, duration: i64) -> Result<()> {
        let inner = &self.inner.0;
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            inner.credits.fetch_sub(1, Relaxed);
            inner.in_flight.fetch_add(1, Relaxed);
            let _gate = inner.gate.lock().unwrap();
            inner.transform.ProcessInput(inner.input, &sample, 0).inspect_err(|_| {
                inner.in_flight.fetch_sub(1, Relaxed);
            })
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.inner.0.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.inner.0.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        if let Some(t) = self.events.take() {
            let _ = t.join();
        }
    }
}

unsafe fn event_loop(inner: &Inner, mut sink: Sink) -> Result<()> {
    unsafe {
        let events: IMFMediaEventGenerator = inner.transform.cast()?;
        let mut data = Vec::new();
        loop {
            let event = events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))?;
            let kind = MF_EVENT_TYPE(event.GetType()? as _);
            if kind == METransformNeedInput {
                inner.credits.fetch_add(1, Relaxed);
            } else if kind == METransformHaveOutput {
                if let Some((time, key)) = read_output(inner, &mut data)? {
                    sink(time, key, &data);
                }
            } else if kind == METransformDrainComplete {
                return Ok(());
            }
        }
    }
}

unsafe fn read_output(inner: &Inner, data: &mut Vec<u8>) -> Result<Option<(i64, bool)>> {
    unsafe {
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: inner.output, ..Default::default() }];
        let info = inner.transform.GetOutputStreamInfo(inner.output)?;
        let provides = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        if info.dwFlags & provides == 0 {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
            buffers[0].pSample = ManuallyDrop::new(Some(sample));
        }
        let mut status = 0;
        let result = {
            let _gate = inner.gate.lock().unwrap();
            inner.transform.ProcessOutput(0, &mut buffers, &mut status)
        };
        let sample = ManuallyDrop::take(&mut buffers[0].pSample);
        drop(ManuallyDrop::take(&mut buffers[0].pEvents));
        match result {
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let kind = inner.transform.GetOutputAvailableType(inner.output, 0)?;
                inner.transform.SetOutputType(inner.output, &kind, 0)?;
                return Ok(None);
            }
            other => other?,
        }
        inner.in_flight.fetch_sub(1, Relaxed);
        let Some(sample) = sample else { return Ok(None) };
        let time = sample.GetSampleTime()?;
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut start, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut start, None, Some(&mut length))?;
        data.clear();
        data.extend_from_slice(std::slice::from_raw_parts(start, length as usize));
        buffer.Unlock()?;
        Ok(Some((time, key)))
    }
}
