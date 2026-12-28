//! Ties everything together: watches for a game, records it, listens to the key.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::clip::{self, Format, Message, VIDEO};
use crate::ring::Ring;
use crate::video::{self, Stats};
use crate::settings::{self, App, Settings};
use crate::system::data_folder;
use crate::tray::{self, Tray};
use crate::{audio, chime, game, install, log, system, toast};

struct Options {
    settings: Settings,
    game: Option<String>,
    /// Test helpers: save a clip, or quit, after that many seconds of capture.
    clip_after: Option<u64>,
    quit_after: Option<u64>,
}

impl Options {
    fn new(settings: Settings) -> Self {
        Self { settings, game: None, clip_after: None, quit_after: None }
    }
}

const HELP: &str = "replik               enregistreur, avec son icone pres de l'horloge (s'installe la premiere fois)
replik --fenetre     reglages et clips
replik --couper DE VERS DEBUT FIN     coupe un clip, en secondes
replik --alleger DE VERS MO           copie legere d'un clip
replik --copier FICHIER               met un fichier dans le presse-papiers
replik [options]     essai sans icone, qui ignore les reglages enregistres
  --duree 120        secondes gardees en arriere (15 a 300)
  --debit 10         megabits par seconde
  --fps 60           images par seconde
  --hauteur 1080     hauteur de l'image
  --son 100          volume du jeu, en %
  --micro 100        volume du micro, en % (0 : pas de micro)
  --applis A,B       autres programmes a enregistrer (aucun par defaut)
  --dossier CHEMIN   ou ranger les clips (Videos\\Replik par defaut)
  --jeu NOM          ne suivre que cet executable (sans .exe)
  --titre TITRE      test : faire comme si la fenetre qui porte ce titre etait devant
  --clip-apres N     test : clip automatique apres N secondes
  --quitter-apres N  test : quitter apres N secondes de capture";

fn options() -> std::result::Result<Options, String> {
    let mut o = Options::new(Settings::new(system::default_clips()));
    let s = &mut o.settings;
    s.apps.clear();
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| HELP.to_string())?;
        let number = |min, max| match value.parse::<f64>() {
            Ok(n) => Ok(n.clamp(min, max) as u32),
            Err(_) => Err(format!("{name} attend un nombre")),
        };
        match name.as_str() {
            "--duree" => s.seconds = number(15.0, 300.0)?,
            "--debit" => s.megabits = number(1.0, 100.0)?,
            "--fps" => s.fps = number(10.0, 240.0)?,
            "--hauteur" => s.height = number(240.0, 2160.0)?,
            "--son" => s.game_volume = number(0.0, 400.0)?,
            "--micro" => {
                s.mic_volume = number(0.0, 400.0)?;
                s.mic = s.mic_volume > 0;
            }
            "--applis" => {
                let on = |name: &str| App { name: name.into(), on: true, volume: 100 };
                s.apps = value.split(',').filter(|n| !n.is_empty()).map(on).collect();
            }
            "--dossier" => s.folder = value.clone().into(),
            "--jeu" => o.game = Some(value.trim_end_matches(".exe").to_string()),
            "--titre" => game::PRETEND.set(value.clone()).unwrap_or_default(),
            "--clip-apres" => o.clip_after = Some(number(0.0, 1e6)? as u64),
            "--quitter-apres" => o.quit_after = Some(number(0.0, 1e6)? as u64),
            _ => return Err(HELP.into()),
        }
    }
    Ok(o)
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
    game: game::Game,
    stop: Arc<AtomicBool>,
    capture: JoinHandle<()>,
    sound: JoinHandle<()>,
    packets: Sender<Message>,
    /// Held by whoever still works on the buffer or on a clip.
    busy: Sender<()>,
    idle: Receiver<()>,
    stats: Arc<Stats>,
    started: Instant,
}

