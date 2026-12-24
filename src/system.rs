//! Small services asked to Windows, shared by the recorder and its window.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

/// Another folder, given by the environment, keeps the tests away from the
/// settings and the recorder of the user.
pub fn data_folder() -> PathBuf {
    match std::env::var_os("REPLIK_DONNEES") {
        Some(folder) => folder.into(),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Replik"),
    }
}

pub fn settings_path() -> PathBuf {
    data_folder().join("reglages.txt")
}

/// Where clips go unless the user chose another place.
pub fn default_clips() -> PathBuf {
    unsafe {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) else { return "Replik".into() };
        let folder = path.to_string().unwrap_or_default();
        CoTaskMemFree(Some(path.0 as _));
        PathBuf::from(folder).join("Replik")
    }
}

pub fn load_settings() -> crate::settings::Settings {
    crate::settings::Settings::load(&settings_path(), default_clips())
}

/// A name that belongs to this set of data only.
pub fn instance(what: &str) -> HSTRING {
    HSTRING::from(format!("Replik {what} {}", data_folder().display()).replace(['\\', '/'], "|"))
}

/// False when the same part of Replik already runs. Held until the process ends.
pub fn alone(what: &str) -> bool {
    unsafe { CreateMutexW(None, false, &instance(what)).is_ok() && GetLastError() != ERROR_ALREADY_EXISTS }
}

pub fn start_self(argument: Option<&str>) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).args(argument).spawn();
    }
}

/// Title of the recorder's hidden window, which tells what it is doing.
pub fn status_title(game: Option<&str>) -> String {
    game.map(|g| format!("{RECORDS}{g}")).unwrap_or_default()
}

const RECORDS: &str = "Replik enregistre ";

/// The game being recorded, "" while waiting for one, or `None` when the
/// recorder is not running.
pub fn recorder_status() -> Option<String> {
    unsafe {
        let window = FindWindowW(&instance("moteur"), PCWSTR::null()).ok()?;
        let mut text = [0u16; 128];
        let length = GetWindowTextW(window, &mut text);
        let title = String::from_utf16_lossy(&text[..length.max(0) as usize]);
        Some(title.strip_prefix(RECORDS).unwrap_or_default().to_string())
    }
}

pub fn today() -> [i64; 3] {
    let t = unsafe { GetLocalTime() };
    [t.wYear as i64, t.wMonth as i64, t.wDay as i64]
}

/// The name printed on the user's own keyboard.
pub fn key_name(key: u16) -> String {
    unsafe {
        let code = MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) << 16 | (crate::settings::extended(key) as u32) << 24;
        let mut text = [0u16; 32];
        let length = GetKeyNameTextW(code as i32, &mut text);
        let name = String::from_utf16_lossy(&text[..length.max(0) as usize]).to_lowercase();
        let mut letters = name.chars();
        match letters.next() {
            Some(first) => first.to_uppercase().chain(letters).collect(),
            None => format!("Touche {key}"),
        }
    }
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn starts_with_windows() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Replik"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn start_with_windows(wanted: bool) {
    unsafe {
        if !wanted {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Replik"));
        } else if let Ok(exe) = std::env::current_exe() {
            let line = HSTRING::from(format!("\"{}\" --discret", exe.display()));
            let bytes = (line.len() as u32 + 1) * 2;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Replik"), REG_SZ.0, Some(line.as_ptr() as _), bytes);
        }
    }
}

/// Opens a clip in the default player, or a folder in the explorer.
pub fn open(path: &Path) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

pub fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Same as "Copy" in the explorer: the file can then be pasted anywhere.
pub fn copy_file(path: &Path) -> Result<()> {
    let mut names: Vec<u16> = HSTRING::from(path).to_vec();
    names.extend([0, 0]);
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of::<DROPFILES>() + names.len() * 2)?;
        let to = GlobalLock(memory) as *mut u8;
        if to.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        (to as *mut DROPFILES).write_unaligned(head);
        std::ptr::copy_nonoverlapping(names.as_ptr() as *const u8, to.add(size_of::<DROPFILES>()), names.len() * 2);
        let _ = GlobalUnlock(memory);
        // Another program may be using it for an instant.
        let mut opened = OpenClipboard(None);
        for _ in 0..20 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            opened = OpenClipboard(None);
        }
        opened?;
        let done = EmptyClipboard().and_then(|_| SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(memory.0))));
        let _ = CloseClipboard();
        done.map(|_| ())
    }
}

/// Asks for a folder. Blocks: not for the thread that draws.
pub fn pick_folder(current: &Path) -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(current), None) {
            let _ = dialog.SetFolder(&folder);
        }
        dialog.Show(None).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.map(Into::into)
    }
}

/// Width, height and RGBA pixels of the picture the explorer shows for a video.
pub fn thumbnail(path: &Path, width: i32, height: i32) -> Result<(usize, usize, Vec<u8>)> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let image = factory.GetImage(SIZE { cx: width, cy: height }, SIIGBF_THUMBNAILONLY | SIIGBF_RESIZETOFIT)?;
        let mut about = BITMAP::default();
        GetObjectW(image.into(), size_of::<BITMAP>() as i32, Some(&mut about as *mut _ as _));
        let (w, h) = (about.bmWidth, about.bmHeight.abs());
        let mut header = BITMAPINFO::default();
        header.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let screen = GetDC(None);
        let lines = GetDIBits(screen, image, 0, h as u32, Some(pixels.as_mut_ptr() as _), &mut header, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        let _ = DeleteObject(image.into());
        if lines == 0 {
            return Err(E_FAIL.into());
        }
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Ok((w as usize, h as usize, pixels))
    }
}
