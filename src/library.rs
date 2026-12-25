//! The clips already on the disk.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub game: String,
    /// Given by the user, or empty.
    pub title: String,
    /// Year, month, day, hour, minute, second: when it was recorded or, for the
    /// clip of a friend, when it arrived.
    pub date: [i64; 6],
    pub seconds: Option<u32>,
    pub bytes: u64,
    pub cut: bool,
    /// Sent by a friend.
    pub received: bool,
    pub modified: SystemTime,
    /// What a search looks into, prepared once.
    words: String,
}

/// How the clips are arranged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Date,
    Game,
    Size,
}

/// Lower case, without accents nor apostrophes, so that "evenement" finds
/// "Événement" and "garrys" finds "Garry's Mod".
fn plain(text: &str) -> String {
    let simple = |c: char| match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' | 'í' | 'ì' => 'i',
        'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '\u{a0}' => ' ',
        c => c,
    };
    text.chars().filter(|c| !matches!(c, '\'' | '’')).flat_map(char::to_lowercase).map(simple).collect()
}

/// The words typed by the user, ready to be compared with the clips.
pub struct Search(Vec<String>);

impl Search {
    pub fn new(text: &str) -> Self {
        Self(plain(text).split_whitespace().map(str::to_string).collect())
    }

    /// Every word must be there, in any order.
    pub fn finds(&self, item: &Item) -> bool {
        self.0.iter().all(|word| item.words.contains(word.as_str()))
    }
}

impl Item {
    /// Title, game, its initials ("lol", "cs2") and the date in two forms.
    fn prepare(mut self) -> Self {
        let letters = self.game.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next());
        let initials: String = letters.collect();
        let [year, month, day, ..] = self.date;
        let name = MONTHS[(month - 1).clamp(0, 11) as usize];
        let more = [(self.cut, "coupé"), (self.received, "reçu")].iter().filter(|m| m.0).map(|m| m.1).collect::<Vec<_>>().join(" ");
        let words = format!("{} {} {initials} {day} {name} {year} {day:02}/{month:02}/{year} {more}", self.title, self.game);
        self.words = plain(&words);
        self
    }

    /// The same clip, under another name.
    pub fn renamed(&mut self, path: PathBuf, title: &str) {
        (self.path, self.title) = (path, title.to_string());
        *self = self.clone().prepare();
    }
}

const CUT: &str = " coupé";
/// Between the game and the title, in the name of the file. Longer than a plain
/// hyphen, which the names of games may have.
const TITLE: &str = " – ";
pub const LONGEST_TITLE: usize = 40;

/// "gmod 2026-12-24 16-06-11" gives its last six numbers.
fn date_in(name: &str) -> Option<[i64; 6]> {
    let stamp = name.get(name.len().checked_sub(19)?..)?;
    let shape = stamp.bytes().map(|b| if b.is_ascii_digit() { b'0' } else { b });
    if !shape.eq(*b"0000-00-00 00-00-00") {
        return None;
    }
    let mut numbers = stamp.split(['-', ' ']).filter_map(|n| n.parse().ok());
    let mut out = [0; 6];
    out.iter_mut().for_each(|o| *o = numbers.next().unwrap_or(0));
    Some(out)
}

fn days([y, m, d]: [i64; 3]) -> i64 {
    // Days since a fixed origin, counting years from March.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + d
}

fn near(day: [i64; 3], today: [i64; 3]) -> Option<&'static str> {
    match days(today) - days(day) {
        0 => Some("Aujourd'hui"),
        1 => Some("Hier"),
        _ => None,
    }
}

const MONTHS: [&str; 12] = [
    "Janvier", "Février", "Mars", "Avril", "Mai", "Juin", "Juillet", "Août", "Septembre", "Octobre", "Novembre", "Décembre",
];

/// The days that go together under one heading.
fn period(day: [i64; 3], today: [i64; 3]) -> String {
    match near(day, today) {
        Some(name) => name.into(),
        None if (2..7).contains(&(days(today) - days(day))) => "Ces 7 derniers jours".into(),
        None => format!("{} {}", MONTHS[(day[1] - 1).clamp(0, 11) as usize], day[0]),
    }
}

/// Which clips to show.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Filter {
    #[default]
    All,
    Game(String),
    Received,
}

