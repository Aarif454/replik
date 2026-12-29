//! Replik installs, updates and removes itself: a single file, for one user,
//! without administrator rights.

use std::ffi::c_void;
use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::links::Release;
use crate::news::Note;
use crate::{http, system};

/// Public half of the key that signs the releases. The other half never leaves
/// the computer of the author: whoever takes over the website still cannot make
/// Replik run anything.
const KEY: [u8; 64] = [
    0xfe, 0x5e, 0x11, 0x66, 0x6f, 0xf3, 0x93, 0x2b, 0x2d, 0xa4, 0xe9, 0x80, 0x28, 0xa5, 0x71, 0xa2,
    0x59, 0xf8, 0x43, 0xb0, 0x8e, 0x35, 0xd1, 0x1b, 0x8c, 0xb6, 0x8a, 0xea, 0xc0, 0xcf, 0x1b, 0x2d,
    0x5b, 0xd7, 0xd5, 0x40, 0x70, 0xb9, 0xb3, 0x76, 0xd2, 0x33, 0x08, 0xad, 0xc6, 0xf4, 0x41, 0xf4,
    0x9e, 0xec, 0x88, 0x35, 0xf6, 0xd9, 0x03, 0xa2, 0xff, 0xfc, 0x28, 0x5d, 0x41, 0xbc, 0x8b, 0x8d,
];

/// Another place, given by the environment, for the tests.
fn suffix() -> Option<String> {
    std::env::var("REPLIK_INSTALLATION").ok()
}

fn home() -> PathBuf {
    match suffix() {
        Some(folder) => folder.into(),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("Replik"),
    }
}

/// A test run, with its own data, must not install itself.
pub fn possible() -> bool {
    std::env::var_os("REPLIK_DONNEES").is_none() || suffix().is_some()
}

fn protocol() -> &'static str {
    if suffix().is_some() { "replik-essai" } else { "replik" }
}

fn uninstall_key() -> String {
    let name = if suffix().is_some() { "ReplikEssai" } else { "Replik" };
    format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}")
}

fn shortcut() -> PathBuf {
    let name = if suffix().is_some() { "Replik essai.lnk" } else { "Replik.lnk" };
    let menu = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default());
    menu.join("Microsoft").join("Windows").join("Start Menu").join("Programs").join(name)
}

fn installed_exe() -> PathBuf {
    home().join("replik.exe")
}

/// Whether this program is the installed one.
pub fn installed() -> bool {
    let same = |a: PathBuf, b: PathBuf| a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    std::env::current_exe().is_ok_and(|exe| same(exe, installed_exe()))
}

fn set(key: &str, name: Option<&str>, value: &str) {
    let (key, value) = (HSTRING::from(key), HSTRING::from(value));
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let bytes = (value.len() as u32 + 1) * 2;
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, REG_SZ.0, Some(value.as_ptr() as *const c_void), bytes);
    }
}

/// Tells Windows about Replik: links, start menu, list of programs. Done at each
/// start, so that an update can add something. True right after an update.
pub fn register() -> bool {
    let exe = installed_exe();
    if suffix().is_none() && system::starts_with_windows() {
        // It may still point to an older copy, somewhere else.
        system::start_with_windows(Some(exe.clone()));
    }
    let shown = exe.display().to_string();
    let classes = format!("Software\\Classes\\{}", protocol());
    set(&classes, None, "URL:Replik");
    set(&classes, Some("URL Protocol"), "");
    set(&format!("{classes}\\DefaultIcon"), None, &format!("{shown},0"));
    set(&format!("{classes}\\shell\\open\\command"), None, &format!("\"{shown}\" --lien \"%1\""));
    let key = uninstall_key();
    let before = version_before(&key);
    set(&key, Some("DisplayName"), "Replik");
    set(&key, Some("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    set(&key, Some("Publisher"), "Replik");
    set(&key, Some("DisplayIcon"), &format!("{shown},0"));
    set(&key, Some("InstallLocation"), &home().display().to_string());
    set(&key, Some("UninstallString"), &format!("\"{shown}\" --desinstaller"));
    if !shortcut().exists() {
        // On a thread of its own: it needs another kind of COM than the recorder.
        let _ = std::thread::spawn(move || unsafe { make_shortcut(&exe).is_ok() }).join();
    }
    if before == env!("CARGO_PKG_VERSION") {
        return false;
    }
    // Not worth a wait at the start.
    std::thread::spawn(refresh_icon);
    // Several updates may go by before the user opens the window.
    if !before.is_empty() && !news_path().exists() {
        let _ = fs::write(news_path(), &before);
    }
    !before.is_empty()
}

/// Holds the last version whose news the user has seen, after an update.
fn news_path() -> PathBuf {
    crate::system::data_folder().join("nouveautes.txt")
}

/// What is new for the user, if anything.
pub fn unread() -> Option<&'static [Note]> {
    let notes = crate::news::since(&fs::read_to_string(news_path()).ok()?);
    (!notes.is_empty()).then_some(notes)
}

pub fn all_read() {
    let _ = fs::remove_file(news_path());
}

/// The version that was here at the last start.
fn version_before(key: &str) -> String {
    let mut text = [0u16; 32];
    let mut bytes = size_of_val(&text) as u32;
    let to = Some(text.as_mut_ptr() as *mut c_void);
    let _ = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), w!("DisplayVersion"), RRF_RT_REG_SZ, None, to, Some(&mut bytes)) };
    let length = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..length])
}

