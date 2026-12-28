//! The clips made with Medal, shown where they are. Medal's own files are only
//! read: what the user changes here is written down on our side.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What Medal knows about a clip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub title: String,
    pub made: Option<SystemTime>,
    pub seconds: Option<u32>,
    pub favorite: bool,
}

/// Windows does not tell capital letters apart.
fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// The videos of Medal and what is known about them.
#[derive(Default)]
pub struct Shelf {
    pub folder: PathBuf,
    index: HashMap<String, About>,
    notes: Notes,
    /// When what was read had been written.
    stamps: Vec<Option<SystemTime>>,
}

impl Shelf {
    pub fn new(folder: PathBuf) -> Self {
        let mut shelf = Self { folder, ..Self::default() };
        shelf.refresh();
        shelf
    }

    /// Reads again what changed.
    pub fn refresh(&mut self) {
        let (lists, notes) = (index_files(), notes_path());
        let stamps: Vec<_> = lists.iter().chain([&notes]).map(|p| p.metadata().and_then(|m| m.modified()).ok()).collect();
        if stamps == self.stamps {
            return;
        }
        self.index = lists.iter().flat_map(|l| read_index(l)).collect();
        self.notes = Notes::load(&notes);
        self.stamps = stamps;
    }

    pub fn about(&self, clip: &Path) -> About {
        let key = key(clip);
        let mut about = self.index.get(&key).cloned().unwrap_or_default();
        if let Some(title) = self.notes.titles.get(&key) {
            about.title.clone_from(title);
        }
        about
    }

    pub fn copied(&self, clip: &Path) -> bool {
        self.notes.copied.contains(&key(clip))
    }
}

/// What the user did here with the clips of Medal.
#[derive(Default, Debug, PartialEq)]
struct Notes {
    titles: HashMap<String, String>,
    /// Those that are now in the folder of Replik too.
    copied: HashSet<String>,
}

impl Notes {
    fn load(path: &Path) -> Self {
        Self::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    /// The last line wins: the file only grows.
    fn parse(text: &str) -> Self {
        let mut notes = Self::default();
        for line in text.lines() {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["titre", clip, title] => drop(notes.titles.insert(clip.into(), title.into())),
                ["copie", clip] => drop(notes.copied.insert(clip.into())),
                _ => {}
            }
        }
        notes
    }
}

fn note(line: String) -> io::Result<()> {
    use io::Write;
    let path = notes_path();
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(line.as_bytes())
}

pub fn set_title(clip: &Path, title: &str) -> io::Result<()> {
    let title: String = title.chars().filter(|c| !c.is_control()).collect();
    note(format!("titre\t{}\t{}\n", key(clip), title.trim()))
}

fn set_copied(clip: &Path) -> io::Result<()> {
    note(format!("copie\t{}\n", key(clip)))
}

/// Puts a clip of Medal among those of Replik. On the same disk, both names
/// lead to one file, which takes no more room and lives until both are deleted.
pub fn copy(from: &Path, to: &Path) -> io::Result<PathBuf> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let to = crate::library::free_name(to);
    if std::fs::hard_link(from, &to).is_err() {
        let partial = to.with_extension("part");
        std::fs::copy(from, &partial).and_then(|_| std::fs::rename(&partial, &to)).inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })?;
    }
    set_copied(from)?;
    Ok(to)
}

