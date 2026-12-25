//! The icon next to the clock.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

pub const MESSAGE: u32 = WM_APP + 1;

pub enum Choice {
    Open,
    Quit,
}

pub struct Tray {
    window: HWND,
    icons: [HICON; 2],
}

fn icon(active: bool) -> Result<HICON> {
    // Drawn at its real size, which depends on the screen.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
    let mut pixels = crate::logo::draw(size, active, true);
    pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    unsafe { CreateIcon(None, size as i32, size as i32, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}

impl Tray {
    pub fn new(window: HWND) -> Result<Self> {
        Ok(Self { window, icons: [icon(false)?, icon(true)?] })
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.window, uID: 1, ..Default::default() }
    }

    /// Adds the icon if needed. `game` is the one being recorded.
    pub fn show(&self, game: Option<&str>) {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        data.uCallbackMessage = MESSAGE;
        data.hIcon = self.icons[game.is_some() as usize];
        let tip = game.map_or("Replik : en attente d'un jeu".into(), |g| format!("Replik : enregistre {g}"));
        for (to, from) in data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
            *to = from;
        }
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_ADD, &data);
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }
}

/// What the user asked for with this click, if anything.
pub fn clicked(window: HWND, event: u32) -> Option<Choice> {
    match event {
        WM_LBUTTONUP => Some(Choice::Open),
        WM_CLOSE => Some(Choice::Quit),
        WM_RBUTTONUP => unsafe {
            let menu = CreatePopupMenu().ok()?;
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Ouvrir Replik"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Quitter"));
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Without this, the menu would stay open after a click elsewhere.
            let _ = SetForegroundWindow(window);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
            let _ = DestroyMenu(menu);
            match chosen.0 {
                1 => Some(Choice::Open),
                2 => Some(Choice::Quit),
                _ => None,
            }
        },
        _ => None,
    }
}