/// Windows keeps the icons it has seen, and would show the old one until the
/// computer starts again.
fn refresh_icon() {
    unsafe {
        for file in [installed_exe(), shortcut()] {
            let file = HSTRING::from(file.as_path());
            SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, Some(file.as_ptr() as _), None);
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH, None, None);
    }
}

unsafe fn make_shortcut(exe: &Path) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe))?;
        link.SetWorkingDirectory(&HSTRING::from(home().as_path()))?;
        link.SetDescription(w!("Clips de jeu"))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(shortcut().as_path()), true)
    }
}

/// Puts a program in place of the installed one, even while it runs: Windows
/// allows renaming it, but neither erasing nor replacing it.
fn swap(new: &Path) -> io::Result<()> {
    let exe = installed_exe();
    if exe.exists() {
        forget_old_versions();
        let old = (0..).map(|n| home().join(format!("replik-ancien-{n}.exe"))).find(|p| !p.exists()).unwrap();
        fs::rename(&exe, &old)?;
        if let Err(e) = fs::rename(new, &exe) {
            let _ = fs::rename(&old, &exe);
            return Err(e);
        }
        return Ok(());
    }
    fs::rename(new, exe)
}

/// Down to the disk: a power cut right after must not leave an empty program.
fn write_through(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    io::Write::write_all(&mut file, data)?;
    file.sync_all()
}

/// Goes back to the previous version when the new one refuses to start.
pub fn restore() {
    let old = (0..20).rev().map(|n| home().join(format!("replik-ancien-{n}.exe"))).find(|p| p.exists());
    let Some(old) = old else { return };
    let refused = home().join("replik-refuse.exe");
    let _ = fs::remove_file(&refused);
    if fs::rename(installed_exe(), &refused).is_ok() && fs::rename(&old, installed_exe()).is_err() {
        let _ = fs::rename(&refused, installed_exe());
    }
}

/// The ones still running resist, and go the next time.
pub fn forget_old_versions() {
    for file in fs::read_dir(home()).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.starts_with("replik-ancien") || name.starts_with("replik-refuse") {
            let _ = fs::remove_file(file.path());
        }
    }
}

fn ask(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Replik"), style | MB_SETFOREGROUND) == IDYES }
}

