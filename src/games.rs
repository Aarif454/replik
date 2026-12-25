//! What counts as a game and what it is called, from the place of its file.

/// Folders where the shops put their games, each in a folder of its own.
const SHOPS: &[&str] = &[
    STEAM,
    "\\epic games\\",
    "\\xboxgames\\",
    "\\riot games\\",
    "\\gog galaxy\\games\\",
    "\\gog games\\",
    "\\ubisoft game launcher\\games\\",
    "\\ea games\\",
    "\\origin games\\",
    "\\rockstar games\\",
    ROBLOX,
];
const STEAM: &str = "\\steamapps\\common\\";
const ROBLOX: &str = "\\roblox\\versions\\";

/// Never games, wherever they are and even when they fill the screen.
const OTHERS: &[&str] = &[
    "explorer", "chrome", "msedge", "firefox", "opera", "brave", "discord", "claude", "code", "antigravity", "vlc",
    "replik", "wallpaper32", "wallpaper64", "ui32", "steamwebhelper", "steam", "medal", "obs64", "applicationframehost",
    "lockapp", "searchhost", "shellexperiencehost", "startmenuexperiencehost", "textinputhost", "windowsterminal",
    "taskmgr", "leagueclient", "leagueclientux", "leagueclientuxrender", "riot client", "riotclientservices",
    "riotclientux", "robloxstudiobeta", "unrealeditor", "crosshairx", "vrmonitor", "vrserver", "blender", "aseprite",
    "eadesktop", "upc", "ubisoftconnect", "battle.net", "deluge",
];

/// Parts of names that give away what comes along with a game.
const TOOLS: &[&str] =
    &["launcher", "crash", "setup", "install", "updater", "redist", "helper", "anticheat", "battleye", "overlay"];

pub fn never(name: &str) -> bool {
    let name = name.to_lowercase();
    OTHERS.contains(&name.as_str()) || TOOLS.iter().any(|t| name.contains(t))
}

/// A game in the folder of a shop.
#[derive(Debug, PartialEq)]
pub struct Place<'a> {
    /// For Steam, the folder that also holds the names of the games.
    pub steam: Option<&'a str>,
    pub folder: &'a str,
}

pub fn place(path: &str) -> Option<Place<'_>> {
    // Same length as the path, letter for letter.
    let lower = path.to_ascii_lowercase();
    let (shop, at) = SHOPS.iter().find_map(|s| Some((*s, lower.find(s)?)))?;
    let (folder, _) = path[at + shop.len()..].split_once('\\')?;
    let steam = (shop == STEAM).then(|| &path[..at + "\\steamapps".len()]);
    Some(Place { steam, folder })
}

/// Executable name without its extension.
pub fn program(path: &str) -> &str {
    let file = path.rsplit('\\').next().unwrap_or(path);
    let dot = file.len().saturating_sub(4);
    if file.get(dot..).is_some_and(|e| e.eq_ignore_ascii_case(".exe")) { &file[..dot] } else { file }
}

/// The value of `key` in a file of Steam: `"name"   "Garry's Mod"`.
pub fn steam_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.trim().splitn(3, '"').skip(1);
        let (name, rest) = (parts.next()?, parts.next()?);
        let value = rest.trim().strip_prefix('"')?.strip_suffix('"')?;
        name.eq_ignore_ascii_case(key).then(|| value.replace("\\\"", "\"").replace("\\\\", "\\"))
    })
}

/// The name shown to the user, which also names the clips. `shop` is the one
/// given by the shop, when it says so.
pub fn title(path: &str, window: &str, shop: Option<String>) -> String {
    let program = program(path);
    let lower = program.to_lowercase();
    let name = if let Some(name) = shop {
        name
    } else if lower.starts_with("roblox") {
        "Roblox".into()
    } else if lower.starts_with("fivem") {
        "FiveM".into()
    } else if lower.starts_with("java") && window.starts_with("Minecraft") {
        "Minecraft".into()
    } else if let Some(place) = place(path) {
        place.folder.into()
    } else {
        let end = ["-win64-shipping", "-wingdk-shipping"].iter().find_map(|s| lower.find(s)).unwrap_or(program.len());
        program.get(..end).unwrap_or(program).into()
    };
    let name = file_name(&name);
    if name.is_empty() { program.to_string() } else { name }
}

/// Without what Windows refuses in the name of a file or of a folder.
pub fn file_name(name: &str) -> String {
    let kept = |c: &char| !c.is_control() && !"<>:\"/\\|?*®™©".contains(*c);
    let name: String = name.chars().filter(kept).take(60).collect();
    name.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_found_in_the_folders_of_the_shops() {
        let gmod = r"D:\SteamLibrary\steamapps\common\GarrysMod\bin\win64\gmod.exe";
        assert_eq!(place(gmod), Some(Place { steam: Some(r"D:\SteamLibrary\steamapps"), folder: "GarrysMod" }));
        let lol = r"C:\Riot Games\League of Legends\Game\League of Legends.exe";
        assert_eq!(place(lol), Some(Place { steam: None, folder: "League of Legends" }));
        assert_eq!(place(r"C:\Program Files\Deluge\deluge.exe"), None);
        assert_eq!(place(r"C:\Riot Games\seul.exe"), None);
        assert_eq!(place(r"C:\É\İ\XboxGames\Halo\Content\halo.exe").unwrap().folder, "Halo");
    }

    #[test]
    fn what_comes_along_with_a_game_is_not_one() {
        for name in ["LeagueClientUx", "Riot Client", "EpicGamesLauncher", "UnityCrashHandler64", "chrome", "Launcher"] {
            assert!(never(name), "{name}");
        }
        for name in ["RustClient", "League of Legends", "FortniteClient-Win64-Shipping", "javaw", "gmod", "cs2"] {
            assert!(!never(name), "{name}");
        }
    }

    #[test]
    fn games_get_the_name_people_know() {
        let name = |path, window| title(path, window, None);
        assert_eq!(name(r"C:\Riot Games\VALORANT\live\VALORANT-Win64-Shipping.exe", ""), "VALORANT");
        assert_eq!(name(r"D:\Jeux\Bodycam-Win64-Shipping.exe", ""), "Bodycam");
        assert_eq!(name(r"C:\Users\a\AppData\Local\Roblox\Versions\version-9ac\RobloxPlayerBeta.exe", ""), "Roblox");
        assert_eq!(name(r"C:\java\bin\javaw.exe", "Minecraft 1.21.4 - Solo"), "Minecraft");
        assert_eq!(name(r"C:\java\bin\javaw.exe", "Autre chose"), "javaw");
        assert_eq!(name(r"D:\Jeux\ACOrigins.EXE", ""), "ACOrigins");
        assert_eq!(title(r"D:\a.exe", "", Some("Rocket League®".into())), "Rocket League");
        assert_eq!(title(r"D:\a.exe", "", Some("NieR:Automata™  / Test...".into())), "NieRAutomata Test");
        assert_eq!(title(r"D:\a.exe", "", Some("???".into())), "a");
    }

    #[test]
    fn steam_files_are_read() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"4000\"\n\t\"name\"\t\t\"Garry's Mod\"\n\t\"installdir\"\t\t\"GarrysMod\"\n}";
        assert_eq!(steam_value(text, "name").as_deref(), Some("Garry's Mod"));
        assert_eq!(steam_value(text, "installdir").as_deref(), Some("GarrysMod"));
        assert_eq!(steam_value(text, "AppState"), None);
        assert_eq!(steam_value("\"", "name"), None);
    }
}
