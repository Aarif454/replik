//! The user's choices, in a small text file that the window writes and the
//! recorder watches.

use std::path::{Path, PathBuf};

use crate::library::Sort;
use crate::voice::Filter;

pub const SECONDS: std::ops::RangeInclusive<u32> = 15..=300;
/// Decibels under the loudest possible sound.
pub const MIC_FLOOR: std::ops::RangeInclusive<u32> = 0..=100;

/// Without Nitro, with Nitro Basic, with Nitro (1000 for some accounts).
pub const DISCORD_SIZES: [u32; 3] = [20, 50, 500];

/// Name, image height, megabits per second.
pub const QUALITIES: [(&str, u32, u32); 3] = [("Légère", 720, 6), ("Normale", 1080, 10), ("Haute", 1440, 20)];

/// A program whose sound goes into the clips, besides the game.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// Executable name without its extension.
    pub name: String,
    pub on: bool,
    pub volume: u32,
}

/// What the user decided about a program that was not, or wrongly, taken for a game.
#[derive(Clone, Debug, PartialEq)]
pub struct GameChoice {
    /// Executable name without its extension.
    pub name: String,
    pub on: bool,
}

const SORTS: [(Sort, &str); 3] = [(Sort::Date, "date"), (Sort::Game, "jeu"), (Sort::Size, "taille")];

/// Always offered, since that is where friends talk.
pub const DISCORD: &str = "Discord";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub seconds: u32,
    /// Windows virtual key code.
    pub key: u16,
    pub folder: PathBuf,
    /// Percentages.
    pub game_volume: u32,
    pub mic: bool,
    pub mic_volume: u32,
    /// The chosen microphone, as Windows numbers it, and its name. Nothing for
    /// the one that Windows prefers.
    pub mic_device: String,
    pub mic_name: String,
    /// Removes the background noise of the microphone.
    pub mic_clean: bool,
    /// Mutes the microphone when nobody talks louder than minus `mic_floor` decibels.
    pub mic_gate: bool,
    pub mic_floor: u32,
    pub apps: Vec<App>,
    pub height: u32,
    pub megabits: u32,
    pub fps: u32,
    /// Largest file that Discord accepts from this user, in megabytes.
    pub discord: u32,
    /// Invitation code, which allows to share by link.
    pub code: String,
    /// Plays a sound once the clip is saved.
    pub chime: bool,
    pub chime_volume: u32,
    /// Name of the user's own sound, or nothing for the one of Replik.
    pub chime_name: String,
    pub games: Vec<GameChoice>,
    /// Folder of the clips of Medal, shown among the others, or nothing.
    pub medal: PathBuf,
    /// How the window arranges the clips.
    pub sort: Sort,
    /// Shows a message on the screen once the clip is saved.
    pub toast: bool,
}