/// Asks the recorder to finish, and waits for it.
fn stop_recorder() {
    let window = || unsafe { FindWindowW(&system::instance("moteur"), PCWSTR::null()).ok() };
    if let Some(window) = window() {
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    let asked = Instant::now();
    while window().is_some() && asked.elapsed() < Duration::from_secs(12) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// First start of a downloaded Replik.
pub fn install() {
    let question = "Installer Replik sur ce PC ?\n\nIl s'ajoute au menu Démarrer, pour toi seulement, et se désinstalle \
                    depuis les paramètres de Windows. Il se met à jour tout seul.";
    let silent = suffix().is_some();
    if !silent && !ask(question, MB_YESNO | MB_ICONQUESTION) {
        return;
    }
    let copy = || -> io::Result<()> {
        fs::create_dir_all(home())?;
        // Read then written, and not copied: the new file is Replik's own, it
        // does not carry the "downloaded" mark that the user already accepted.
        let new = home().join("replik-nouveau.exe");
        write_through(&new, &fs::read(std::env::current_exe()?)?)?;
        stop_recorder();
        swap(&new)
    };
    match copy() {
        Ok(()) => {
            register();
            let _ = std::process::Command::new(installed_exe()).spawn();
        }
        Err(e) => {
            ask(&format!("L'installation a échoué : {e}"), MB_OK | MB_ICONERROR);
        }
    }
}

pub fn uninstall() {
    let question = "Désinstaller Replik ?\n\nTes clips restent où ils sont. Tes réglages seront effacés.";
    if suffix().is_none() && !ask(question, MB_YESNO | MB_ICONQUESTION) {
        return;
    }
    stop_recorder();
    // The window too, or its program could not be erased.
    if suffix().is_none()
        && let Some(window) = system::open_window()
    {
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        std::thread::sleep(Duration::from_secs(2));
    }
    if suffix().is_none() {
        system::start_with_windows(None);
    }
    let _ = fs::remove_file(shortcut());
    unsafe {
        for key in [format!("Software\\Classes\\{}", protocol()), uninstall_key()] {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key));
        }
    }
    // One by one: this folder belongs to Replik, but nothing else should go if
    // someone put their own files there.
    let data = system::data_folder();
    for name in ["reglages.txt", "liens.txt", "retraits.txt", "ordres.txt", "replik.log", "maj.log", "nouveautes.txt", "medal.txt"] {
        let _ = fs::remove_file(data.join(name));
    }
    for name in ["discord", "envoi", "lecture"] {
        let _ = fs::remove_dir_all(data.join(name));
    }
    for file in fs::read_dir(&data).into_iter().flatten().flatten() {
        if file.file_name().to_string_lossy().ends_with(".bin") {
            let _ = fs::remove_file(file.path());
        }
    }
    let _ = fs::remove_dir(&data);
    // A program cannot erase itself: this waits for its end.
    const NO_WINDOW: u32 = 0x0800_0000;
    let folder = home().display().to_string();
    let order = format!("/d /c \"ping -n 3 127.0.0.1 >nul & del /q \"{folder}\\replik*.exe\" & rd \"{folder}\"\"");
    let _ = std::process::Command::new("cmd").raw_arg(order).current_dir(std::env::temp_dir()).creation_flags(NO_WINDOW).spawn();
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    out
}

fn authentic(release: &Release) -> bool {
    let mut blob = BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes().to_vec();
    blob.extend(32u32.to_le_bytes());
    blob.extend(KEY);
    let mut key = BCRYPT_KEY_HANDLE::default();
    unsafe {
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0).is_err() {
            return false;
        }
        let digest = sha256(release.signed().as_bytes());
        let good = BCryptVerifySignature(key, None, &digest, &release.signature, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(key);
        good
    }
}

/// Fetches and installs the latest version, if there is one. The recorder sees
/// the new file and starts again once no game is being played.
pub fn update() -> io::Result<Option<String>> {
    const BIGGEST: u64 = 100_000_000;
    let get = |path: &str, most: u64| {
        let mut out = Vec::new();
        let status = http::request("GET", path, None, &[], &mut |_| true, &mut |_, piece| {
            out.extend_from_slice(piece);
            out.len() as u64 <= most
        })?;
        if status == 200 { Ok(out) } else { Err(io::Error::other(format!("{path} : réponse {status}"))) }
    };
    let text = String::from_utf8(get("/version.txt", 4096)?).unwrap_or_default();
    let release = Release::parse(&text).ok_or_else(|| io::Error::other("version illisible"))?;
    if !release.newer_than(env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    if !authentic(&release) {
        return Err(io::Error::other("signature refusée"));
    }
    let exe = get("/Replik.exe", release.size.min(BIGGEST))?;
    if exe.len() as u64 != release.size || sha256(&exe)[..] != release.sha256[..] {
        return Err(io::Error::other("fichier différent de celui qui est signé"));
    }
    let new = home().join("replik-nouveau.exe");
    write_through(&new, &exe)?;
    swap(&new)?;
    Ok(Some(release.version))
}