/// Every finished video, with the folder of its game if it has one.
pub fn videos(folder: &Path) -> Vec<(std::fs::DirEntry, String)> {
    let inside = |f: &Path| std::fs::read_dir(f).into_iter().flatten().flatten().collect::<Vec<_>>();
    let mut out = Vec::new();
    for game in inside(&folder.join("Clips")) {
        let name = game.file_name().to_string_lossy().into_owned();
        out.extend(inside(&game.path()).into_iter().map(|f| (f, name.clone())));
    }
    for other in ["Edits", "Reels"] {
        out.extend(inside(&folder.join(other)).into_iter().map(|f| (f, String::new())));
    }
    out.retain(|(f, _)| f.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")));
    out
}

/// "MedalTVGarrysMod20251115173817297-trim-12" gives "GarrysMod" and its date.
pub fn name_parts(name: &str) -> Option<(&str, [i64; 6])> {
    let rest = name.strip_prefix("MedalTV")?;
    // The name of the game may end with a digit too.
    (1..rest.len()).filter(|i| rest.is_char_boundary(*i)).find_map(|i| {
        let digits = &rest[i..i + rest[i..].bytes().take_while(u8::is_ascii_digit).count()];
        if !matches!(digits.len(), 14 | 17) {
            return None;
        }
        let part = |from: usize, to: usize| digits[from..to].parse::<i64>().unwrap_or(0);
        let date = [part(0, 4), part(4, 6), part(6, 8), part(8, 10), part(10, 12), part(12, 14)];
        let [year, month, day, hour, minute, second] = date;
        let good = (2015..2100).contains(&year) && (1..13).contains(&month) && (1..32).contains(&day);
        (good && hour < 24 && minute < 60 && second < 60).then_some((&rest[..i], date))
    })
}

/// One value of the binary form of JSON that SQLite writes, and what follows it.
/// See https://sqlite.org/jsonb.html
fn piece(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let first = *data.first()?;
    let more = match first >> 4 {
        12 => 1,
        13 => 2,
        14 => 4,
        15 => 8,
        _ => 0,
    };
    let long = data.get(1..1 + more)?.iter().fold(0u64, |n, b| n << 8 | *b as u64);
    let size = if more == 0 { (first >> 4) as u64 } else { long };
    let start = 1 + more;
    let end = start.checked_add(usize::try_from(size).ok()?)?;
    Some((first & 15, data.get(start..end)?, &data[end..]))
}

/// The title, the length and the star, from either form of JSON.
fn describe(data: &[u8]) -> About {
    let mut about = About::default();
    let mut found = |name: &str, text: &str, yes: bool| match name {
        "title" if !text.trim().eq_ignore_ascii_case("untitled") => about.title = text.trim().to_string(),
        "clipDuration" => about.seconds = text.parse::<f64>().ok().filter(|s| (0.0..1e6).contains(s)).map(|s| s.round() as u32),
        "isFavorited" => about.favorite = yes,
        _ => {}
    };
    if let Ok(serde_json::Value::Object(all)) = serde_json::from_slice(data) {
        for (name, value) in all {
            let text = value.as_str().map_or_else(|| value.to_string(), str::to_string);
            found(&name, &text, value == true);
        }
    } else if let Some((12, mut rest, _)) = piece(data) {
        while let Some((_, name, after)) = piece(rest) {
            let Some((kind, value, after)) = piece(after) else { break };
            found(&String::from_utf8_lossy(name), &words(kind, value), kind == 1);
            rest = after;
        }
    }
    about
}

/// Texts may hold the escapes of JSON.
fn words(kind: u8, value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value).into_owned();
    match kind {
        8 | 9 => serde_json::from_str(&format!("\"{text}\"")).unwrap_or(text),
        _ => text,
    }
}

/// The address of a file for SQLite, which only reads it: "immutable" keeps it
/// from locking anything while Medal runs.
fn address(path: &Path) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b);
    let path = path.to_string_lossy().replace('\\', "/");
    let path: String = path.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("file:///{}?immutable=1", path.trim_start_matches('/'))
}

fn row(path: &str, made: i64, data: &[u8]) -> (String, About) {
    let made = u64::try_from(made).ok().and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s.min(1 << 40))));
    (key(Path::new(path)), About { made, ..describe(data) })
}

#[cfg(not(windows))]
mod read {
    use super::*;

    pub fn notes_path() -> PathBuf {
        std::env::temp_dir().join(format!("replik-medal-{}.txt", std::process::id()))
    }
    pub fn index_files() -> Vec<PathBuf> {
        Vec::new()
    }
    pub fn read_index(_: &Path) -> Vec<(String, About)> {
        let _ = (address, row);
        Vec::new()
    }
}

