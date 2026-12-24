//! The clips already on the disk.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub game: String,
    /// Year, month, day, hour, minute, second: when it was recorded or, for the
    /// clip of a friend, when it arrived.
    pub date: [i64; 6],
    pub seconds: Option<u32>,
    pub bytes: u64,
    pub cut: bool,
    /// Sent by a friend.
    pub received: bool,
    pub modified: SystemTime,
}

const CUT: &str = " coupé";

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

/// The days that go together under one heading.
fn period(day: [i64; 3], today: [i64; 3]) -> String {
    const MONTHS: [&str; 12] = [
        "Janvier", "Février", "Mars", "Avril", "Mai", "Juin", "Juillet", "Août", "Septembre", "Octobre", "Novembre", "Décembre",
    ];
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
    fn keeps(&self, item: &Item) -> bool {
        match self {
            Self::All => true,
            Self::Game(name) => same(name, &item.game),
            Self::Received => item.received,
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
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

/// Headings with the places of their clips in `items`, which starts with the
/// most recent one. The game played last comes first.
pub fn arrange(items: &[Item], filter: &Filter, by_game: bool, oldest: bool, today: [i64; 3]) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, item) in items.iter().enumerate().filter(|(_, item)| filter.keeps(item)) {
        let [year, month, day, ..] = item.date;
        let name = if by_game { item.game.clone() } else { period([year, month, day], today) };
        match groups.iter_mut().find(|(n, _)| same(n, &name)) {
            Some((_, clips)) => clips.push(i),
            None => groups.push((name, vec![i])),
        }
    }
    if oldest {
        groups.iter_mut().for_each(|(_, clips)| clips.reverse());
        if !by_game {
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

fn read(path: PathBuf, local: impl Fn(SystemTime) -> [i64; 6]) -> Option<Item> {
    let about = path.metadata().ok()?;
    let mut head = Vec::new();
    std::fs::File::open(&path).ok()?.take(256).read_to_end(&mut head).ok()?;
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let folder = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let taken = date_in(&name);
    let received = folder == crate::links::RECEIVED;
    let modified = about.modified().ok()?;
    Some(Item {
        cut: name.contains(CUT),
        // The clips of friends share one folder: the game is in their name.
        game: match taken {
            Some(_) if received => parts(&name).0,
            Some(_) => folder,
            None => name,
        },
        received,
        date: taken.filter(|_| !received).unwrap_or_else(|| local(modified)),
        seconds: crate::mp4::duration_ms(&head).map(|ms| (ms as f64 / 1000.0).round() as u32),
        bytes: about.len(),
        modified,
        path,
    })
}

/// "gmod coupé 2026-12-24 16-06-11" gives "gmod" and its date, as it is written.
pub fn parts(name: &str) -> (String, String) {
    let at = if date_in(name).is_some() { name.len() - 19 } else { name.len() };
    let game = name[..at].split(CUT).next().unwrap_or_default().trim();
    (game.to_string(), name[at..].to_string())
}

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
        if file.path().is_dir() { files.extend(inside(&file.path())) } else { files.push(file) }
    }
    let known: std::collections::HashMap<&Path, &Item> = known.iter().map(|i| (i.path.as_path(), i)).collect();
    let mut items = Vec::new();
    for file in files {
        let path = file.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
            continue;
        }
        // Given by Windows along with the name, at no cost.
        let about = file.metadata().ok().and_then(|m| Some((m.len(), m.modified().ok()?)));
        match known.get(path.as_path()).filter(|k| about == Some((k.bytes, k.modified))) {
            Some(item) => items.push((*item).clone()),
            None => items.extend(read(path, &local)),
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
            date: [date[0], date[1], date[2], 12, 0, 0],
            seconds: None,
            bytes: 0,
            cut: false,
            received,
            modified: SystemTime::UNIX_EPOCH,
        };
        let clips = [
            item("Rust", [2027, 1, 2], false),
            item("LoL", [2027, 1, 1], false),
            item("rust", [2026, 12, 29], true),
            item("LoL", [2026, 12, 3], false),
            item("LoL", [2025, 12, 3], false),
        ];
        let today = [2027, 1, 2];
        let show = |filter: &Filter, by_game, oldest| {
            let groups = arrange(&clips, filter, by_game, oldest, today);
            groups.iter().map(|(n, c)| format!("{n} {c:?}")).collect::<Vec<_>>().join(", ")
        };
        assert_eq!(
            show(&Filter::All, false, false),
            "Aujourd'hui [0], Hier [1], Ces 7 derniers jours [2], Décembre 2026 [3], Décembre 2025 [4]"
        );
        assert_eq!(show(&Filter::All, true, false), "Rust [0, 2], LoL [1, 3, 4]");
        assert_eq!(show(&Filter::All, true, true), "Rust [2, 0], LoL [4, 3, 1]");
        assert_eq!(show(&Filter::Game("lol".into()), false, true), "Décembre 2025 [4], Décembre 2026 [3], Hier [1]");
        assert_eq!(show(&Filter::Received, false, false), "Ces 7 derniers jours [2]");
        assert_eq!(games(&clips), [("LoL".to_string(), 3), ("Rust".to_string(), 2)]);
    }
}
