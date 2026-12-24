//! What goes through the network, as text: links, orders given by web pages, and
//! releases. Anything that comes from outside is checked here.

use std::path::PathBuf;

pub const SERVER: &str = "https://replik.replik-serveur.workers.dev";

/// Folder of the clips sent by friends, inside the clips folder.
pub const RECEIVED: &str = "Reçus";

#[derive(Debug, PartialEq)]
pub enum Order {
    /// Fetch this clip.
    Clip(String),
    /// Use this code to share.
    Invitation(String),
}

fn plain(text: &str, length: std::ops::RangeInclusive<usize>) -> Option<String> {
    let text = text.trim_end_matches('/');
    (length.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| text.to_string())
}

/// Reads an address, either pasted by the user or given by the browser. Any web
/// page can send one: nothing else than a plain identifier gets through.
pub fn order(text: &str) -> Option<Order> {
    let text = text.trim();
    let clip = |t: &str| plain(t, 14..=14).map(Order::Clip);
    let invitation = |t: &str| plain(t, 10..=100).map(Order::Invitation);
    if let Some(rest) = text.strip_prefix("replik://") {
        let (kind, value) = rest.split_once('/')?;
        return match kind {
            "clip" => clip(value),
            "invitation" => invitation(value),
            _ => None,
        };
    }
    let rest = text.strip_prefix(SERVER)?;
    match rest.strip_prefix("/c/") {
        Some(id) => clip(id),
        None => invitation(rest.strip_prefix("/invitation#")?),
    }
}

/// A clip that is online.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: String,
    /// Milliseconds since 1970.
    pub expires: u64,
    pub clip: PathBuf,
}

impl Link {
    pub fn address(&self) -> String {
        format!("{SERVER}/c/{}", self.id)
    }
}

pub fn read_links(text: &str, now: u64) -> Vec<Link> {
    let read = |line: &str| {
        let mut parts = line.splitn(3, ' ');
        let (id, expires, clip) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?);
        Some(Link { id: id.into(), expires, clip: clip.into() })
    };
    text.lines().filter_map(read).filter(|l| l.expires > now).collect()
}

pub fn write_links(links: &[Link]) -> String {
    links.iter().map(|l| format!("{} {} {}\n", l.id, l.expires, l.clip.display())).collect()
}

/// "encore 4 jours", "encore 1 heure".
pub fn left(expires: u64, now: u64) -> String {
    let hours = expires.saturating_sub(now).div_ceil(3_600_000).max(1);
    match hours {
        1 => "encore 1 heure".into(),
        2..=47 => format!("encore {hours} heures"),
        _ => format!("encore {} jours", hours / 24),
    }
}

/// A safe file name for a clip whose name was chosen by someone else.
pub fn file_name(name: &str) -> String {
    const DEVICES: [&str; 6] = ["con", "prn", "aux", "nul", "com", "lpt"];
    let stem = name.strip_suffix(".mp4").unwrap_or(name);
    let clean: String = stem.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    // The date is at the end: a name too long loses its beginning.
    let extra = clean.chars().count().saturating_sub(120);
    let kept: String = clean.chars().skip(extra).collect();
    let kept = kept.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let device = kept.split(['.', ' ']).next().unwrap_or_default().trim_end_matches(|c: char| c.is_ascii_digit());
    if kept.is_empty() || DEVICES.iter().any(|d| device.eq_ignore_ascii_case(d)) {
        return format!("clip {kept}").trim().to_string() + ".mp4";
    }
    format!("{kept}.mp4")
}

/// Description of the latest version, published next to it.
#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub size: u64,
    pub sha256: Vec<u8>,
    pub signature: Vec<u8>,
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
    let digits = digits.filter(|d| d.len() % 2 == 0)?;
    Some(digits.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect())
}

impl Release {
    pub fn parse(text: &str) -> Option<Self> {
        let get = |name: &str| text.lines().filter_map(|l| l.split_once('=')).find(|(n, _)| n.trim() == name).map(|(_, v)| v.trim());
        let release = Self {
            version: get("version")?.into(),
            size: get("taille")?.parse().ok()?,
            sha256: hex(get("sha256")?)?,
            signature: hex(get("signature")?)?,
        };
        (release.sha256.len() == 32 && release.signature.len() == 64 && numbers(&release.version).is_some()).then_some(release)
    }

