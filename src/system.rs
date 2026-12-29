//! Small services asked to Windows, shared by the recorder and its window.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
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

fn orders_path() -> PathBuf {
    data_folder().join("ordres.txt")
}

/// For the window, which may already be open: it looks here every second.
pub fn leave_order(address: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(data_folder());
    let file = std::fs::OpenOptions::new().create(true).append(true).open(orders_path());
    let _ = file.and_then(|mut f| writeln!(f, "{}", address.trim()));
}

pub fn take_orders() -> Vec<crate::links::Order> {
    // Moved first: an order that arrives meanwhile starts a new file.
    let mine = orders_path().with_extension("part");
    if std::fs::rename(orders_path(), &mine).is_err() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(&mine).unwrap_or_default();
    let _ = std::fs::remove_file(&mine);
    text.lines().filter_map(crate::links::order).take(10).collect()
}

pub fn start_self(argument: Option<&str>) -> bool {
    std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(argument).spawn()).is_ok()
}

/// The window of Replik, which is another process. Its title alone is not
/// enough: a folder of the explorer may have the same.
pub fn open_window() -> Option<HWND> {
    let programs = crate::programs::running();
    let mut after = None;
    unsafe {
        while let Ok(window) = FindWindowExW(None, after, PCWSTR::null(), w!("Replik")) {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if programs.iter().any(|p| p.pid == pid && p.name.eq_ignore_ascii_case("replik")) {
                return Some(window);
            }
            after = Some(window);
        }
    }
    None
}

/// Title of the recorder's hidden window, which tells what it is doing: the
/// name of the game and its program.
pub fn status_title(game: Option<(&str, &str)>) -> String {
    game.map(|(title, program)| format!("{RECORDS}{title}\t{program}")).unwrap_or_default()
}

const RECORDS: &str = "Replik enregistre ";

/// The game being recorded and its program, "" while waiting for one, or
/// `None` when the recorder is not running.
pub fn recorder_status() -> Option<(String, String)> {
    unsafe {
        let window = FindWindowW(&instance("moteur"), PCWSTR::null()).ok()?;
        let mut text = [0u16; 256];
        let length = GetWindowTextW(window, &mut text);
        let title = String::from_utf16_lossy(&text[..length.max(0) as usize]);
        let (title, program) = title.strip_prefix(RECORDS).and_then(|t| t.split_once('\t')).unwrap_or_default();
        Some((title.to_string(), program.to_string()))
    }
}

pub fn today() -> [i64; 3] {
    let t = unsafe { GetLocalTime() };
    [t.wYear as i64, t.wMonth as i64, t.wDay as i64]
}

/// The date and the time that the user's clock showed at that moment.
pub fn local_time(time: std::time::SystemTime) -> [i64; 6] {
    // Since 1601 for Windows, in 100 ns units.
    const TO_1970: u64 = 116_444_736_000_000_000;
    let since = time.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let ticks = since.as_nanos() as u64 / 100 + TO_1970;
    let (mut world, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut world);
        let _ = SystemTimeToTzSpecificLocalTime(None, &world, &mut here);
    }
    [here.wYear, here.wMonth, here.wDay, here.wHour, here.wMinute, here.wSecond].map(i64::from)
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

/// Starts `exe` with Windows, or nothing.
pub fn start_with_windows(exe: Option<PathBuf>) {
    unsafe {
        if exe.is_none() {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Replik"));
        } else if let Some(exe) = exe {
            let line = HSTRING::from(format!("\"{}\" --discret", exe.display()));
            let bytes = (line.len() as u32 + 1) * 2;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Replik"), REG_SZ.0, Some(line.as_ptr() as _), bytes);
        }
    }
}

/// Plays a clip in the default player, with all its sounds. `name`: the file
/// that the clip is named after, for the copy that some clips need.
pub fn play(clip: &Path, name: &Path) {
    static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let folder = data_folder().join("lecture");
    // Two clips may have the same name, and one may change.
    let about = clip.metadata().ok().map(|m| (m.len(), m.modified().ok()));
    let mark = std::hash::BuildHasher::hash_one(&std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default(), (clip, about));
    let place = folder.join(format!("{mark:016x}"));
    let copy = place.join(name.file_name().unwrap_or_default());
    let clip = clip.to_path_buf();
    std::thread::spawn(move || {
        // Clicked twice: the first click is enough.
        let Ok(_busy) = BUSY.try_lock() else { return };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        if !copy.exists() {
            // One copy at a time. The player may still hold the last one.
            let _ = std::fs::remove_dir_all(&folder);
            let made = std::fs::create_dir_all(&place).and_then(|_| crate::cut::for_windows(&clip, &copy));
            if !made.unwrap_or(false) {
                // Better with one sound missing than not at all.
                return open(&clip);
            }
        }
        open(&copy);
    });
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

/// The text that the user copied last.
pub fn copied_text() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let read = || {
            let memory = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let memory = HGLOBAL(memory.0);
            let start = GlobalLock(memory) as *const u16;
            if start.is_null() {
                return None;
            }
            let most = GlobalSize(memory) / 2;
            let text = std::slice::from_raw_parts(start, most);
            let length = text.iter().position(|c| *c == 0).unwrap_or(most);
            let text = String::from_utf16_lossy(&text[..length]);
            let _ = GlobalUnlock(memory);
            Some(text)
        };
        let text = read();
        let _ = CloseClipboard();
        text
    }
}

/// The picture of a video, ready for a web page.
pub fn jpeg(path: &Path, width: i32, height: i32) -> Result<Vec<u8>> {
    let (w, h, pixels) = thumbnail(path, width, height)?;
    let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(None).ok_or(E_OUTOFMEMORY)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(E_FAIL)?;
        frame.Initialize(None)?;
        frame.SetSize(w as u32, h as u32)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        frame.WritePixels(h as u32, w as u32 * 3, &rgb)?;
        frame.Commit()?;
        encoder.Commit()?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut out = Vec::new();
        let mut piece = [0u8; 16384];
        loop {
            let mut read = 0;
            stream.Read(piece.as_mut_ptr() as _, piece.len() as u32, Some(&mut read)).ok()?;
            if read == 0 {
                return Ok(out);
            }
            out.extend_from_slice(&piece[..read as usize]);
        }
    }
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
/// Room left for the user on the disk of this folder, which may not exist yet.
pub fn free_space(folder: &Path) -> Option<u64> {
    let there = folder.ancestors().find(|f| f.is_dir())?;
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(there), Some(&mut free), None, None).ok()? };
    Some(free)
}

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

/// Asks for a sound. Blocks: not for the thread that draws.
pub fn pick_sound() -> Option<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
        let kinds = [Common::COMDLG_FILTERSPEC {
            pszName: w!("Sons"),
            pszSpec: w!("*.wav;*.mp3;*.m4a;*.aac;*.wma;*.flac;*.mp4"),
        }];
        dialog.SetFileTypes(&kinds).ok()?;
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