impl Settings {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            seconds: 120,
            key: 0x2D,
            folder,
            game_volume: 100,
            mic: true,
            mic_volume: 100,
            mic_device: String::new(),
            mic_name: String::new(),
            mic_clean: false,
            mic_gate: false,
            mic_floor: 60,
            apps: vec![App { name: DISCORD.into(), on: true, volume: 100 }],
            height: 1080,
            megabits: 10,
            fps: 60,
            discord: DISCORD_SIZES[0],
            code: String::new(),
            chime: true,
            chime_volume: 50,
            chime_name: String::new(),
            games: Vec::new(),
            medal: PathBuf::new(),
            sort: Sort::Date,
            toast: true,
        }
    }

    /// Anything missing or unreadable keeps its default value.
    pub fn parse(text: &str, folder: PathBuf) -> Self {
        let mut s = Self::new(folder);
        for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            let number = |target: &mut u32, min, max| {
                if let Ok(n) = value.parse::<u32>() {
                    *target = n.clamp(min, max);
                }
            };
            match name.trim() {
                "duree" => number(&mut s.seconds, *SECONDS.start(), *SECONDS.end()),
                "touche" => s.key = value.parse().unwrap_or(s.key),
                "dossier" if !value.is_empty() => s.folder = value.into(),
                "volume_jeu" => number(&mut s.game_volume, 0, 400),
                "micro" => s.mic = value == "oui",
                "volume_micro" => number(&mut s.mic_volume, 0, 400),
                "micro_choisi" => {
                    let (device, name) = value.split_once(' ').unwrap_or_default();
                    (s.mic_device, s.mic_name) = (device.into(), name.into());
                }
                "micro_sans_bruit" => s.mic_clean = value == "oui",
                "micro_coupe_sans_voix" => s.mic_gate = value == "oui",
                "seuil_micro" => number(&mut s.mic_floor, *MIC_FLOOR.start(), *MIC_FLOOR.end()),
                "application" => {
                    let mut parts = value.splitn(3, ' ');
                    if let (Some(on), Some(Ok(volume)), Some(name)) =
                        (parts.next(), parts.next().map(str::parse::<u32>), parts.next())
                    {
                        s.apps.retain(|a| !a.name.eq_ignore_ascii_case(name));
                        s.apps.push(App { name: name.into(), on: on == "oui", volume: volume.min(400) });
                    }
                }
                "hauteur" => number(&mut s.height, 240, 2160),
                "debit" => number(&mut s.megabits, 1, 100),
                "images_par_seconde" => number(&mut s.fps, 10, 240),
                "taille_discord" => number(&mut s.discord, 5, 1000),
                "code_de_partage" if value.bytes().all(|b| b.is_ascii_alphanumeric()) => s.code = value.into(),
                "son_de_confirmation" => s.chime = value == "oui",
                "volume_son_clip" => number(&mut s.chime_volume, 0, 100),
                // Until 0.4.1, the same slider was louder. 50 was the default.
                "volume_confirmation" => {
                    let mut old = 50;
                    number(&mut old, 0, 100);
                    s.chime_volume = if old == 50 { 50 } else { (old * 5 / 4).min(100) };
                }
                "son_choisi" => s.chime_name = value.into(),
                "message_a_l_ecran" => s.toast = value == "oui",
                "clips_medal" => s.medal = value.into(),
                "tri" => s.sort = SORTS.iter().find(|n| n.1 == value).map_or(s.sort, |n| n.0),
                "jeu" => {
                    if let Some((on, name)) = value.split_once(' ') {
                        s.games.retain(|g| !g.name.eq_ignore_ascii_case(name));
                        s.games.push(GameChoice { name: name.into(), on: on == "oui" });
                    }
                }
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        let yes = |b| if b { "oui" } else { "non" };
        let apps: String = self
            .apps
            .iter()
            .map(|a| format!("application = {} {} {}\n", yes(a.on), a.volume, a.name))
            .collect();
        let games: String = self.games.iter().map(|g| format!("jeu = {} {}\n", yes(g.on), g.name)).collect();
        format!(
            "duree = {}\ntouche = {}\ndossier = {}\nvolume_jeu = {}\nmicro = {}\nvolume_micro = {}\n\
             micro_choisi = {} {}\nmicro_sans_bruit = {}\nmicro_coupe_sans_voix = {}\nseuil_micro = {}\n\
             hauteur = {}\ndebit = {}\nimages_par_seconde = {}\ntaille_discord = {}\ncode_de_partage = {}\nson_de_confirmation = {}\n\
             volume_son_clip = {}\nson_choisi = {}\nmessage_a_l_ecran = {}\nclips_medal = {}\ntri = {}\n{apps}{games}",
            self.seconds,
            self.key,
            self.folder.display(),
            self.game_volume,
            yes(self.mic),
            self.mic_volume,
            self.mic_device,
            self.mic_name,
            yes(self.mic_clean),
            yes(self.mic_gate),
            self.mic_floor,
            self.height,
            self.megabits,
            self.fps,
            self.discord,
            self.code,
            yes(self.chime),
            self.chime_volume,
            self.chime_name,
            yes(self.toast),
            self.medal.display(),
            SORTS.iter().find(|n| n.0 == self.sort).map_or("", |n| n.1),
        )
    }

    pub fn load(path: &Path, folder: PathBuf) -> Self {
        Self::parse(&std::fs::read_to_string(path).unwrap_or_default(), folder)
    }

    /// The recorder may read at any time: it must never see half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let partial = path.with_extension("part");
        std::fs::write(&partial, self.text())?;
        std::fs::rename(partial, path)
    }

    /// What to do to the voice when a clip is saved. The volume is already applied
    /// by then, and must not change what counts as a voice.
    pub fn voice(&self) -> Filter {
        let floor = 32768.0 * 10f32.powf(self.mic_floor as f32 / -20.0) * self.mic_volume as f32 / 100.0;
        Filter { clean: self.mic_clean, floor: self.mic_gate.then_some(floor) }
    }

    /// Whether going from `self` to `other` needs a new recording.
    pub fn records_like(&self, other: &Self) -> bool {
        let kept = |s: &Self| Self {
            key: 0,
            folder: PathBuf::new(),
            discord: 0,
            code: String::new(),
            chime: false,
            chime_volume: 0,
            chime_name: String::new(),
            games: Vec::new(),
            medal: PathBuf::new(),
            sort: Sort::Date,
            toast: false,
            mic_clean: false,
            mic_gate: false,
            mic_floor: 0,
            // Only there to be shown.
            mic_name: String::new(),
            ..s.clone()
        };
        kept(self) == kept(other)
    }

    /// Expected size of a clip, in megabytes.
    pub fn clip_megabytes(&self) -> u32 {
        // Each source has its track; with several, one more mixes them.
        let others = self.mic as usize + self.apps.iter().filter(|a| a.on).count();
        let tracks = if others > 0 { others + 2 } else { 1 };
        (self.seconds as f64 * (self.megabits as f64 + 0.2 * tracks as f64) / 8.0).round() as u32
    }
}