impl Recording {
    fn start(game: game::Game, s: &Settings, epoch: i64, buffer: &std::path::Path) -> std::io::Result<Self> {
        let bitrate = s.megabits * 1_000_000;
        let sound_config = audio::Config {
            game_volume: s.game_volume as f32 / 100.0,
            mic_volume: s.mic.then_some(s.mic_volume as f32 / 100.0),
            mic: s.mic_device.clone(),
            apps: s
                .apps
                .iter()
                .filter(|a| a.on && !a.name.eq_ignore_ascii_case(&game.name))
                .map(|a| (a.name.clone(), a.volume as f32 / 100.0))
                .collect(),
        };
        let sources = sound_config.sources();
        // Room for the peaks, plus half a minute that a save can read in peace.
        let raw_sound = clip::AUDIO_RATE as u64 * 4 * sources.len() as u64;
        let capacity = (bitrate as u64 / 8 * 3 / 2 + raw_sound) * (s.seconds as u64 + 30);
        let ring = Ring::create(buffer, capacity, (s.seconds as i64 + 5) * 10_000_000)?;
        let (packets, received) = channel();
        let (busy, idle) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        log!("jeu : {} ({}, pid {})", game.title, game.name, game.pid);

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

        let config = video::Config { fps: s.fps, height: s.height, bitrate };
        let (sender, flag, shared) = (packets.clone(), stop.clone(), stats.clone());
        let window = game.window.0 as isize;
        let storing = busy.clone();
        let capture = std::thread::Builder::new().name("capture".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let opened = |width, height| -> crate::encoder::Sink {
                let format = Format { width, height, fps: config.fps, audio: sources, audio_bitrate: 192_000, encode: audio::compress };
                std::thread::Builder::new()
                    .name("tampon".into())
                    .spawn(move || {
                        clip::store(received, ring, format);
                        drop(storing);
                    })
                    .expect("thread");
                Box::new(move |time, key, data| {
                    let _ = sender.send(Message::Packet { stream: VIDEO, key, time, data: data.to_vec() });
                })
            };
            if let Err(e) = video::run(HWND(window as _), &config, epoch, shared, &flag, opened) {
                log!("capture arretee : {e}");
            }
        })?;
        Ok(Self { game, stop, capture, sound, packets, busy, idle, stats, started: Instant::now() })
    }

    fn save(&self, s: &Settings, epoch: i64) {
        let asked = Instant::now();
        let path = clip_path(&s.folder, &self.game.title);
        let shown = path.display().to_string();
        let writing = self.busy.clone();
        let message = s.toast.then_some(self.game.window.0 as isize);
        // Told at once: this moment is what the clip ends with, whatever the time
        // it takes to write it. The rare failures are told when they happen.
        if s.chime {
            chime::play(!s.chime_name.is_empty(), s.chime_volume);
        }
        if let Some(near) = message {
            toast::show("Clip enregistré", true, near);
        }
        let done = move |result: std::io::Result<clip::Saved>| {
            let _writing = writing;
            match result {
                Ok(s) => {
                    let took = asked.elapsed().as_millis();
                    log!("clip : {shown} | {:.1} s | {:.1} Mo | pret en {took} ms", s.seconds, s.bytes as f64 / 1e6);
                }
                Err(e) => {
                    log!("clip impossible : {e}");
                    if let Some(near) = message {
                        toast::show("Clip non enregistré", false, near);
                    }
                }
            }
        };
        let message = Message::Save { seconds: s.seconds, until: now() - epoch, voice: s.voice(), path, done: Box::new(done) };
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
        // Until the clips are written and the buffer erased.
        drop((self.packets, self.busy));
        let _ = self.idle.recv_timeout(Duration::from_secs(10));
        log!("fin de la capture de {}", self.game.title);
    }
}

