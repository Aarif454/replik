//! Records the game's own sound, without the rest of the computer, and the
//! microphone. Each goes to its own track, plus a mix that any player can read.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HSTRING, IUnknown, Interface, PWSTR, Ref, Result, implement};

use crate::clip::{AUDIO_FRAME, AUDIO_RATE, MIC};
use crate::programs;
use crate::timeline::{Timeline, downmix, makeup};

/// Time left to the sources to deliver before a block is considered complete.
const DELAY: i64 = AUDIO_RATE as i64 / 5;
/// How long after a moment its sound is guaranteed to be in the buffer.
pub const SETTLE_MS: u64 = 350;
/// How often the volume mixer is read.
const MIXER_CHECK: Duration = Duration::from_secs(1);
const FRAMES: usize = AUDIO_FRAME as usize;

#[derive(Clone)]
pub struct Config {
    /// 1.0 leaves the volume unchanged. No microphone when `None`.
    pub game_volume: f32,
    pub mic_volume: Option<f32>,
    /// The microphone chosen by the user, as Windows numbers it, or nothing for
    /// the one that Windows prefers.
    pub mic: String,
    /// Other programs, by executable name.
    pub apps: Vec<(String, f32)>,
}

impl Config {
    /// Names of the sources, in the order of their streams.
    pub fn sources(&self) -> Vec<String> {
        let mic = self.mic_volume.map(|_| MIC.to_string());
        ["Jeu".to_string()].into_iter().chain(mic).chain(self.apps.iter().map(|a| a.0.clone())).collect()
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

/// Takes the text away from Windows, which leaves it to us.
unsafe fn owned(text: PWSTR) -> String {
    unsafe {
        let copy = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as _));
        copy
    }
}

/// The microphone to use now, and its number: the chosen one if it is plugged
/// in, or the one that Windows prefers.
unsafe fn find_mic(devices: &IMMDeviceEnumerator, chosen: &str) -> Result<(IMMDevice, String)> {
    unsafe {
        let there = |d: &IMMDevice| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE);
        let mic = Some(chosen).filter(|c| !c.is_empty()).and_then(|c| devices.GetDevice(&HSTRING::from(c)).ok()).filter(there);
        let mic = mic.map_or_else(|| devices.GetDefaultAudioEndpoint(eCapture, eConsole), Ok)?;
        let id = owned(mic.GetId()?);
        Ok((mic, id))
    }
}

/// A microphone, as Windows numbers it and as people call it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mic {
    pub id: String,
    pub name: String,
}

/// The one that Windows prefers, and all those that are plugged in.
pub fn microphones() -> Result<(Option<Mic>, Vec<Mic>)> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let about = |d: IMMDevice| -> Result<Mic> {
            let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
            Ok(Mic { id: owned(d.GetId()?), name: owned(PropVariantToStringAlloc(&name)?) })
        };
        let list = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let all = (0..list.GetCount()?).filter_map(|i| about(list.Item(i).ok()?).ok()).collect();
        Ok((devices.GetDefaultAudioEndpoint(eCapture, eConsole).and_then(about).ok(), all))
    }
}

unsafe fn open_mic(mic: &IMMDevice, volume: f32, event: HANDLE) -> Result<Source> {
    // Test helper: the sound of a program instead of someone's real voice.
    if let Some(pid) = std::env::var("REPLIK_MICRO").ok().and_then(|p| p.parse().ok()) {
        return unsafe { Source::start(process_client(pid)?, None, AUDCLNT_STREAMFLAGS_LOOPBACK, event, volume) };
    }
    unsafe { Source::start(mic.Activate(CLSCTX_ALL, None)?, None, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, event, volume) }
}

