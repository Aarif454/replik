//! Ties everything together: watches for a game, records it, listens to the key.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_INSERT;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

use crate::clip::{self, Format, Message, VIDEO};
use crate::ring::Ring;
use crate::video::{self, Stats};
use crate::{audio, game, log};

struct Options {
    seconds: u32,
    megabits: f64,
    fps: u32,
    height: u32,
    /// Percentages; 0 removes the microphone from the clips.
    game_volume: f32,
    mic_volume: f32,
    folder: PathBuf,
    game: Option<String>,
    title: Option<String>,
    /// Test helpers: save a clip, or quit, after that many seconds of capture.
    clip_after: Option<u64>,
    quit_after: Option<u64>,
}

const HELP: &str = "replik [options]
  --duree 120        secondes gardees en arriere (15 a 300)
  --debit 10         megabits par seconde
  --fps 60           images par seconde
  --hauteur 1080     hauteur de l'image
  --son 100          volume du jeu, en %
  --micro 100        volume du micro, en % (0 : pas de micro)
  --dossier CHEMIN   ou ranger les clips (Videos\\Replik par defaut)
  --jeu NOM          ne suivre que cet executable (sans .exe)
  --titre TITRE      test : suivre la fenetre qui porte ce titre
  --clip-apres N     test : clip automatique apres N secondes
  --quitter-apres N  test : quitter apres N secondes de capture";

fn options() -> std::result::Result<Options, String> {
    let mut o = Options {
        seconds: 120,
        megabits: 10.0,
        fps: 60,
        height: 1080,
        game_volume: 100.0,
        mic_volume: 100.0,
        folder: videos_folder().join("Replik"),
        game: None,
        title: None,
        clip_after: None,
        quit_after: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| HELP.to_string())?;
        let number = || value.parse::<f64>().map_err(|_| format!("{name} attend un nombre"));
        match name.as_str() {
            "--duree" => o.seconds = number()?.clamp(15.0, 300.0) as u32,
            "--debit" => o.megabits = number()?.clamp(1.0, 100.0),
            "--fps" => o.fps = number()?.clamp(10.0, 240.0) as u32,
            "--hauteur" => o.height = number()?.clamp(240.0, 2160.0) as u32,
            "--son" => o.game_volume = number()?.clamp(0.0, 400.0) as f32,
            "--micro" => o.mic_volume = number()?.clamp(0.0, 400.0) as f32,
            "--dossier" => o.folder = value.clone().into(),
            "--jeu" => o.game = Some(value.trim_end_matches(".exe").to_string()),
            "--titre" => o.title = Some(value.clone()),
            "--clip-apres" => o.clip_after = Some(number()? as u64),
            "--quitter-apres" => o.quit_after = Some(number()? as u64),
            _ => return Err(HELP.into()),
        }
    }
    Ok(o)
}

fn videos_folder() -> PathBuf {
    unsafe {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) else { return ".".into() };
        let folder = path.to_string().unwrap_or_default();
        CoTaskMemFree(Some(path.0 as _));
        folder.into()
    }
}

fn data_folder() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Replik")
}

/// Now, in 100 ns units, on the clock shared by the video and audio captures.
pub fn now() -> i64 {
    let (mut count, mut frequency) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (count as i128 * 10_000_000 / frequency.max(1) as i128) as i64
}

/// Memory in use, and the part that belongs to Replik alone, in megabytes.
fn memory_mb() -> (f64, f64) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut counters as *mut _ as _, size);
    }
    (counters.WorkingSetSize as f64 / 1048576.0, counters.PrivateUsage as f64 / 1048576.0)
}

fn clip_path(folder: &std::path::Path, game: &str) -> PathBuf {
    let t = unsafe { GetLocalTime() };
    folder.join(game).join(format!(
        "{game} {:04}-{:02}-{:02} {:02}-{:02}-{:02}.mp4",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ))
}

struct Recording {
    name: String,
    pid: u32,
    stop: Arc<AtomicBool>,
    capture: JoinHandle<()>,
    sound: JoinHandle<()>,
    packets: Sender<Message>,
    stats: Arc<Stats>,
    started: Instant,
}

impl Recording {
    fn start(game: game::Game, o: &Options, epoch: i64) -> std::io::Result<Self> {
        let folder = data_folder();
        std::fs::create_dir_all(&folder)?;
        let bitrate = (o.megabits * 1e6) as u32;
        // Room for the peaks, plus half a minute that a save can read in peace.
        let capacity = bitrate as u64 / 8 * (o.seconds as u64 + 30) * 3 / 2;
        let ring = Ring::create(&folder.join("tampon.bin"), capacity, (o.seconds as i64 + 5) * 10_000_000)?;
        let (packets, received) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        log!("jeu : {} (pid {})", game.name, game.pid);

        let sound_config = audio::Config {
            game_volume: o.game_volume / 100.0,
            mic_volume: (o.mic_volume > 0.0).then_some(o.mic_volume / 100.0),
            bitrate: 192_000,
        };
        let tracks = sound_config.tracks();
        let (sender, flag, pid) = (packets.clone(), stop.clone(), game.pid);
        let sound = std::thread::Builder::new().name("son".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let sink = |stream, time, data: &[u8]| {
                let _ = sender.send(Message::Packet { stream, key: true, time, data: data.to_vec() });
            };
            if let Err(e) = audio::run(pid, &sound_config, epoch, &flag, sink) {
                log!("son arrete : {e}");
            }
        })?;