    /// The text that is signed. The version is part of it: an old release cannot
    /// be passed off as a new one.
    pub fn signed(&self) -> String {
        let sha: String = self.sha256.iter().map(|b| format!("{b:02x}")).collect();
        format!("replik {} {} {sha}", self.version, self.size)
    }

    pub fn newer_than(&self, version: &str) -> bool {
        numbers(&self.version) > numbers(version)
    }
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let numbers: Option<Vec<u32>> = version.split('.').map(|n| n.parse().ok()).collect();
    numbers?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_orders_are_accepted() {
        let clip = || Some(Order::Clip("AbCdEf12345678".into()));
        assert_eq!(order("replik://clip/AbCdEf12345678"), clip());
        assert_eq!(order("replik://clip/AbCdEf12345678/"), clip());
        assert_eq!(order(&format!("  {SERVER}/c/AbCdEf12345678\n")), clip());
        let code = "ABCDEFGHJKLM23456789";
        assert_eq!(order(&format!("replik://invitation/{code}")), Some(Order::Invitation(code.into())));
        assert_eq!(order(&format!("{SERVER}/invitation#{code}")), Some(Order::Invitation(code.into())));
        for wrong in [
            "",
            "replik://clip/",
            "replik://clip/../../etc/passwd",
            "replik://clip/AbCdEf1234567",
            "replik://clip/AbCdEf1234567%",
            "replik://clip/AbCdEf12345678?x=1",
            "replik://lancer/AbCdEf12345678",
            "https://ailleurs.example/c/AbCdEf12345678",
            "https://replik.replik-serveur.workers.dev.ailleurs.example/c/AbCdEf12345678",
            "replik://invitation/a b c d e f g",
        ] {
            assert_eq!(order(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn links_are_kept_until_they_expire() {
        let link = |id: &str, expires| Link { id: id.into(), expires, clip: "C:\\Mes clips\\été 1.mp4".into() };
        let links = [link("a", 100), link("b", 200)];
        assert_eq!(read_links(&write_links(&links), 50), links);
        assert_eq!(read_links(&write_links(&links), 150), links[1..]);
        assert_eq!(read_links("abime\n\nx y z", 0), []);
        assert_eq!([left(5 * 86_400_000, 0), left(3_600_000, 0), left(0, 5)], ["encore 5 jours", "encore 1 heure", "encore 1 heure"]);
    }

    #[test]
    fn names_from_outside_cannot_escape_the_folder() {
        assert_eq!(file_name("gmod 2026-12-24 16-06-11.mp4"), "gmod 2026-12-24 16-06-11.mp4");
        assert_eq!(file_name("..\\..\\Démarrage\\x.exe"), "Démarrage x.exe.mp4");
        assert_eq!(file_name("../../a:b\u{0}c"), "a b c.mp4");
        assert_eq!(file_name("..."), "clip.mp4");
        assert_eq!(file_name("NUL.mp4"), "clip NUL.mp4");
        assert_eq!(file_name("com1.txt.mp4"), "clip com1.txt.mp4");
        let long = file_name(&format!("{} 2026-12-24 16-06-11.mp4", "é".repeat(400)));
        assert!(long.chars().count() <= 124 && long.ends_with("é 2026-12-24 16-06-11.mp4"));
    }

    #[test]
    fn a_release_must_be_complete() {
        let text = format!("version = 0.10.2\ntaille = 12\nsha256 = {}\nsignature = {}\n", "ab".repeat(32), "cd".repeat(64));
        let release = Release::parse(&text).unwrap();
        assert_eq!(release.signed(), format!("replik 0.10.2 12 {}", "ab".repeat(32)));
        assert!(release.newer_than("0.9.9") && !release.newer_than("0.10.2") && !release.newer_than("1.0.0"));
        assert_eq!(Release::parse(&text.replace("cd", "c")), None);
        assert_eq!(Release::parse(&text.replace("0.10.2", "0.10.x")), None);
        assert_eq!(Release::parse("<html>panne</html>"), None);
    }
}