/// Gives the sound of the microphone as it comes, in stereo, until `stop` or
/// until another microphone takes its place.
pub fn listen(chosen: &str, stop: &AtomicBool, mut heard: impl FnMut(&[i16])) -> Result<()> {
    unsafe {
        let event = CreateEventW(None, false, false, None)?;
        let mut run = || {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let (mic, id) = find_mic(&devices, chosen)?;
            let mut source = open_mic(&mic, 1.0, event)?;
            let mut checked = Instant::now();
            while !stop.load(Relaxed) {
                WaitForSingleObject(event, 50);
                if checked.elapsed() >= MIXER_CHECK {
                    checked = Instant::now();
                    if find_mic(&devices, chosen)?.1 != id {
                        break;
                    }
                }
                while source.packet()?.is_some() {
                    heard(&source.samples);
                }
            }
            Ok(())
        };
        let result = run();
        let _ = CloseHandle(event);
        result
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
        while let Some(time) = unsafe { self.packet()? } {
            self.timeline.place(time.map(|t| position(t - epoch)), &self.samples);
        }
        Ok(())
    }

    /// Puts what was just captured in `samples`, and gives its time if Windows
    /// knows it. `None` when there is nothing new.
    unsafe fn packet(&mut self) -> Result<Option<Option<i64>>> {
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(None);
            }
            let (mut data, mut count, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0u64);
            self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut time))?;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                self.samples.clear();
                self.samples.resize(count as usize * 2, 0);
            } else {
                self.convert(data, count as usize);
            }
            self.capture.ReleaseBuffer(count)?;
            let known = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && time > 0;
            Ok(Some(known.then_some(time as i64)))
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

    unsafe fn encode(&mut self, at: i64, samples: &[i16], packet: &mut dyn FnMut(&[u8])) -> Result<()> {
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
                packet(std::slice::from_raw_parts(start, length as usize));
                buffer.Unlock()?;
            }
        }
    }
}

/// The game always comes before this thread.
pub fn stay_behind() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Compresses a whole track at once, without disturbing the game. See `clip::Encode`.
pub fn compress(bitrate: u32, read: &mut dyn FnMut(&mut Vec<i16>) -> bool, out: &mut dyn FnMut(&[u8])) -> std::io::Result<()> {
    let mut run = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        stay_behind();
        let mut encoder = Aac::new(bitrate)?;
        let (mut block, mut at) = (Vec::new(), 0);
        while read(&mut block) {
            encoder.encode(time(at), &block, out)?;
            at += FRAMES as i64;
        }
        Result::Ok(())
    };
    run().map_err(std::io::Error::other)
}

enum Kind {
    Game(u32),
    /// The one chosen by the user, or nothing, and the one being used.
    Mic(String, String),
    /// The process being listened to, once the program is found.
    App(Option<u32>),
}

/// One of the sounds that make a clip.
struct Voice {
    name: String,
    kind: Kind,
    volume: f32,
    source: Option<Source>,
    slider: Option<f32>,
    block: [i16; FRAMES * 2],
}

impl Voice {
    fn new(name: &str, kind: Kind, volume: f32) -> Self {
        Self { name: name.into(), kind, volume, source: None, slider: None, block: [0; FRAMES * 2] }
    }

    /// One missing source must not silence the others.
    unsafe fn open(&mut self, format: Option<WAVEFORMATEXTENSIBLE>, event: HANDLE) {
        let source = unsafe {
            match self.kind {
                // See `follow_mic`.
                Kind::Mic(..) => return,
                Kind::Game(pid) | Kind::App(Some(pid)) => {
                    process_client(pid).and_then(|c| Source::start(c, format, AUDCLNT_STREAMFLAGS_LOOPBACK, event, self.volume))
                }
                Kind::App(None) => return,
            }
        };
        self.source = source.inspect_err(|e| crate::log!("son de {} indisponible : {e}", self.name)).ok();
    }

    /// Opens the microphone, again if it was unplugged or if another one takes
    /// its place.
    unsafe fn follow_mic(&mut self, devices: &IMMDeviceEnumerator, event: HANDLE) {
        let Kind::Mic(chosen, used) = &mut self.kind else { return };
        let found = unsafe { find_mic(devices, chosen) };
        let id = found.as_ref().map_or(String::new(), |(_, id)| id.clone());
        let new = *used != id;
        if self.source.is_some() && !new {
            return;
        }
        *used = id;
        let source = found.and_then(|(mic, _)| unsafe { open_mic(&mic, self.volume, event) });
        // Once for each microphone, and not at each try.
        if new {
            match &source {
                Ok(_) => crate::log!("micro ouvert{}", if *used == *chosen || chosen.is_empty() { "" } else { ", a la place de celui qui est choisi" }),
                Err(e) => crate::log!("micro indisponible : {e}"),
            }
        }
        self.source = source.ok();
    }

