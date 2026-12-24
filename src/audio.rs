//! Records the game's own sound, without the rest of the computer, and the
//! microphone. Each goes to its own track, plus a mix that any player can read.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{IUnknown, Interface, Ref, Result, implement};

use crate::clip::{AUDIO_FRAME, AUDIO_RATE};
use crate::timeline::{Timeline, downmix, makeup};

/// Time left to the sources to deliver before a block is considered complete.
const DELAY: i64 = AUDIO_RATE as i64 / 5;
/// How long after a moment its sound is guaranteed to be in the buffer.
pub const SETTLE_MS: u64 = 350;
/// How often the volume mixer is read.
const MIXER_CHECK: Duration = Duration::from_secs(1);
/// An AAC decoder outputs this much silence before the first real sample.
const PRIMING: i64 = AUDIO_FRAME as i64;
const FRAMES: usize = AUDIO_FRAME as usize;

#[derive(Clone, Copy)]
pub struct Config {
    /// 1.0 leaves the volume unchanged. No microphone when `None`.
    pub game_volume: f32,
    pub mic_volume: Option<f32>,
    pub bitrate: u32,
}

impl Config {
    pub fn tracks(&self) -> Vec<String> {
        let names: &[&str] = if self.mic_volume.is_some() { &["Jeu + micro", "Jeu", "Micro"] } else { &["Jeu"] };
        names.iter().map(|n| n.to_string()).collect()
    }
}

fn pcm() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: AUDIO_RATE,
        nAvgBytesPerSec: AUDIO_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// Float samples in the layout of the default output, which Windows hands over untouched.
unsafe fn output_format(devices: &IMMDeviceEnumerator) -> Result<WAVEFORMATEXTENSIBLE> {
    unsafe {
        let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let mix = client.GetMixFormat()?;
        let channels = (*mix).nChannels;
        let extended = (*mix).wFormatTag as u32 == WAVE_FORMAT_EXTENSIBLE;
        let mask = if extended { (*(mix as *const WAVEFORMATEXTENSIBLE)).dwChannelMask } else { 0 };
        CoTaskMemFree(Some(mix as _));
        Ok(WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: channels,
                nSamplesPerSec: AUDIO_RATE,
                nAvgBytesPerSec: AUDIO_RATE * 4 * channels as u32,
                nBlockAlign: 4 * channels,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
            dwChannelMask: mask,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        })
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Sound played by one process and its children.
unsafe fn process_client(pid: u32) -> Result<IAudioClient> {
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        // The blob points to our stack: it must never be freed by PROPVARIANT.
        let mut variant = ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of_val(&params) as u32,
            pBlobData: &mut params as *mut _ as *mut u8,
        };
        let (sender, done) = channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(sender).into();
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )?;
        done.recv_timeout(Duration::from_secs(5)).map_err(|_| windows::core::Error::from(E_FAIL))?;
        let (mut status, mut client): (_, Option<IUnknown>) = (S_OK, None);
        operation.GetActivateResult(&mut status, &mut client)?;
        status.ok()?;
        client.ok_or_else(|| windows::core::Error::from(E_POINTER))?.cast()
    }
}

unsafe fn mic_client() -> Result<IAudioClient> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eCapture, eConsole)?.Activate(CLSCTX_ALL, None)
    }
}

/// The game's slider in the Windows volume mixer. The sound reaches us after it,
/// so without a correction a game turned down would give a quiet clip.
unsafe fn mixer_slider(devices: &IMMDeviceEnumerator, pid: u32) -> Result<Option<f32>> {
    unsafe {
        let mut slider: Option<f32> = None;
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..outputs.GetCount()? {
            let Ok(manager) = outputs.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let sessions = manager.GetSessionEnumerator()?;
            for j in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(j)?.cast()?;
                if session.GetProcessId().is_ok_and(|p| p == pid) && session.GetState()? != AudioSessionStateExpired {
                    let volume = session.cast::<ISimpleAudioVolume>()?.GetMasterVolume()?;
                    slider = Some(slider.map_or(volume, |v| v.max(volume)));
                }
            }
        }
        Ok(slider)
    }
}

