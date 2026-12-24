//! Finds which game is being played, from the outside: nothing is read from or
//! loaded into the game's process.

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

#[derive(Clone)]
pub struct Game {
    pub window: HWND,
    pub pid: u32,
    /// Executable name without its extension.
    pub name: String,
}

/// Programs that often fill the screen without being games.
const NOT_GAMES: &[&str] = &[
    "explorer", "chrome", "msedge", "firefox", "opera", "brave", "discord", "claude", "code", "antigravity", "vlc",
    "replik", "wallpaper32", "wallpaper64", "steamwebhelper", "steam", "medal", "obs64", "applicationframehost", "lockapp",
    "searchhost", "shellexperiencehost", "startmenuexperiencehost", "textinputhost", "windowsterminal", "taskmgr",
];

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        read.ok()?;
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let file = path.rsplit('\\').next()?;
        Some(file.strip_suffix(".exe").unwrap_or(file).to_string())
    }
}

/// The game in front, if any. With `wanted`, only that executable counts.
pub fn in_front(wanted: Option<&str>) -> Option<Game> {
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() || IsIconic(window).as_bool() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let name = process_name(pid)?;
        if let Some(wanted) = wanted {
            return name.eq_ignore_ascii_case(wanted).then_some(Game { window, pid, name });
        }
        if NOT_GAMES.iter().any(|n| name.eq_ignore_ascii_case(n)) {
            return None;
        }
        let mut area = RECT::default();
        GetWindowRect(window, &mut area).ok()?;
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return None;
        }
        let screen = info.rcMonitor;
        let fills = area.left <= screen.left && area.top <= screen.top && area.right >= screen.right && area.bottom >= screen.bottom;
        fills.then_some(Game { window, pid, name })
    }
}

/// Test helper: a window found by its title, even behind the others.
pub fn titled(title: &str) -> Option<Game> {
    unsafe {
        let window = FindWindowW(PCWSTR::null(), &HSTRING::from(title)).ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        Some(Game { window, pid, name: title.to_string() })
    }
}