    /// The sound reaches us after the slider of the volume mixer: without a
    /// correction, a game turned down would give a quiet clip.
    fn follow(&mut self, slider: Option<f32>) {
        let slider = slider.or(self.slider);
        if slider != self.slider {
            let percent = slider.unwrap_or(1.0) * 100.0;
            crate::log!("{} a {percent:.0} % dans le melangeur de Windows, compense dans le clip", self.name);
            self.slider = slider;
        }
        if let Some(s) = &mut self.source {
            s.volume = self.volume * makeup(slider);
        }
    }
}

/// Finds the programs that started, stopped, or had their volume changed.
unsafe fn look_around(voices: &mut [Voice], devices: &IMMDeviceEnumerator, format: Option<WAVEFORMATEXTENSIBLE>, event: HANDLE) {
    let sliders = programs::sliders().unwrap_or_default();
    let has_apps = voices.iter().any(|v| matches!(v.kind, Kind::App(_)));
    let running = if has_apps { programs::running() } else { Vec::new() };
    for voice in voices {
        match voice.kind {
            Kind::Mic(..) => unsafe { voice.follow_mic(devices, event) },
            Kind::Game(pid) => {
                let mine = sliders.iter().filter(|(p, _)| *p == pid).map(|(_, s)| *s);
                voice.follow(mine.reduce(f32::max));
            }
            Kind::App(now) => {
                let found = programs::family(&running, &sliders, &voice.name);
                if let Some((pid, _)) = found
                    && now != Some(pid)
                {
                    crate::log!("son de {} : pid {pid}", voice.name);
                    voice.kind = Kind::App(Some(pid));
                    unsafe { voice.open(format, event) };
                }
                voice.follow(found.and_then(|f| f.1));
            }
        }
    }
}

/// Runs until `stop`. `sink` receives (source number from 1, time, raw samples),
/// without any sample when the source is silent.
pub fn run(pid: u32, config: &Config, epoch: i64, stop: &AtomicBool, mut sink: impl FnMut(u8, i64, &[u8])) -> Result<()> {
    unsafe {
        let event = CreateEventW(None, false, false, None)?;
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let format = output_format(&devices).ok();
        // In the same order as the tracks.
        let mut voices = vec![Voice::new("jeu", Kind::Game(pid), config.game_volume)];
        voices.extend(config.mic_volume.map(|v| Voice::new("micro", Kind::Mic(config.mic.clone(), "?".into()), v)));
        voices.extend(config.apps.iter().map(|(name, volume)| Voice::new(name, Kind::App(None), *volume)));
        voices.iter_mut().for_each(|v| v.open(format, event));

        let mut checked = None::<Instant>;
        let mut next = position(crate::app::now() - epoch);
        let mut bytes = Vec::with_capacity(FRAMES * 4);
        while !stop.load(Relaxed) {
            WaitForSingleObject(event, 50);
            if checked.is_none_or(|t| t.elapsed() >= MIXER_CHECK) {
                checked = Some(Instant::now());
                look_around(&mut voices, &devices, format, event);
            }
            for voice in &mut voices {
                if let Some(s) = &mut voice.source
                    && let Err(e) = s.read(epoch)
                {
                    crate::log!("son de {} perdu : {e}", voice.name);
                    voice.source = None;
                }
            }
            while next + FRAMES as i64 + DELAY <= position(crate::app::now() - epoch) {
                for (i, voice) in voices.iter_mut().enumerate() {
                    bytes.clear();
                    if let Some(s) = &mut voice.source {
                        s.timeline.take(next, &mut voice.block);
                        if voice.block.iter().any(|s| *s != 0) {
                            bytes.extend(voice.block.iter().flat_map(|s| s.to_le_bytes()));
                        }
                    }
                    sink(i as u8 + 1, time(next), &bytes);
                }
                next += FRAMES as i64;
            }
        }
        let _ = CloseHandle(event);
        Ok(())
    }
}