struct Source {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    timeline: Timeline,
    volume: f32,
    /// Float samples to bring down to stereo; 16-bit stereo when `None`.
    mix: Option<Vec<[f32; 2]>>,
    samples: Vec<i16>,
}

impl Source {
    unsafe fn start(
        client: IAudioClient,
        format: Option<WAVEFORMATEXTENSIBLE>,
        flags: u32,
        event: HANDLE,
        volume: f32,
    ) -> Result<Self> {
        unsafe {
            let stereo = pcm();
            let wanted = format.as_ref().map_or(&stereo as *const _, |f| f as *const _ as *const WAVEFORMATEX);
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                2_000_000,
                0,
                wanted,
                None,
            )?;
            client.SetEventHandle(event)?;
            let capture = client.GetService()?;
            client.Start()?;
            let mix = format.map(|f| downmix(f.Format.nChannels, f.dwChannelMask));
            Ok(Self { client, capture, timeline: Timeline::default(), volume, mix, samples: Vec::new() })
        }
    }

    unsafe fn read(&mut self, epoch: i64) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0u64);
                self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut time))?;
                let known = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && time > 0;
                let position = known.then(|| position(time as i64 - epoch));
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    self.samples.clear();
                    self.samples.resize(count as usize * 2, 0);
                } else {
                    self.convert(data, count as usize);
                }
                self.timeline.place(position, &self.samples);
                self.capture.ReleaseBuffer(count)?;
            }
            Ok(())
        }
    }

    /// Fills `samples` with 16-bit stereo at the wanted volume.
    unsafe fn convert(&mut self, data: *const u8, count: usize) {
        self.samples.clear();
        unsafe {
            match &self.mix {
                Some(mix) => {
                    let gain = self.volume * 32768.0;
                    let input = std::slice::from_raw_parts(data as *const f32, count * mix.len());
                    self.samples.extend(input.chunks_exact(mix.len()).flat_map(|frame| {
                        let side = |s: usize| frame.iter().zip(mix).map(|(v, m)| v * m[s]).sum::<f32>();
                        [(side(0) * gain) as i16, (side(1) * gain) as i16]
                    }));
                }
                None => {
                    let input = std::slice::from_raw_parts(data as *const i16, count * 2);
                    self.samples.extend(input.iter().map(|s| (*s as f32 * self.volume) as i16));
                }
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// 100 ns units to audio frames.
fn position(time: i64) -> i64 {
    (time as i128 * AUDIO_RATE as i128 / 10_000_000) as i64
}

fn time(position: i64) -> i64 {
    (position as i128 * 10_000_000 / AUDIO_RATE as i128) as i64
}

struct Aac {
    transform: IMFTransform,
    size: u32,
}

impl Aac {
    unsafe fn new(bitrate: u32) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_ALL)?;
            let kind = |format| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(t)
            };
            let input = kind(&MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_RATE * 4)?;
            let output = kind(&MFAudioFormat_AAC)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate / 8)?;
            transform.SetInputType(0, &input, 0)?;
            transform.SetOutputType(0, &output, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            let size = transform.GetOutputStreamInfo(0)?.cbSize;
            Ok(Self { transform, size })
        }
    }

    unsafe fn encode(&mut self, at: i64, samples: &[i16], mut packet: impl FnMut(i64, &[u8])) -> Result<()> {
        unsafe {
            let bytes = size_of_val(samples) as u32;
            let buffer = MFCreateMemoryBuffer(bytes)?;
            let mut start = std::ptr::null_mut();
            buffer.Lock(&mut start, None, None)?;
            std::ptr::copy_nonoverlapping(samples.as_ptr() as *const u8, start, bytes as usize);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(at)?;
            sample.SetSampleDuration(time(FRAMES as i64))?;
            self.transform.ProcessInput(0, &sample, 0)?;
            loop {
                let target = MFCreateSample()?;
                target.AddBuffer(&MFCreateMemoryBuffer(self.size)?)?;
                let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(target)), ..Default::default() }];
                let mut status = 0;
                let result = self.transform.ProcessOutput(0, &mut out, &mut status);
                let target = ManuallyDrop::take(&mut out[0].pSample).unwrap();
                drop(ManuallyDrop::take(&mut out[0].pEvents));
                match result {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    other => other?,
                }
                let buffer = target.ConvertToContiguousBuffer()?;
                let (mut start, mut length) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut start, None, Some(&mut length))?;
                packet(target.GetSampleTime()?, std::slice::from_raw_parts(start, length as usize));
                buffer.Unlock()?;
            }
        }
    }
}

