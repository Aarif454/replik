//! Finds which game is being played, from the outside: nothing is read from or
//! loaded into the game's process.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use crate::games;
use crate::settings::GameChoice;

#[derive(Clone)]
pub struct Game {
    pub window: HWND,
    pub pid: u32,
    /// Executable name without its extension.
    pub name: String,
    /// The name people know, which can also name a file.
    pub title: String,
}

/// Smaller windows are launchers, or games still starting.
const SMALLEST: (i32, i32) = (640, 360);
/// Windows may take a while to recognise a new game.
const DOUBT: Duration = Duration::from_secs(20);

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&path[..length as usize]))
    }
}

fn pid_of(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

fn text_of(window: HWND) -> String {
    let mut text = [0u16; 256];
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

/// Whether Windows itself has seen a game in this file. It keeps that list for
/// its own game bar.
fn known_to_windows(path: &str) -> bool {
    unsafe {
        let mut list = HKEY::default();
        let place = w!("System\\GameConfigStore\\Children");
        if RegOpenKeyExW(HKEY_CURRENT_USER, place, None, KEY_READ, &mut list).is_err() {
            return false;
        }
        let mut found = false;
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            if RegEnumKeyExW(list, i, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None).is_err() {
                break;
            }
            let mut file = [0u16; 1024];
            let mut bytes = size_of_val(&file) as u32;
            let to = Some(file.as_mut_ptr() as _);
            let read = RegGetValueW(list, PCWSTR(name.as_ptr()), w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, to, Some(&mut bytes));
            if read.is_ok() {
                let length = file.iter().position(|c| *c == 0).unwrap_or(file.len());
                if String::from_utf16_lossy(&file[..length]).eq_ignore_ascii_case(path) {
                    found = true;
                    break;
                }
            }
        }
        let _ = RegCloseKey(list);
        found
    }
}

fn files_in(folder: &Path, extension: &str) -> impl Iterator<Item = String> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    files.filter(move |f| f.extension().is_some_and(|e| e == extension)).filter_map(|f| std::fs::read_to_string(f).ok())
}

/// The name of the game on Steam or Epic Games, read from their own files.
fn shop_name(path: &str) -> Option<String> {
    if let Some(games::Place { steam: Some(steam), folder }) = games::place(path) {
        return files_in(steam.as_ref(), "acf")
            .find(|text| games::steam_value(text, "installdir").is_some_and(|d| d.eq_ignore_ascii_case(folder)))
            .and_then(|text| games::steam_value(&text, "name"));
    }
    let epic = std::env::var_os("ProgramData")?;
    let epic = Path::new(&epic).join("Epic\\EpicGamesLauncher\\Data\\Manifests");
    files_in(&epic, "item").find_map(|text| {
        let about: serde_json::Value = serde_json::from_str(&text).ok()?;
        let folder = about["InstallLocation"].as_str()?.replace('/', "\\");
        let inside = path.get(..folder.len())?.eq_ignore_ascii_case(&folder) && path[folder.len()..].starts_with('\\');
        (inside && !folder.is_empty()).then(|| about["DisplayName"].as_str().map(str::to_string))?
    })
}

/// The part of the window that belongs to the game, without its title bar and
/// borders, on the screen. With the whole window, as it is captured.
fn areas(window: HWND) -> Option<(RECT, RECT)> {
    unsafe {
        let (mut inside, mut whole, mut corner) = (RECT::default(), RECT::default(), POINT::default());
        GetClientRect(window, &mut inside).ok()?;
        let size = size_of::<RECT>() as u32;
        DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, &mut whole as *mut _ as _, size).ok()?;
        ClientToScreen(window, &mut corner).ok().ok()?;
        // A minimised window has no picture.
        if IsIconic(window).as_bool() || inside.right <= 0 || inside.bottom <= 0 {
            return None;
        }
        let inside = RECT { left: corner.x, top: corner.y, right: corner.x + inside.right, bottom: corner.y + inside.bottom };
        Some((inside, whole))
    }
}