impl Filter {
    pub fn keeps(&self, item: &Item) -> bool {
        match self {
            Self::All => true,
            Self::Game(name) => same(name, &item.game),
            Self::Received => item.received,
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// Each game with its number of clips, in alphabetical order.
pub fn games(items: &[Item]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for item in items {
        match out.iter_mut().find(|(name, _)| same(name, &item.game)) {
            Some((_, count)) => *count += 1,
            None => out.push((item.game.clone(), 1)),
        }
    }
    out.sort_by_key(|(name, _)| name.to_lowercase());
    out
}

/// "850 Mo", "1,2 Go".
pub fn size(bytes: u64) -> String {
    match bytes as f64 / 1e6 {
        mega if mega < 999.5 => format!("{:.0} Mo", mega.ceil()),
        mega => format!("{:.1} Go", mega / 1000.0).replace('.', ","),
    }
}

/// Headings with the places of their clips in `items`, which starts with the
/// most recent one. The game played last comes first. By size, there is only
/// one heading, which tells the whole. `reverse`: the other way round.
pub fn arrange(
    items: &[Item],
    keep: impl Fn(&Item) -> bool,
    sort: Sort,
    reverse: bool,
    today: [i64; 3],
) -> Vec<(String, Vec<usize>)> {
    if sort == Sort::Size {
        let mut clips: Vec<usize> = (0..items.len()).filter(|i| keep(&items[*i])).collect();
        clips.sort_by_key(|i| std::cmp::Reverse(items[*i].bytes));
        if reverse {
            clips.reverse();
        }
        let whole = clips.iter().map(|i| items[*i].bytes).sum();
        return if clips.is_empty() { Vec::new() } else { vec![(format!("{} en tout", size(whole)), clips)] };
    }
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, item) in items.iter().enumerate().filter(|(_, item)| keep(item)) {
        let [year, month, day, ..] = item.date;
        let name = if sort == Sort::Game { item.game.clone() } else { period([year, month, day], today) };
        // By date, only the last heading can go on.
        let group = match sort {
            Sort::Game => groups.iter_mut().find(|(n, _)| same(n, &name)),
            _ => groups.last_mut().filter(|(n, _)| *n == name),
        };
        match group {
            Some((_, clips)) => clips.push(i),
            None => groups.push((name, vec![i])),
        }
    }
    if reverse {
        groups.iter_mut().for_each(|(_, clips)| clips.reverse());
        if sort == Sort::Date {
            groups.reverse();
        }
    }
    groups
}

/// "Aujourd'hui 16:06", "Hier 09:30", "3 janv. 18:00".
pub fn when(taken: [i64; 6], today: [i64; 3]) -> String {
    const MONTHS: [&str; 12] =
        ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
    let [year, month, day, hour, minute, _] = taken;
    let date = near([year, month, day], today).map(str::to_string).unwrap_or_else(|| {
        let year = if year == today[0] { String::new() } else { format!(" {year}") };
        format!("{day} {}{year}", MONTHS[(month - 1).clamp(0, 11) as usize])
    });
    format!("{date} {hour:02}:{minute:02}")
}

fn read(path: PathBuf, inside: bool, local: impl Fn(SystemTime) -> [i64; 6]) -> Option<Item> {
    let about = path.metadata().ok()?;
    let mut head = Vec::new();
    std::fs::File::open(&path).ok()?.take(256).read_to_end(&mut head).ok()?;
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let taken = date_in(&name);
    let received = folder == crate::links::RECEIVED;
    let modified = about.modified().ok()?;
    let (whole, _) = parts(&name);
    let (first, title) = whole.split_once(TITLE).unwrap_or((&whole, ""));
    // The clips of friends share one folder: the game is in their name.
    let game = if inside && !received { folder } else { first.to_string() };
    // Named by the user in the explorer.
    let title = if taken.is_none() && title.is_empty() && game != first { first } else { title };
    Some(Item {
        cut: uncut(name.strip_suffix(&date_of(&name)).unwrap_or(&name)).1,
        title: title.to_string(),
        game,
        received,
        date: taken.filter(|_| !received).unwrap_or_else(|| local(modified)),
        seconds: crate::mp4::duration_ms(&head).map(|ms| (ms as f64 / 1000.0).round() as u32),
        bytes: about.len(),
        modified,
        path,
        words: String::new(),
    }
    .prepare())
}

/// The date at the end of this name, as it is written, or nothing.
fn date_of(name: &str) -> String {
    if date_in(name).is_some() { name[name.len() - 19..].to_string() } else { String::new() }
}

/// Without the mark of a cut copy, and whether there was one.
fn uncut(head: &str) -> (&str, bool) {
    let head = head.trim();
    match head.rsplit_once(CUT) {
        Some((before, "")) => (before, true),
        Some((before, number)) if number.trim_start().parse::<u32>().is_ok() => (before, true),
        _ => (head, false),
    }
}

/// "gmod coupé 2026-12-24 16-06-11" gives "gmod" and its date, as it is written.
pub fn parts(name: &str) -> (String, String) {
    let date = date_of(name);
    (uncut(&name[..name.len() - date.len()]).0.to_string(), date)
}

/// Where the clip goes with this title, which may be empty.
pub fn titled(item: &Item, title: &str) -> PathBuf {
    let name = item.path.file_stem().unwrap_or_default().to_string_lossy();
    let date = date_of(&name);
    let whole = name[..name.len() - date.len()].trim();
    let (head, _) = uncut(whole);
    let first = match head.split_once(TITLE) {
        Some((first, _)) => first,
        None if date.is_empty() => &item.game,
        None => head,
    };
    // A title must not pass for a mark of Replik.
    let title = crate::games::file_name(title).replace(TITLE, " - ").replace(CUT, "\u{a0}coupé");
    let title: String = title.chars().take(LONGEST_TITLE).collect();
    let title = title.trim();
    let title = if title.is_empty() { String::new() } else { format!("{TITLE}{title}") };
    let mark = &whole[head.len()..];
    item.path.with_file_name(format!("{first}{title}{mark} {date}").trim().to_string() + ".mp4")
}

/// The clips that the user wants to find again, listed next to them: the list
/// follows the folder wherever it goes.
#[derive(Default)]
pub struct Favorites {
    folder: PathBuf,
    clips: std::collections::HashSet<PathBuf>,
    /// The list could not be read: writing it now would erase it.
    unread: bool,
}

impl Favorites {
    pub fn load(folder: &Path) -> Self {
        let read = std::fs::read_to_string(folder.join(FAVORITES));
        // An unplugged disk is not the same as a list that does not exist yet.
        let unread = read.as_ref().is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound || !folder.is_dir());
        let clips = read.unwrap_or_default().lines().filter(|l| !l.is_empty()).map(|l| folder.join(l)).collect();
        Self { folder: folder.into(), clips, unread }
    }

    /// Tries again to read a list that was out of reach.
    pub fn settle(&mut self) -> std::io::Result<()> {
        if self.unread {
            *self = Self::load(&self.folder);
        }
        if self.unread { Err(std::io::Error::other("la liste des favoris est illisible")) } else { Ok(()) }
    }

    pub fn has(&self, clip: &Path) -> bool {
        self.clips.contains(clip)
    }

    pub fn set(&mut self, clip: &Path, on: bool) -> std::io::Result<()> {
        self.settle()?;
        let changed = if on { self.clips.insert(clip.into()) } else { self.clips.remove(clip) };
        if changed { self.save() } else { Ok(()) }
    }

    pub fn renamed(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.settle()?;
        if !self.clips.remove(from) {
            return Ok(());
        }
        self.clips.insert(to.into());
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        let inside = self.clips.iter().filter_map(|c| c.strip_prefix(&self.folder).ok());
        let mut lines: Vec<_> = inside.map(|c| format!("{}\n", c.display())).collect();
        lines.sort();
        let partial = self.folder.join(FAVORITES).with_extension("part");
        std::fs::write(&partial, lines.concat())?;
        std::fs::rename(partial, self.folder.join(FAVORITES))
    }
}

const FAVORITES: &str = "favoris.txt";

/// This path, or one next to it if it is taken.
pub fn free_name(path: &Path) -> PathBuf {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let (game, date) = parts(&name);
    let other = |n: u32| path.with_file_name(format!("{game} {n} {date}").trim_end().to_string() + ".mp4");
    std::iter::once(path.to_path_buf()).chain((2..).map(other)).find(|p| !p.exists()).unwrap()
}

/// A free name for a cut copy. The date stays at the end, where it is read.
pub fn cut_name(path: &Path) -> PathBuf {
    let (game, date) = parts(&path.file_stem().unwrap_or_default().to_string_lossy());
    (1..)
        .map(|n| {
            let number = if n > 1 { format!(" {n}") } else { String::new() };
            path.with_file_name(format!("{game}{CUT}{number} {date}").trim().to_string() + ".mp4")
        })
        .find(|p| !p.exists())
        .unwrap()
}

/// Clips are stored one folder deep, by game. Most recent first. Only what
/// changed since `known` is opened. `local` gives the time on the user's clock.
pub fn scan(folder: &Path, known: &[Item], local: impl Fn(SystemTime) -> [i64; 6]) -> Vec<Item> {
    let inside = |f: &Path| std::fs::read_dir(f).into_iter().flatten().flatten().collect::<Vec<_>>();
    let mut files = Vec::new();
    for file in inside(folder) {
        if file.path().is_dir() {
            files.extend(inside(&file.path()).into_iter().map(|f| (f, true)));
        } else {
            files.push((file, false));
        }
    }
    let known: std::collections::HashMap<&Path, &Item> = known.iter().map(|i| (i.path.as_path(), i)).collect();
    let mut items = Vec::new();
    for (file, inside) in files {
        let path = file.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            continue;
        }
        // Given by Windows along with the name, at no cost.
        let about = file.metadata().ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        match known.get(path.as_path()).filter(|k| about == Some((k.bytes, k.modified))) {
            Some(item) => items.push((*item).clone()),
            None => items.extend(read(path, inside, &local)),
        }
    }
    items.sort_by(|a, b| (b.date, b.modified).cmp(&(a.date, a.modified)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_date_comes_from_the_name() {
        assert_eq!(date_in("gmod 2026-12-24 16-06-11"), Some([2026, 12, 24, 16, 6, 11]));
        assert_eq!(date_in("mon meilleur moment"), None);
        assert_eq!(date_in("été"), None);
        assert_eq!(date_in("ééééééééééé"), None);
    }

    #[test]
    fn a_cut_copy_keeps_its_date() {
        let name = |n: &str| cut_name(Path::new(n)).to_string_lossy().into_owned();
        assert_eq!(name("a/gmod 2026-12-24 16-06-11.mp4"), "a/gmod coupé 2026-12-24 16-06-11.mp4");
        assert_eq!(name("a/gmod coupé 2026-12-24 16-06-11.mp4"), "a/gmod coupé 2026-12-24 16-06-11.mp4");
        assert_eq!(name("a/fou rire.mp4"), "a/fou rire coupé.mp4");
        // Names chosen by someone else.
        assert_eq!(name("a/2026-12-24 16-06-11.mp4"), "a/coupé 2026-12-24 16-06-11.mp4");
        assert_eq!(name("a/é2026-12-24 16-06-11.mp4"), "a/é coupé 2026-12-24 16-06-11.mp4");
    }

    #[test]
    fn dates_are_told_simply() {
        let today = [2027, 1, 1];
        assert_eq!(when([2027, 1, 1, 9, 5, 0], today), "Aujourd'hui 09:05");
        assert_eq!(when([2026, 12, 31, 23, 59, 0], today), "Hier 23:59");
        assert_eq!(when([2026, 12, 24, 16, 6, 0], today), "24 déc. 2026 16:06");
        assert_eq!(when([2028, 2, 29, 8, 0, 0], [2028, 3, 1]), "Hier 08:00");
    }

    #[test]
    fn clips_are_found_in_the_game_folders() {
        let root = std::env::temp_dir().join(format!("replik-library-{}", std::process::id()));
        std::fs::create_dir_all(root.join("gmod")).unwrap();
        std::fs::write(root.join("gmod/gmod 2026-12-24 16-06-11.mp4"), b"x").unwrap();
        std::fs::write(root.join("gmod/gmod 2026-12-24 16-06-12.part"), b"x").unwrap();
        std::fs::write(root.join("renomme.mp4"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Reçus")).unwrap();
        std::fs::write(root.join("Reçus/Rust 2026-12-24 16-06-11.mp4"), b"x").unwrap();
        let taken = root.join("Reçus/Rust 2026-12-24 16-06-11.mp4");
        assert!(free_name(&taken).ends_with("Reçus/Rust 2 2026-12-24 16-06-11.mp4"));
        assert_eq!(free_name(&root.join("libre.mp4")), root.join("libre.mp4"));
        let local = |_| [2026, 12, 30, 0, 0, 0];
        let found = scan(&root, &[], local);
        assert_eq!(found.iter().filter(|i| i.received).count(), 1);
        // Nothing changed: the same list, without opening the files again.
        assert_eq!(scan(&root, &found, |_| panic!()), found);
        // By the day it arrived, and not the one it was recorded.
        assert_eq!(found.iter().find(|i| i.received).unwrap().date, local(SystemTime::now()));
        assert_eq!(found.last().unwrap().game, "gmod");
        let mut games: Vec<_> = found.into_iter().map(|i| i.game).collect();
        games.sort();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(games, ["Rust", "gmod", "renomme"]);
    }

    #[test]
    fn clips_are_arranged_under_headings() {
        let item = |game: &str, date: [i64; 3], received| Item {
            path: game.into(),
            game: game.into(),
            title: String::new(),
            date: [date[0], date[1], date[2], 12, 0, 0],
            seconds: None,
            bytes: 0,
            cut: false,
            received,
            modified: SystemTime::UNIX_EPOCH,
            words: String::new(),
        };
        let clips = [
            item("Rust", [2027, 1, 2], false),
            item("LoL", [2027, 1, 1], false),
            item("rust", [2026, 12, 29], true),
            item("LoL", [2026, 12, 3], false),
            item("LoL", [2025, 12, 3], false),
        ];
        let today = [2027, 1, 2];
        let show = |filter: &Filter, sort, oldest| {
            let groups = arrange(&clips, |c| filter.keeps(c), sort, oldest, today);
            groups.iter().map(|(n, c)| format!("{n} {c:?}")).collect::<Vec<_>>().join(", ")
        };
        assert_eq!(
            show(&Filter::All, Sort::Date, false),
            "Aujourd'hui [0], Hier [1], Ces 7 derniers jours [2], Décembre 2026 [3], Décembre 2025 [4]"
        );
        assert_eq!(show(&Filter::All, Sort::Game, false), "Rust [0, 2], LoL [1, 3, 4]");
        assert_eq!(show(&Filter::All, Sort::Game, true), "Rust [2, 0], LoL [4, 3, 1]");
        assert_eq!(show(&Filter::Game("lol".into()), Sort::Date, true), "Décembre 2025 [4], Décembre 2026 [3], Hier [1]");
        assert_eq!(show(&Filter::Received, Sort::Date, false), "Ces 7 derniers jours [2]");
        assert_eq!(games(&clips), [("LoL".to_string(), 3), ("Rust".to_string(), 2)]);
    }

    #[test]
    fn a_title_lives_in_the_name_of_the_file() {
        let root = std::env::temp_dir().join(format!("replik-titles-{}", std::process::id()));
        let folder = root.join("LoL");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(root.join("Reçus")).unwrap();
        // Written, renamed and read again.
        let check = |name: &str, title: &str, expected: &str| {
            let path = root.join(name);
            std::fs::write(&path, b"x").unwrap();
            let find = |p: &Path| scan(&root, &[], |_| [0; 6]).into_iter().find(|i| i.path == p).unwrap();
            let before = find(&path);
            let to = titled(&before, title);
            assert_eq!(to.file_name().unwrap().to_str().unwrap(), expected);
            std::fs::rename(&path, &to).unwrap();
            let after = find(&to);
            assert_eq!((&after.game, after.cut), (&before.game, before.cut), "{expected}");
            assert_eq!(titled(&after, &after.title), to);
            std::fs::remove_file(&to).unwrap();
            after.title
        };
        let title = check("LoL/LoL 2026-12-24 16-06-11.mp4", " Quadra : \"facile\" ", "LoL – Quadra facile 2026-12-24 16-06-11.mp4");
        assert_eq!(title, "Quadra facile");
        check("LoL/LoL – Quadra 2026-12-24 16-06-11.mp4", "Penta", "LoL – Penta 2026-12-24 16-06-11.mp4");
        assert_eq!(check("LoL/LoL – Quadra 2026-12-24 16-06-11.mp4", " ", "LoL 2026-12-24 16-06-11.mp4"), "");
        check("LoL/LoL coupé 2 2026-12-24 16-06-11.mp4", "Penta", "LoL – Penta coupé 2 2026-12-24 16-06-11.mp4");
        check("Reçus/Rust 2026-12-24 16-06-11.mp4", "Raid", "Rust – Raid 2026-12-24 16-06-11.mp4");
        assert_eq!(check("LoL/fou rire.mp4", "Fou rire 2", "LoL – Fou rire 2.mp4"), "Fou rire 2");
        assert_eq!(check("LoL/LoL 2026-12-24 16-06-11.mp4", "Il a coupé", "LoL – Il a\u{a0}coupé 2026-12-24 16-06-11.mp4"), "Il a\u{a0}coupé");
        assert_eq!(check("LoL/LoL 2026-12-24 16-06-11.mp4", "a – b", "LoL – a - b 2026-12-24 16-06-11.mp4"), "a - b");
        assert_eq!(check("LoL/LoL 2026-12-24 16-06-11.mp4", &"é".repeat(90), &format!("LoL – {} 2026-12-24 16-06-11.mp4", "é".repeat(40))), "é".repeat(40));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn favorites_are_kept_with_the_clips() {
        let root = std::env::temp_dir().join(format!("replik-favorites-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (a, b, c) = (root.join("LoL/été.mp4"), root.join("b.mp4"), root.join("LoL/c.mp4"));
        let mut list = Favorites::load(&root);
        list.set(&a, true).unwrap();
        list.set(&b, true).unwrap();
        list.set(&b, false).unwrap();
        list.renamed(&a, &c).unwrap();
        list.renamed(&b, &a).unwrap();
        let again = Favorites::load(&root);
        assert_eq!([&a, &b, &c].map(|p| again.has(p)), [false, false, true]);
        // The folder was moved.
        let moved = root.with_extension("ailleurs");
        std::fs::rename(&root, &moved).unwrap();
        assert!(Favorites::load(&moved).has(&moved.join("LoL/c.mp4")));
        // The disk of the clips comes back after the window was opened.
        let away = moved.with_extension("debranche");
        std::fs::rename(&moved, &away).unwrap();
        let mut list = Favorites::load(&moved);
        assert!(list.set(&moved.join("x.mp4"), true).is_err());
        std::fs::rename(&away, &moved).unwrap();
        list.set(&moved.join("x.mp4"), true).unwrap();
        assert!(["x.mp4", "LoL/c.mp4"].iter().all(|c| Favorites::load(&moved).has(&moved.join(c))));
        std::fs::remove_dir_all(&moved).unwrap();
    }

    fn clip(game: &str, title: &str, bytes: u64) -> Item {
        let modified = SystemTime::UNIX_EPOCH;
        let (game, title, date) = (game.to_string(), title.to_string(), [2026, 12, 24, 0, 0, 0]);
        Item { path: PathBuf::new(), game, title, date, seconds: None, bytes, cut: true, received: false, modified, words: String::new() }.prepare()
    }

    #[test]
    fn a_search_forgives_accents_and_knows_initials() {
        let item = clip("League of Legends", "L'Événement raté", 1);
        for text in ["", "evenement", "RATE", "lol", "legends rate", "24 dec", "décembre 2026", "24/12", "coupe", "  l’évén "] {
            assert!(Search::new(text).finds(&item), "{text}");
        }
        assert!(["rust", "lol rust", "reçu", "2025"].iter().all(|t| !Search::new(t).finds(&item)));
        assert!(Search::new("garrys").finds(&clip("Garry's Mod", "", 1)));
        assert!(Search::new("cs2").finds(&clip("Counter-Strike 2", "", 1)));
        let mut item = item;
        item.renamed("x".into(), "Penta");
        assert!(Search::new("penta lol").finds(&item) && !Search::new("rate").finds(&item));
    }

    #[test]
    fn the_heaviest_clips_come_first() {
        let clips = [clip("a", "", 5_000_000), clip("b", "", 900_000_000), clip("c", "", 400_000_000)];
        let show = |reverse| arrange(&clips, |_| true, Sort::Size, reverse, [2027, 1, 1]);
        assert_eq!(show(false), [("1,3 Go en tout".to_string(), vec![1, 2, 0])]);
        assert_eq!(show(true)[0].1, [0, 2, 1]);
        assert_eq!(arrange(&clips, |_| false, Sort::Size, false, [2027, 1, 1]), []);
        assert_eq!([1, 850_000_000, 999_900_000].map(size), ["1 Mo", "850 Mo", "1,0 Go"]);
    }
}