#[cfg(windows)]
pub use read::find;
use read::{index_files, notes_path, read_index};

#[cfg(windows)]
mod read {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};

    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::core::{PCSTR, w};

    use super::*;

    pub fn notes_path() -> PathBuf {
        crate::system::data_folder().join("medal.txt")
    }

    fn home() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Medal")
    }

    /// Where Medal keeps its videos, if there are any.
    pub fn find() -> Option<PathBuf> {
        let settings = std::fs::read(home().join("store").join("settings.json")).unwrap_or_default();
        let settings: serde_json::Value = serde_json::from_slice(&settings).unwrap_or_default();
        // At any depth: Medal moves its settings around.
        fn look(value: &serde_json::Value) -> Option<&str> {
            let all = value.as_object()?;
            all.get("clipFolder").and_then(|v| v.as_str()).or_else(|| all.values().find_map(look))
        }
        let chosen = look(&settings).map(PathBuf::from);
        let folders = chosen.into_iter().chain([PathBuf::from("C:\\Medal"), crate::system::default_clips().with_file_name("Medal")]);
        // Written again piece by piece, without the last bar.
        folders.map(|f| f.components().collect::<PathBuf>()).find(|f| f.is_absolute() && !videos(f).is_empty())
    }

    /// One list for each account.
    pub fn index_files() -> Vec<PathBuf> {
        let files = std::fs::read_dir(home()).into_iter().flatten().flatten();
        let ours = |n: &str| n.starts_with("medal-") && n.ends_with(".db");
        let mut out: Vec<_> = files.filter(|f| ours(&f.file_name().to_string_lossy())).map(|f| f.path()).collect();
        out.sort();
        out
    }

    /// The part of SQLite that comes with Windows, only there while it is used.
    struct Sqlite(HMODULE);

    impl Drop for Sqlite {
        fn drop(&mut self) {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
        }
    }

    macro_rules! function {
        ($library:expr, $name:literal, fn($($argument:ty),*) -> $result:ty) => {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn($($argument),*) -> $result>(
                GetProcAddress($library.0, PCSTR(concat!($name, "\0").as_ptr()))?,
            )
        };
    }

    /// Nothing at all if Medal changed its list: the clips are still shown.
    pub fn read_index(path: &Path) -> Vec<(String, About)> {
        let rows = unsafe { rows(path) }.unwrap_or_default();
        if rows.is_empty() {
            crate::log!("liste de Medal vide ou illisible");
        }
        rows
    }

    unsafe fn rows(path: &Path) -> Option<Vec<(String, About)>> {
        type Handle = *mut c_void;
        const READ_ONLY_ADDRESS: c_int = 0x1 | 0x40;
        const ROW: c_int = 100;
        const QUERY: &CStr = c"SELECT video_path, created_at, metadata FROM contents WHERE video_path IS NOT NULL";
        let address = CString::new(address(path)).ok()?;
        let mut out = Vec::new();
        unsafe {
            let lib = Sqlite(LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?);
            let open = function!(lib, "sqlite3_open_v2", fn(*const c_char, *mut Handle, c_int, *const c_char) -> c_int);
            let close = function!(lib, "sqlite3_close", fn(Handle) -> c_int);
            let prepare = function!(lib, "sqlite3_prepare_v2", fn(Handle, *const c_char, c_int, *mut Handle, *mut *const c_char) -> c_int);
            let step = function!(lib, "sqlite3_step", fn(Handle) -> c_int);
            let number = function!(lib, "sqlite3_column_int64", fn(Handle, c_int) -> i64);
            let blob = function!(lib, "sqlite3_column_blob", fn(Handle, c_int) -> *const u8);
            let length = function!(lib, "sqlite3_column_bytes", fn(Handle, c_int) -> c_int);
            let finalize = function!(lib, "sqlite3_finalize", fn(Handle) -> c_int);

            let (mut base, mut query) = (std::ptr::null_mut(), std::ptr::null_mut());
            if open(address.as_ptr(), &mut base, READ_ONLY_ADDRESS, std::ptr::null()) == 0
                && prepare(base, QUERY.as_ptr(), -1, &mut query, std::ptr::null_mut()) == 0
            {
                let bytes = |column| {
                    let (start, count) = (blob(query, column), length(query, column));
                    if start.is_null() || count <= 0 { &[][..] } else { std::slice::from_raw_parts(start, count as usize) }
                };
                while step(query) == ROW {
                    out.push(row(&String::from_utf8_lossy(bytes(0)), number(query, 1), bytes(2)));
                }
            }
            // Both do nothing with nothing.
            finalize(query);
            close(base);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_gives_the_game_and_the_date() {
        let parts = |n| name_parts(n);
        assert_eq!(parts("MedalTVGarrysMod20251115173817297"), Some(("GarrysMod", [2025, 11, 15, 17, 38, 17])));
        assert_eq!(parts("MedalTVMinecraft20251027205846"), Some(("Minecraft", [2025, 10, 27, 20, 58, 46])));
        assert_eq!(parts("MedalTVValorant20260407215009961-trim-1775678764707"), Some(("Valorant", [2026, 4, 7, 21, 50, 9])));
        assert_eq!(parts("MedalTVCounterStrike220251107110237251"), Some(("CounterStrike2", [2025, 11, 7, 11, 2, 37])));
        assert_eq!(parts("MedalTVÉté20251107110237251-tr-edit"), Some(("Été", [2025, 11, 7, 11, 2, 37])));
        assert_eq!(parts("061d2fb2-0e40-4bc5-aace-8f792b5631ba-render"), None);
        assert_eq!(parts("MedalTV20251107110237251"), None);
        assert_eq!(parts("MedalTVJeu20259907110237251"), None);
    }

    /// {"title": "4k Raze", "clipDuration": 62.6, "isFavorited": true}, and more.
    fn binary() -> Vec<u8> {
        let mut inside = b"\x57title\x774k Raze\xc7\x0cclipDuration\x4562.6\xb7isFavorited\x01\x47tags\x0b".to_vec();
        inside.splice(0..0, [0xDC, 0, inside.len() as u8]);
        inside
    }

    #[test]
    fn both_forms_of_json_are_read() {
        let about = About { title: "4k Raze".into(), seconds: Some(63), favorite: true, made: None };
        assert_eq!(describe(&binary()), about);
        assert_eq!(describe(br#"{"title":" 4k Raze ","clipDuration":62.6,"isFavorited":true,"tags":[]}"#), about);
        assert_eq!(describe(br#"{"title":"Untitled","isFavorited":false}"#), About::default());
        assert_eq!(words(8, br"d\u00e9j\u00e0"), "déjà");
    }

    #[test]
    fn damaged_json_is_harmless() {
        let good = binary();
        for i in 0..good.len() {
            describe(&good[..i]);
            for value in [0, 0x7F, 0xCC, 0xDC, 0xEC, 0xFC, 0xFF] {
                let mut bad = good.clone();
                bad[i] = value;
                describe(&bad);
            }
        }
        assert_eq!(describe(&[0xFC, 255, 255, 255, 255, 255, 255, 255, 255]), About::default());
    }

    #[test]
    fn notes_keep_the_last_word() {
        let notes = Notes::parse("titre\ta\tUn\ntitre\ta\tDeux\nn'importe quoi\ncopie\tb\ntitre\tc\t\n");
        assert_eq!((notes.titles["a"].as_str(), notes.titles["c"].as_str()), ("Deux", ""));
        assert!(notes.copied.contains("b") && notes.copied.len() == 1);
    }

    #[test]
    fn any_folder_has_an_address() {
        let path = Path::new("C:\\Users\\Zoé #1\\m?.db");
        assert_eq!(address(path), "file:///C:/Users/Zo%C3%A9%20%231/m%3F.db?immutable=1");
    }
}