thread_local! {
    static KEY: Cell<u16> = const { Cell::new(0) };
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    static HELD: Cell<bool> = const { Cell::new(false) };
    static CLICK: Cell<Option<u32>> = const { Cell::new(None) };
    /// Sent by Windows when the taskbar restarts and forgets every icon.
    static TASKBAR: Cell<u32> = const { Cell::new(0) };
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
                let e0 = key.Flags & RI_KEY_E0 as u16 != 0;
                if key.VKey == KEY.get() && (e0 || !settings::extended(key.VKey)) {
                    let down = key.Flags & RI_KEY_BREAK as u16 == 0;
                    if down && !HELD.replace(down) {
                        PRESSED.set(true);
                    }
                    HELD.set(down);
                }
            }
        } else if message == tray::MESSAGE {
            CLICK.set(Some(l.0 as u32));
        } else if message == TASKBAR.get() && message != 0 {
            CLICK.set(Some(message));
        } else if message == WM_CLOSE {
            // Asked from outside, by an update for instance: end properly.
            CLICK.set(Some(message));
            return LRESULT(0);
        }
        DefWindowProcW(window, message, w, l)
    }
}

/// A window nobody sees: it receives the key and the clicks on the icon, and
/// its title tells the other window what is being recorded.
unsafe fn hidden_window(class: &HSTRING) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let about = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&about);
        let window =
            CreateWindowExW(WS_EX_TOOLWINDOW, class, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None)?;
        let keyboard = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: window };
        RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32)?;
        TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        Ok(window)
    }
}

/// Follows the settings file, that the other window writes.
struct Watch {
    path: PathBuf,
    seen: Option<SystemTime>,
}

impl Watch {
    fn new() -> Self {
        let path = system::settings_path();
        Self { seen: Self::stamp(&path), path }
    }

    fn stamp(path: &std::path::Path) -> Option<SystemTime> {
        path.metadata().and_then(|m| m.modified()).ok()
    }

    fn changed(&mut self) -> bool {
        let now = Self::stamp(&self.path);
        now.is_some() && std::mem::replace(&mut self.seen, now) != now
    }
}

pub fn run() -> Result<()> {
    let first = std::env::args().nth(1);
    match first.as_deref() {
        Some("--fenetre") => {
            crate::window::run();
            Ok(())
        }
        Some("--fenetre-suite") => {
            // The window of the previous version is closing.
            let asked = Instant::now();
            while system::open_window().is_some() && asked.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(200));
            crate::window::run();
            Ok(())
        }
        Some("--couper") => {
            let args: Vec<_> = std::env::args().skip(2).collect();
            if let [from, to, start, end] = &args[..]
                && let (Ok(start), Ok(end)) = (start.parse(), end.parse())
            {
                let asked = Instant::now();
                let result = crate::cut::cut(from.as_ref(), to.as_ref(), start, end, crate::recode::recode);
                log!("coupe exacte : {result:?} en {} ms", asked.elapsed().as_millis());
            } else {
                println!("{HELP}");
            }
            Ok(())
        }
        Some("--copier") => {
            let file = std::env::args().nth(2).unwrap_or_default();
            log!("copie : {:?}", system::copy_file(file.as_ref()));
            Ok(())
        }
        Some("--alleger") => {
            let args: Vec<_> = std::env::args().skip(2).collect();
            if let [from, to, megabytes] = &args[..]
                && let Ok(limit) = megabytes.parse::<u64>()
            {
                let asked = Instant::now();
                let (recode, resound) = (crate::recode::recode, crate::recode::resound);
                let result =
                    crate::share::lighten(from.as_ref(), to.as_ref(), limit * 1_000_000, recode, resound, &Arc::default());
                log!("allege : {result:?} en {} ms", asked.elapsed().as_millis());
            } else {
                println!("{HELP}");
            }
            Ok(())
        }
        Some("--lien") => {
            // Given by a web page: kept only if it is one of the known orders.
            let address = std::env::args().nth(2).unwrap_or_default();
            if crate::links::order(&address).is_some() {
                system::leave_order(&address);
                crate::window::run();
            }
            Ok(())
        }
        Some("--maj") => {
            let _ = std::fs::create_dir_all(data_folder());
            *crate::LOG.lock().unwrap() = std::fs::File::create(data_folder().join("maj.log")).ok();
            match install::update() {
                Ok(Some(version)) => log!("version {version} installee"),
                Ok(None) => log!("deja a jour : {}", env!("CARGO_PKG_VERSION")),
                Err(e) => log!("mise a jour impossible : {e}"),
            }
            Ok(())
        }
        Some("--desinstaller") => {
            install::uninstall();
            Ok(())
        }
        None if !install::installed() && install::possible() => {
            install::install();
            Ok(())
        }
        None | Some("--discret" | "--relance") => {
            let quiet = first.is_some();
            if first.as_deref() == Some("--relance") {
                // The previous version is leaving.
                let asked = Instant::now();
                while system::recorder_status().is_some() && asked.elapsed() < Duration::from_secs(20) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            // Started again while already there: the user wants to see it.
            if !system::alone("verrou") {
                if !quiet {
                    system::start_self(Some("--fenetre"));
                }
                return Ok(());
            }
            let watch = Watch::new();
            let settings = system::load_settings();
            if install::installed() {
                install::forget_old_versions();
                if install::register() && settings.toast {
                    unsafe {
                        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                        toast::show("Replik mis à jour", true, GetForegroundWindow().0 as isize);
                    }
                }
            }
            if watch.seen.is_none() {
                let _ = settings.save(&watch.path);
            }
            if !quiet {
                system::start_self(Some("--fenetre"));
            }
            // Test helper, as `--titre` but with everything else as usual.
            if let Ok(title) = std::env::var("REPLIK_TITRE") {
                let _ = game::PRETEND.set(title);
            }
            record(Options::new(settings), Some(watch))
        }
        Some(_) => match options() {
            Ok(o) => record(o, None),
            Err(help) => {
                println!("{help}");
                Ok(())
            }
        },
    }
}