/// Runs until `stop`. `sink` receives (track number from 1, time, AAC packet).
pub fn run(pid: u32, config: &Config, epoch: i64, stop: &AtomicBool, mut sink: impl FnMut(u8, i64, &[u8])) -> Result<()> {
    unsafe {
        let event = CreateEventW(None, false, false, None)?;
        // One missing source must not silence the other.
        let open = |what: &str, client: Result<IAudioClient>, format, flags, volume| {
            client
                .and_then(|c| Source::start(c, format, flags, event, volume))
                .inspect_err(|e| crate::log!("{what} indisponible : {e}"))
                .ok()
        };
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let format = output_format(&devices).ok();
        let mut game = open("son du jeu", process_client(pid), format, AUDCLNT_STREAMFLAGS_LOOPBACK, config.game_volume);
        let mut mic = config.mic_volume.and_then(|v| open("micro", mic_client(), None, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, v));

        let mut encoders = Vec::new();
        for _ in config.tracks() {
            encoders.push(Aac::new(config.bitrate)?);
        }
        let (mut checked, mut slider) = (None::<Instant>, None);
        let mut next = position(crate::app::now() - epoch);
        let (mut a, mut b, mut both) = ([0i16; FRAMES * 2], [0i16; FRAMES * 2], [0i16; FRAMES * 2]);
        while !stop.load(Relaxed) {
            WaitForSingleObject(event, 50);
            if checked.is_none_or(|t| t.elapsed() >= MIXER_CHECK) {
                checked = Some(Instant::now());
                let now = mixer_slider(&devices, pid).unwrap_or(None).or(slider);
                if now != slider {
                    crate::log!("jeu a {:.0} % dans le melangeur de Windows, compense dans le clip", now.unwrap_or(1.0) * 100.0);
                    slider = now;
                }
                if let Some(s) = &mut game {
                    s.volume = config.game_volume * makeup(slider);
                }
            }
            for (what, source) in [("son du jeu", &mut game), ("micro", &mut mic)] {
                if let Some(s) = source
                    && let Err(e) = s.read(epoch)
                {
                    crate::log!("{what} perdu : {e}");
                    *source = None;
                }
            }
            while next + FRAMES as i64 + DELAY <= position(crate::app::now() - epoch) {
                a.fill(0);
                b.fill(0);
                if let Some(s) = &mut game {
                    s.timeline.take(next, &mut a);
                }
                if let Some(s) = &mut mic {
                    s.timeline.take(next, &mut b);
                }
                for (m, (x, y)) in both.iter_mut().zip(a.iter().zip(&b)) {
                    *m = x.saturating_add(*y);
                }
                let blocks: &[&[i16]] = if encoders.len() == 1 { &[&a] } else { &[&both, &a, &b] };
                for (i, (encoder, block)) in encoders.iter_mut().zip(blocks).enumerate() {
                    encoder.encode(time(next - PRIMING), block, |at, data| sink(i as u8 + 1, at, data))?;
                }
                next += FRAMES as i64;
            }
        }
        let _ = CloseHandle(event);
        Ok(())
    }
}