        let config = video::Config { fps: o.fps, height: o.height, bitrate };
        let (sender, flag, shared) = (packets.clone(), stop.clone(), stats.clone());
        let window = game.window.0 as isize;
        let capture = std::thread::Builder::new().name("capture".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let opened = |width, height| -> crate::encoder::Sink {
                let format = Format { width, height, fps: config.fps, audio: tracks, audio_bitrate: sound_config.bitrate };
                std::thread::Builder::new()
                    .name("tampon".into())
                    .spawn(move || clip::store(received, ring, format))
                    .expect("thread");
                Box::new(move |time, key, data| {
                    let _ = sender.send(Message::Packet { stream: VIDEO, key, time, data: data.to_vec() });
                })
            };
            if let Err(e) = video::run(HWND(window as _), &config, epoch, shared, &flag, opened) {
                log!("capture arretee : {e}");
            }
        })?;
        Ok(Self { name: game.name, pid: game.pid, stop, capture, sound, packets, stats, started: Instant::now() })
    }

    fn save(&self, o: &Options, epoch: i64) {
        let asked = Instant::now();
        let path = clip_path(&o.folder, &self.name);
        let shown = path.display().to_string();
        let done = move |result: std::io::Result<clip::Saved>| match result {
            Ok(s) => {
                let took = asked.elapsed().as_millis();
                log!("clip : {shown} | {:.1} s | {:.1} Mo | pret en {took} ms", s.seconds, s.bytes as f64 / 1e6);
                unsafe {
                    let _ = PlaySoundW(w!("SystemAsterisk"), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
                }
            }
            Err(e) => log!("clip impossible : {e}"),
        };
        let message = Message::Save { seconds: o.seconds, until: now() - epoch, path, done: Box::new(done) };
        let packets = self.packets.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(audio::SETTLE_MS));
            let _ = packets.send(message);
        });
    }

    fn finish(self) {
        self.stop.store(true, Relaxed);
        let _ = self.capture.join();
        let _ = self.sound.join();
        log!("fin de la capture de {}", self.name);
    }
}

thread_local! {
    static PRESSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Raw input only listens: the game still receives the key.
unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_INPUT {
            let mut input = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            let read = GetRawInputData(
                HRAWINPUT(l.0 as _),
                RID_INPUT,
                Some(&mut input as *mut _ as _),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if read != u32::MAX && input.header.dwType == RIM_TYPEKEYBOARD.0 {
                let key = input.data.keyboard;
                // E0 tells the real Insert key from the numeric pad's 0.
                if key.VKey == VK_INSERT.0 && key.Flags & RI_KEY_E0 as u16 != 0 {
                    let down = key.Flags & RI_KEY_BREAK as u16 == 0;
                    if down && !HELD.replace(down) {
                        PRESSED.set(true);
                    }
                    HELD.set(down);
                }
            }
        }
        DefWindowProcW(window, message, w, l)
    }
}

unsafe fn listen_to_keyboard() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("Replik"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("Replik"),
            w!("Replik"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )?;
        let keyboard = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: window };
        RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32)?;
        Ok(window)
    }
}

pub fn run() -> Result<()> {
    let o = match options() {
        Ok(o) => o,
        Err(help) => {
            println!("{help}");
            return Ok(());
        }
    };
    let _ = std::fs::create_dir_all(data_folder());
    *crate::LOG.lock().unwrap() = std::fs::File::create(data_folder().join("replik.log")).ok();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        listen_to_keyboard()?;
    }
    let epoch = now();
    log!("pret : {} s en arriere, touche Inser, clips dans {}", o.seconds, o.folder.display());

    let mut recording: Option<Recording> = None;
    let (mut checked, mut reported) = (Instant::now(), Instant::now());
    let (mut clipped, mut encoded) = (false, 0);
    loop {
        unsafe {
            MsgWaitForMultipleObjects(None, false, 500, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        if PRESSED.replace(false) {
            match &recording {
                Some(r) => r.save(&o, epoch),
                None => log!("aucun jeu en cours : rien a clipper"),
            }
        }
        if checked.elapsed() < Duration::from_millis(900) {
            continue;
        }
        checked = Instant::now();
        if recording.as_ref().is_some_and(|r| r.capture.is_finished()) {
            recording.take().unwrap().finish();
        }
        let found = match &o.title {
            Some(title) => game::titled(title),
            None => game::in_front(o.game.as_deref()),
        };
        if let Some(game) = found
            && recording.as_ref().is_none_or(|r| r.pid != game.pid)
        {
            if let Some(old) = recording.take() {
                old.finish();
            }
            encoded = 0;
            match Recording::start(game, &o, epoch) {
                Ok(r) => recording = Some(r),
                Err(e) => log!("demarrage impossible : {e}"),
            }
        }
        let Some(r) = &recording else { continue };
        if reported.elapsed() >= Duration::from_secs(10) {
            let total = r.stats.encoded.load(Relaxed);
            let (memory, own) = memory_mb();
            log!(
                "{:.1} i/s | {} ratees | plus long trou {:.0} ms | {memory:.0} Mo de RAM, dont {own:.0} a lui",
                (total - encoded) as f64 / reported.elapsed().as_secs_f64(),
                r.stats.dropped.load(Relaxed),
                r.stats.worst_gap.swap(0, Relaxed) as f64 / 1e4
            );
            (encoded, reported) = (total, Instant::now());
        }
        let running = r.started.elapsed().as_secs();
        if !clipped && o.clip_after.is_some_and(|n| running >= n) {
            clipped = true;
            r.save(&o, epoch);
        }
        if o.quit_after.is_some_and(|n| running >= n) {
            recording.take().unwrap().finish();
            return Ok(());
        }
    }
}