/// Looks for a new version from time to time, never during a game. The network
/// is left to another process, that ends right after.
struct Upkeep {
    exe: PathBuf,
    seen: Option<SystemTime>,
    next: Instant,
    /// Waits between the first looks. The network may not be there yet when
    /// Windows has just started.
    waits: std::vec::IntoIter<u64>,
}

impl Upkeep {
    fn new() -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        Self { seen: Watch::stamp(&exe), exe, next: Instant::now() + Duration::from_secs(2), waits: vec![60, 600].into_iter() }
    }

    /// True once another version took the place of this one.
    fn replaced(&mut self) -> bool {
        if Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_secs(self.waits.next().unwrap_or(4 * 3600));
            system::start_self(Some("--maj"));
        }
        let now = Watch::stamp(&self.exe);
        now.is_some() && now != self.seen
    }
}

/// Those of a Replik that was killed, or of a computer that lost power.
fn forget_old_buffers() {
    let files = std::fs::read_dir(data_folder()).into_iter().flatten().flatten();
    for file in files.filter(|f| f.file_name().to_string_lossy().starts_with("tampon")) {
        let _ = std::fs::remove_file(file.path());
    }
}

/// Watches for games and records them. `watch` is `None` for a test run, which
/// has no icon and ends by itself.
fn record(mut o: Options, mut watch: Option<Watch>) -> Result<()> {
    let _ = std::fs::create_dir_all(data_folder());
    *crate::LOG.lock().unwrap() = std::fs::File::create(data_folder().join("replik.log")).ok();
    let window = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        hidden_window(&system::instance(if watch.is_some() { "moteur" } else { "essai" }))?
    };
    KEY.set(o.settings.key);
    let tray = if watch.is_some() { Some(Tray::new(window)?) } else { None };
    let epoch = now();
    let describe = |s: &Settings| {
        log!("pret : {} s en arriere, touche {}, clips dans {}", s.seconds, system::key_name(s.key), s.folder.display())
    };
    describe(&o.settings);
    // The previous buffer may still be read by a save: each one has its name.
    let kind = if watch.is_some() { "tampon" } else { "essai" };
    let mut buffers = (0..).map(|n| data_folder().join(format!("{kind}-{n}.bin")));
    if watch.is_some() {
        forget_old_buffers();
    }
    // A window that refused to be captured, left alone for a while.
    let mut refused: Option<(HWND, Instant)> = None;
    let mut finder = game::Finder::default();

    // Only the installed Replik keeps itself up to date.
    let mut upkeep = (watch.is_some() && install::installed()).then(Upkeep::new);

    let mut recording: Option<Recording> = None;
    let mut pressed: Option<Instant> = None;
    let mut shown: Option<Option<(String, String)>> = None;
    let (mut checked, mut reported) = (Instant::now(), Instant::now());
    let (mut clipped, mut encoded) = (false, 0);
    loop {
        let current = recording.as_ref().map(|r| (r.game.title.clone(), r.game.name.clone()));
        if shown.as_ref() != Some(&current) {
            unsafe {
                let _ = SetWindowTextW(window, &HSTRING::from(system::status_title(current.as_ref().map(|(t, n)| (t.as_str(), n.as_str())))));
            }
            if let Some(tray) = &tray {
                tray.show(current.as_ref().map(|(title, _)| title.as_str()));
            }
            shown = Some(current);
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, 500, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        match CLICK.take() {
            Some(event) if event == TASKBAR.get() => shown = None,
            Some(event) => match tray::clicked(window, event) {
                Some(tray::Choice::Open) => {
                    system::start_self(Some("--fenetre"));
                }
                Some(tray::Choice::Quit) => {
                    recording.take().into_iter().for_each(Recording::finish);
                    return Ok(());
                }
                None => {}
            },
            None => {}
        }
        // Clips are named by the second, and nobody wants the same one twice.
        if PRESSED.replace(false) && pressed.is_none_or(|p| p.elapsed() > Duration::from_millis(1100)) {
            pressed = Some(Instant::now());
            match &recording {
                Some(r) => r.save(&o.settings, epoch),
                None => log!("aucun jeu en cours : rien a clipper"),
            }
        }
        if checked.elapsed() < Duration::from_millis(900) {
            continue;
        }
        checked = Instant::now();
        if watch.as_mut().is_some_and(Watch::changed) {
            let old = std::mem::replace(&mut o.settings, system::load_settings());
            describe(&o.settings);
            KEY.set(o.settings.key);
            // The user has just said that this is not a game.
            let unwanted = |r: &Recording| game::choice(&o.settings.games, &r.game.name) == Some(false);
            if recording.as_ref().is_some_and(unwanted) {
                recording.take().unwrap().finish();
            }
            if !old.records_like(&o.settings)
                && let Some(r) = recording.take()
            {
                let game = r.game.clone();
                r.finish();
                encoded = 0;
                match Recording::start(game, &o.settings, epoch, &buffers.next().unwrap()) {
                    Ok(r) => recording = Some(r),
                    Err(e) => log!("demarrage impossible : {e}"),
                }
            }
        }
        if recording.as_ref().is_some_and(|r| r.capture.is_finished()) {
            let r = recording.take().unwrap();
            // A window that closes, or changes size, may come back at once.
            let expected = r.stats.resized.load(Relaxed) || !game::shown(r.game.window);
            if r.started.elapsed() < Duration::from_secs(5) && !expected {
                refused = Some((r.game.window, Instant::now()));
            }
            r.finish();
        }
        let found = finder.in_front(o.game.as_deref(), &o.settings.games);
        if let Some(game) = found
            && recording.as_ref().is_none_or(|r| r.game.pid != game.pid || !game::shown(r.game.window))
            && refused.is_none_or(|(window, when)| window != game.window || when.elapsed() > Duration::from_secs(60))
        {
            if let Some(old) = recording.take() {
                old.finish();
            }
            encoded = 0;
            match Recording::start(game, &o.settings, epoch, &buffers.next().unwrap()) {
                Ok(r) => recording = Some(r),
                Err(e) => log!("demarrage impossible : {e}"),
            }
        }
        let Some(r) = &recording else {
            if upkeep.as_mut().is_some_and(Upkeep::replaced) {
                log!("nouvelle version : redemarrage");
                if system::start_self(Some("--relance")) {
                    return Ok(());
                }
                // Blocked by an antivirus, for instance: this one keeps going.
                log!("elle refuse de demarrer, retour a l'ancienne");
                install::restore();
                upkeep = None;
            }
            continue;
        };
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
            r.save(&o.settings, epoch);
        }
        if o.quit_after.is_some_and(|n| running >= n) {
            recording.take().unwrap().finish();
            return Ok(());
        }
    }
}