/// Where the game is in a captured picture of its window, of this size.
pub fn picture_area(window: HWND, width: i32, height: i32) -> Option<RECT> {
    let (inside, whole) = areas(window)?;
    let (w, h) = (whole.right - whole.left, whole.bottom - whole.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    // Windows may draw an old game at another scale than its real size.
    let across = |x: i32| (((x - whole.left) as f64 * width as f64 / w as f64).round() as i32).clamp(0, width);
    let down = |y: i32| (((y - whole.top) as f64 * height as f64 / h as f64).round() as i32).clamp(0, height);
    let area = RECT { left: across(inside.left), top: down(inside.top), right: across(inside.right), bottom: down(inside.bottom) };
    (area.right - area.left >= 16 && area.bottom - area.top >= 16).then_some(area)
}

/// Test helper: the window with this title passes for the one in front.
pub static PRETEND: OnceLock<String> = OnceLock::new();

fn front() -> HWND {
    unsafe {
        match PRETEND.get() {
            Some(title) => FindWindowW(PCWSTR::null(), &HSTRING::from(title)).unwrap_or_default(),
            None => GetForegroundWindow(),
        }
    }
}

pub fn in_use(window: HWND) -> bool {
    front() == window
}

/// False once the window is closed or hidden.
pub fn shown(window: HWND) -> bool {
    unsafe { IsWindowVisible(window).as_bool() }
}

fn fills_the_screen(window: HWND) -> bool {
    unsafe {
        let (mut area, mut info) = (RECT::default(), MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() });
        if GetWindowRect(window, &mut area).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info).as_bool()
        {
            return false;
        }
        let screen = info.rcMonitor;
        area.left <= screen.left && area.top <= screen.top && area.right >= screen.right && area.bottom >= screen.bottom
    }
}

struct Program {
    pid: u32,
    name: String,
    title: String,
    /// Windows or a shop says it is a game.
    game: bool,
    since: Instant,
}

impl Program {
    fn read(window: HWND, pid: u32) -> Option<Self> {
        let path = process_path(pid)?;
        let name = games::program(&path).to_string();
        let mut program = Self { pid, title: name.clone(), name, game: false, since: Instant::now() };
        if !games::never(&program.name) {
            let shop = shop_name(&path);
            program.game = shop.is_some() || games::place(&path).is_some() || known_to_windows(&path);
            program.title = games::title(&path, &text_of(window), shop);
        }
        Some(program)
    }
}

/// Remembers the program in front, to look it up only once.
#[derive(Default)]
pub struct Finder {
    last: Option<Program>,
}

impl Finder {
    /// The game in front, if any. With `wanted`, only that executable counts.
    pub fn in_front(&mut self, wanted: Option<&str>, choices: &[GameChoice]) -> Option<Game> {
        let window = front();
        if window.is_invalid() {
            return None;
        }
        let pid = pid_of(window);
        if self.last.as_ref().is_none_or(|p| p.pid != pid || (!p.game && p.since.elapsed() > DOUBT)) {
            self.last = Program::read(window, pid);
        }
        let program = self.last.as_ref()?;
        let (inside, _) = areas(window)?;
        let large = inside.right - inside.left >= SMALLEST.0 && inside.bottom - inside.top >= SMALLEST.1;
        let yes = match (wanted, choice(choices, &program.name)) {
            (Some(wanted), _) => program.name.eq_ignore_ascii_case(wanted),
            (None, Some(on)) => on && large,
            (None, None) => !games::never(&program.name) && (fills_the_screen(window) || program.game && large),
        };
        yes.then(|| Game { window, pid, name: program.name.clone(), title: program.title.clone() })
    }
}

/// What the user decided about this program, if anything.
pub fn choice(choices: &[GameChoice], name: &str) -> Option<bool> {
    choices.iter().find(|c| c.name.eq_ignore_ascii_case(name)).map(|c| c.on)
}

/// Programs that have a window open, for the user to choose from.
pub fn open_programs() -> Vec<String> {
    const PARTS_OF_WINDOWS: &[&str] =
        &["replik", "explorer", "applicationframehost", "textinputhost", "shellexperiencehost", "searchhost", "systemsettings"];
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        unsafe {
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if IsWindowVisible(window).as_bool() && cloaked == 0 && !tool && GetWindowTextLengthW(window) > 0 {
                (*(list.0 as *mut Vec<u32>)).push(pid_of(window));
            }
        }
        true.into()
    }
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut pids as *mut _ as _));
    }
    pids.sort();
    pids.dedup();
    let mut names: Vec<_> = pids
        .into_iter()
        .filter_map(process_path)
        .map(|p| games::program(&p).to_string())
        .filter(|n| !PARTS_OF_WINDOWS.iter().any(|w| n.eq_ignore_ascii_case(w)))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}