/// "45 s", "2 min", "2 min 30".
pub fn duration(seconds: u32) -> String {
    match (seconds / 60, seconds % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s:02}"),
    }
}

/// Keys that share their code with the numeric pad and differ by a flag.
pub fn extended(key: u16) -> bool {
    matches!(key, 0x21..=0x28 | 0x2D | 0x2E)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_saved_is_read_back() {
        let s = Settings {
            seconds: 45,
            key: 0x77,
            folder: "D:\\Mes clips = été".into(),
            mic: false,
            mic_clean: true,
            mic_gate: true,
            mic_floor: 40,
            mic_device: "{0.0.1.0}.{ab-cd}".into(),
            mic_name: "Micro (Casque = 2)".into(),
            chime: false,
            chime_volume: 12,
            chime_name: "Mon son = à moi.mp3".into(),
            code: "AbC123".into(),
            medal: "D:\\Medal\\Été".into(),
            sort: Sort::Size,
            toast: false,
            games: vec![GameChoice { name: "Mon jeu".into(), on: true }, GameChoice { name: "vlc".into(), on: false }],
            apps: vec![
                App { name: DISCORD.into(), on: false, volume: 80 },
                App { name: "Ma Musique 2".into(), on: true, volume: 30 },
            ],
            ..Settings::new("x".into())
        };
        assert_eq!(Settings::parse(&s.text(), "y".into()), s);
    }

    #[test]
    fn a_damaged_file_falls_back_to_the_defaults() {
        let d = Settings::new("x".into());
        assert_eq!(Settings::parse("", "x".into()), d);
        assert_eq!(Settings::parse("duree = beaucoup\nn'importe quoi\ntouche=\ndossier =\napplication = oui\njeu = oui", "x".into()), d);
        assert_eq!(Settings::parse("duree = 99999", "x".into()).seconds, 300);
        // The volume chosen before keeps its loudness, and the default moves.
        let volume = |text: &str| Settings::parse(text, "x".into()).chime_volume;
        assert_eq!(["volume_confirmation = 40", "volume_confirmation = 50", "volume_son_clip = 40"].map(volume), [50, 50, 40]);
    }

    #[test]
    fn only_some_changes_restart_the_recording() {
        let a = Settings::new("x".into());
        assert!(a.records_like(&Settings { key: 1, discord: 50, mic_clean: true, mic_gate: true, mic_floor: 30, chime: false, chime_volume: 3, chime_name: "b".into(), sort: Sort::Game, toast: false, medal: "m".into(), folder: "z".into(), ..a.clone() }));
        assert!(!a.records_like(&Settings { seconds: 30, ..a.clone() }));
        assert!(!a.records_like(&Settings { mic: false, ..a.clone() }));
        assert!(!a.records_like(&Settings { mic_device: "b".into(), ..a.clone() }));
    }

    #[test]
    fn the_volume_does_not_change_what_counts_as_a_voice() {
        let s = Settings { mic_gate: true, mic_floor: 40, mic_volume: 200, ..Settings::new("x".into()) };
        assert!((s.voice().floor.unwrap() - 655.36).abs() < 0.1);
        assert!(!Settings::new("x".into()).voice().active());
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!([15, 60, 150, 65].map(duration), ["15 s", "1 min", "2 min 30", "1 min 05"]);
    }
}
