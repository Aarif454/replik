//! The window: clips on one side, settings on the other. It is a process of its
//! own, so that it costs nothing while playing. It only talks to the recorder
//! through the settings file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_RESTORE, SetForegroundWindow, ShowWindow};

use crate::cloud::{self, Account, Friend};
use crate::cut::Progress;
use crate::editor::{Editor, Outcome};
use crate::library::{self, Favorites, Filter, Item, Search, Sort};
use crate::audio::Mic;
use crate::links::{self, Link, Order};
use crate::medal::{self, Shelf};
use crate::mic::Live;
use crate::news::{self, Note};
use crate::settings::{self, App, DISCORD_SIZES, GameChoice, QUALITIES, Settings};
use crate::{chime, install, recode, share, system, toast, voice};

const BACK: Color32 = Color32::from_rgb(0x13, 0x14, 0x16);
pub const CARD: Color32 = Color32::from_rgb(0x1C, 0x1E, 0x21);
pub const RAISED: Color32 = Color32::from_rgb(0x2A, 0x2D, 0x32);
const LINE: Color32 = Color32::from_rgb(0x26, 0x29, 0x2D);
pub const TEXT: Color32 = Color32::from_rgb(0xED, 0xEE, 0xEF);
pub const WEAK: Color32 = Color32::from_rgb(0x9C, 0xA1, 0xA8);
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0x6B, 0x4A);
pub const DANGER: Color32 = Color32::from_rgb(0xC2, 0x2F, 0x2F);
/// Text on the accent colour: white would be hard to read.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x2A, 0x0E, 0x06);

pub const PLAY: &str = "\u{E768}";
const CUT: &str = "\u{E8C6}";
const SHARE: &str = "\u{E72D}";
const FOLDER: &str = "\u{E838}";
const TRASH: &str = "\u{E74D}";
const DOWN: &str = "\u{E70D}";
const PENCIL: &str = "\u{E70F}";
const STAR: &str = "\u{E734}";
const STAR_FULL: &str = "\u{E735}";

/// Clips shown at first, and added by each click on the button below them.
const PAGE: usize = 60;
/// Pictures kept in memory: those on the screen and some around, not all.
const PICTURES: usize = 48;
const CONTROLS: f32 = 300.0;
const SWITCH: Vec2 = vec2(42.0, 24.0);
/// Under and over the level that opens the microphone.
const MUTED: Color32 = Color32::from_rgb(0xE5, 0xB4, 0x4B);
const HEARD: Color32 = Color32::from_rgb(0x4C, 0xB8, 0x6B);
/// How long the user talks to try the microphone.
const TRY: Duration = Duration::from_secs(5);

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn run() {
    if !system::alone("fenetre") {
        unsafe {
            if let Some(window) = system::open_window() {
                let _ = ShowWindow(window, SW_RESTORE);
                let _ = SetForegroundWindow(window);
            }
        }
        return;
    }
    // Test helper: draws a tab into a file, without showing up on the screen.
    let picture = std::env::var("REPLIK_IMAGE").ok();
    let size = std::env::var("REPLIK_TAILLE").ok().and_then(|t| {
        let (w, h) = t.split_once('x')?;
        Some(vec2(w.parse().ok()?, h.parse().ok()?))
    });
    let size = size.unwrap_or(vec2(980.0, 680.0));
    let icon = IconData { rgba: crate::logo::draw(64, true, true), width: 64, height: 64 };
    let mut viewport = ViewportBuilder::default()
        .with_title("Replik")
        .with_inner_size(size)
        .with_min_inner_size([640.0, 460.0])
        .with_icon(icon);
    if picture.is_some() {
        viewport = viewport.with_position([-4000.0, 100.0]).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions { viewport, centered: picture.is_none(), ..Default::default() };
    let result = eframe::run_native("Replik", options, Box::new(|cc| Ok(Box::new(Window::new(&cc.egui_ctx, picture)))));
    if let Err(e) = result {
        crate::log!("fenetre impossible : {e}");
    }
}

fn written(path: &Path) -> Option<std::time::SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

fn dress(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let base = fonts.families[&FontFamily::Proportional].clone();
    let mut add = |family: FontFamily, files: &[&str]| {
        let mut names = base.clone();
        for file in files {
            if let Ok(data) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
                fonts.font_data.insert(file.to_string(), FontData::from_owned(data).into());
                names.insert(0, file.to_string());
                break;
            }
        }
        fonts.families.insert(family, names);
    };
    add(FontFamily::Proportional, &["segoeui.ttf"]);
    add(FontFamily::Name("semibold".into()), &["seguisb.ttf", "segoeuib.ttf"]);
    // Windows 11, then Windows 10: same drawings at the same places.
    add(FontFamily::Name("icons".into()), &["SegoeIcons.ttf", "segmdl2.ttf"]);
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        let size = |n| FontId::new(n, FontFamily::Proportional);
        style.text_styles.insert(TextStyle::Body, size(14.5));
        style.text_styles.insert(TextStyle::Button, size(14.5));
        style.text_styles.insert(TextStyle::Small, size(12.5));
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 7.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.slider_rail_height = 5.0;
        let v = &mut style.visuals;
        v.panel_fill = BACK;
        v.window_fill = CARD;
        v.extreme_bg_color = RAISED;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT;
        v.slider_trailing_fill = true;
        v.handle_shape = style::HandleShape::Circle;
        let w = &mut v.widgets;
        for (state, fill) in [
            (&mut w.inactive, RAISED),
            (&mut w.hovered, Color32::from_rgb(0x35, 0x39, 0x3F)),
            (&mut w.active, Color32::from_rgb(0x3D, 0x41, 0x48)),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.0, TEXT);
            state.corner_radius = CornerRadius::same(7);
            state.expansion = 0.0;
        }
        // The keyboard user sees where they are.
        w.active.bg_stroke = Stroke::new(1.5, ACCENT);
    });
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Clips,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Discord,
    Link,
}

enum Shared {
    File(PathBuf),
    Link(Link),
}

/// A clip being prepared for someone else.
struct Sharing {
    clip: PathBuf,
    way: Way,
    progress: Arc<Progress>,
    done: Receiver<std::io::Result<Shared>>,
}

impl Sharing {
    /// `name`: the file that the clip is named after.
    fn start(ctx: &Context, clip: PathBuf, name: PathBuf, way: Way, s: &Settings) -> Self {
        let progress = Arc::new(Progress::default());
        let (send, done) = channel();
        let (from, shared, ctx, code) = (clip.clone(), progress.clone(), ctx.clone(), s.code.clone());
        let limit = s.discord as u64 * 1_000_000;
        std::thread::spawn(move || {
            let result = match way {
                Way::Discord => light_copy(&from, &name, limit, &shared).map(Shared::File),
                Way::Link => cloud::send(&from, &name, &code, &shared).map(Shared::Link),
            };
            let _ = send.send(result);
            ctx.request_repaint();
        });
        Self { clip, way, progress, done }
    }
}

fn light_copy(from: &Path, name: &Path, limit: u64, progress: &Arc<Progress>) -> std::io::Result<PathBuf> {
    let folder = system::data_folder().join("discord");
    // The last copy has been pasted by now.
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder)?;
    let to = folder.join(name.file_name().unwrap_or_default());
    share::lighten(from, &to, limit, recode::recode, recode::resound, progress).map(|_| to)
}

/// The videos found in the folder of Medal.
struct Found {
    folder: PathBuf,
    count: usize,
    /// Those that are not in the folder of Replik yet, and their size.
    left: usize,
    bytes: u64,
}

impl Found {
    fn look(shown: PathBuf) -> Option<Self> {
        let folder = if shown.as_os_str().is_empty() { medal::find()? } else { shown };
        let shelf = Shelf::new(folder);
        let videos = medal::videos(&shelf.folder);
        let left: Vec<_> = videos.iter().filter(|v| !shelf.copied(&v.0.path())).collect();
        let bytes = left.iter().filter_map(|v| v.0.metadata().ok()).map(|m| m.len()).sum();
        Some(Self { count: videos.len(), left: left.len(), bytes, folder: shelf.folder })
    }
}

/// On the same disk, the copies take no room.
fn same_disk(a: &Path, b: &Path) -> bool {
    let disk = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
    disk(a) == disk(b)
}

/// The clips of Medal on their way to the folder of Replik.
struct Copying {
    done: usize,
    total: usize,
    stop: Arc<AtomicBool>,
}

/// The clip of a friend on its way.
struct Fetching {
    progress: Arc<Progress>,
    done: Receiver<std::io::Result<PathBuf>>,
}

impl Fetching {
    fn start(ctx: &Context, id: String, folder: PathBuf) -> Self {
        let progress = Arc::new(Progress::default());
        let (send, done) = channel();
        let (shared, ctx) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(cloud::fetch(&id, &folder, &shared));
            ctx.request_repaint();
        });
        Self { progress, done }
    }
}

/// What the service says about the code. On error: the reason, and whether the
/// code itself is refused.
type Status = Result<(Account, Vec<Friend>), (String, bool)>;

enum News {
    Clips(Vec<Item>),
    Picture(PathBuf, Option<ColorImage>),
    Folder(PathBuf),
    Medal(Option<Found>),
    /// Already loved in Medal.
    Stars(Vec<PathBuf>),
    /// A clip of Medal, and its copy.
    Copied(PathBuf, PathBuf),
    /// The copy is over, and how it went.
    CopyEnded(String),
    /// The user chose another sound: its name, or what went wrong.
    Chime(Result<String, String>),
    /// Whether the code was just given, and what the service says about it.
    Account(bool, Status),
    /// What became of the clips to take offline, and what to say if all went well.
    Withdrawn(Option<&'static str>, Result<(), String>),
    /// Something to tell the user.
    Words(String),
}

/// The user tries the microphone.
enum Trial {
    Talking(Instant),
    /// Hears it back, until then.
    Hearing(Instant),
}

struct Window {
    tab: Tab,
    /// Listens to the microphone, only for the settings.
    live: Option<Live>,
    /// The microphone it was asked for.
    live_mic: String,
    /// What the gauge shows, in decibels above -100.
    level: f32,
    trial: Option<Trial>,
    /// What is new in this version, until the user has read it.
    notes: Option<&'static [Note]>,
    settings: Settings,
    saved: Settings,
    autostart: bool,
    logo: TextureHandle,
    clips: Option<Vec<Item>>,
    pictures: Pictures,
    limit: usize,
    filter: Filter,
    /// The clips are shown the other way round.
    reverse: bool,
    search: String,
    favorites: Favorites,
    /// The clips of Medal, once looked for.
    medal: Option<Option<Found>>,
    copying: Option<Copying>,
    /// The microphone that Windows prefers, and all of them.
    mics: (Option<Mic>, Vec<Mic>),
    /// Shows nothing else than them.
    only_favorites: bool,
    /// The clip being given a title, and what is typed.
    naming: Option<(PathBuf, String)>,
    news: Receiver<News>,
    tell: Sender<News>,
    look: Sender<Look>,
    status: Option<(String, String)>,
    /// Programs that could be added to the clips.
    heard: Vec<String>,
    /// Programs with a window, which could be games.
    open: Vec<String>,
    checked: Instant,
    /// Waiting for a key, once every key has been released.
    asking: Option<bool>,
    editor: Option<Editor>,
    sharing: Option<Sharing>,
    fetching: Option<Fetching>,
    /// Clips to fetch next.
    queue: Vec<String>,
    links: Vec<Link>,
    account: Option<Status>,
    /// When to try again to take some clips offline.
    retry: Instant,
    /// Waiting for the account.
    asked: bool,
    /// What is being typed.
    typed_code: String,
    typed_name: String,
    /// The clip about to be deleted, until the user confirms.
    doomed: Option<PathBuf>,
    /// Short message at the bottom, and when it appeared.
    notice: Option<(String, Instant)>,
    picture: Option<String>,
    frames: u32,
    /// This program on the disk: an update changes it.
    exe: (PathBuf, Option<std::time::SystemTime>),
}

/// What the window asks to the thread that lists the clips.
enum Look {
    /// Into this folder from now on, or again, and into the one of Medal.
    Folder(PathBuf, PathBuf),
    /// At the picture of this clip.
    Picture(PathBuf),
}

/// The pictures of the clips on the screen, and when they were last seen there.
#[derive(Default)]
struct Pictures {
    /// `None` until it is read, or if there is none.
    known: HashMap<PathBuf, (Option<TextureHandle>, u64)>,
}

impl Pictures {
    fn show(&mut self, path: &Path, frame: u64, look: &Sender<Look>) -> Option<&TextureHandle> {
        if !self.known.contains_key(path) {
            let _ = look.send(Look::Picture(path.into()));
            self.known.insert(path.into(), (None, frame));
        }
        let (picture, seen) = self.known.get_mut(path)?;
        *seen = frame;
        picture.as_ref()
    }

    /// Forgets the ones that left the screen first, once there are too many.
    fn trim(&mut self, frame: u64) {
        if self.known.len() > PICTURES {
            let mut ages: Vec<u64> = self.known.values().map(|(_, seen)| *seen).collect();
            ages.sort_unstable();
            let oldest = ages[ages.len() - PICTURES];
            self.known.retain(|_, (_, seen)| *seen >= oldest || *seen == frame);
        }
    }
}

/// Lists the clips and reads their pictures away from the window.
fn librarian(ctx: Context, tell: Sender<News>, asked: Receiver<Look>, mut folder: PathBuf, medal: PathBuf) {
    unsafe {
        use windows::Win32::System::Com::*;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let shelf = |folder: PathBuf| (!folder.as_os_str().is_empty()).then(|| Shelf::new(folder));
    let mut medal = shelf(medal);
    let mut known: Option<Vec<Item>> = None;
    let mut pictures = Vec::new();
    loop {
        if let Some(medal) = &mut medal {
            medal.refresh();
        }
        let clips = library::scan(&folder, medal.as_ref(), known.as_deref().unwrap_or_default(), system::local_time);
        if known.as_ref() != Some(&clips) {
            if tell.send(News::Clips(clips.clone())).is_err() {
                return;
            }
            ctx.request_repaint();
            known = Some(clips);
        }
        let next = Instant::now() + Duration::from_secs(2);
        loop {
            // The last one asked is the most likely to still be on the screen.
            let wait = if pictures.is_empty() { next.saturating_duration_since(Instant::now()) } else { Duration::ZERO };
            match asked.recv_timeout(wait) {
                Ok(Look::Picture(path)) => {
                    pictures.push(path);
                    continue;
                }
                Ok(Look::Folder(new, other)) => {
                    folder = new;
                    if medal.as_ref().map_or(Path::new(""), |m| &m.folder) != other {
                        medal = shelf(other);
                    }
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return,
            }
            if let Some(path) = pictures.pop() {
                let image = system::thumbnail(&path, 400, 225).ok();
                let image = image.map(|(w, h, pixels)| ColorImage::from_rgba_unmultiplied([w, h], &pixels));
                let _ = tell.send(News::Picture(path, image));
                ctx.request_repaint();
            }
            if Instant::now() >= next {
                break;
            }
        }
    }
}

impl Window {
    fn new(ctx: &Context, picture: Option<String>) -> Self {
        dress(ctx);
        let settings = system::load_settings();
        let (tell, news) = channel();
        let (look, folders) = channel();
        let (context, sender, folder, medal) = (ctx.clone(), tell.clone(), settings.folder.clone(), settings.medal.clone());
        std::thread::spawn(move || librarian(context, sender, folders, folder, medal));
        let logo = ColorImage::from_rgba_unmultiplied([64, 64], &crate::logo::draw(64, true, false));
        let tab = if picture.as_ref().is_some_and(|p| p.contains("reglages")) { Tab::Settings } else { Tab::Clips };
        Self {
            tab,
            live: None,
            live_mic: settings.mic_device.clone(),
            level: 0.0,
            trial: None,
            notes: install::unread(),
            saved: settings.clone(),
            autostart: system::starts_with_windows(),
            logo: ctx.load_texture("logo", logo, TextureOptions::LINEAR),
            clips: None,
            pictures: Pictures::default(),
            limit: PAGE,
            filter: Filter::All,
            reverse: false,
            search: String::new(),
            favorites: Favorites::load(&settings.folder),
            medal: None,
            copying: None,
            mics: Default::default(),
            only_favorites: false,
            naming: None,
            news,
            tell,
            look,
            status: system::recorder_status(),
            heard: Vec::new(),
            open: Vec::new(),
            checked: Instant::now(),
            asking: None,
            editor: None,
            sharing: None,
            fetching: None,
            queue: Vec::new(),
            links: cloud::links(),
            account: None,
            retry: Instant::now(),
            asked: false,
            typed_code: String::new(),
            typed_name: String::new(),
            settings,
            doomed: None,
            notice: None,
            picture,
            frames: 0,
            exe: {
                let exe = std::env::current_exe().unwrap_or_default();
                let stamp = written(&exe);
                (exe, stamp)
            },
        }
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Clips(clips) => {
                    // A clip that was replaced needs its new picture.
                    let before = self.clips.take().unwrap_or_default();
                    let changed = |c: &Item| clips.iter().all(|n| n.path != c.path || n.modified != c.modified);
                    for clip in before.iter().filter(|c| changed(c)) {
                        self.pictures.known.remove(&clip.path);
                    }
                    let _ = self.favorites.settle();
                    if let Filter::Game(name) = &self.filter
                        && !library::games(&clips).iter().any(|(n, _)| library::same(n, name))
                    {
                        self.filter = Filter::All;
                    }
                    if self.picture.as_ref().is_some_and(|p| p.contains("couper")) && self.editor.is_none() {
                        self.editor = clips.first().and_then(|c| Editor::open(ctx, c.clone(), library::own_path(c, &self.settings.folder)).ok());
                    }
                    self.clips = Some(clips);
                }
                News::Picture(path, image) => {
                    if let Some((picture, _)) = self.pictures.known.get_mut(&path) {
                        *picture = image.map(|i| ctx.load_texture("clip", i, TextureOptions::LINEAR));
                    }
                }
                News::Folder(folder) => self.settings.folder = folder,
                News::Medal(found) => self.medal = Some(found),
                News::Stars(clips) => {
                    for clip in clips {
                        let _ = self.favorites.set(&clip, true);
                    }
                }
                News::Copied(from, to) => {
                    if let Some(copying) = &mut self.copying {
                        copying.done += 1;
                    }
                    self.links.iter_mut().filter(|l| l.clip == from).for_each(|l| l.clip = to.clone());
                    let _ = self.favorites.renamed(&from, &to).and(cloud::renamed(&from, &to));
                }
                News::CopyEnded(words) => {
                    self.copying = None;
                    self.notice = Some((words, Instant::now()));
                    self.look_again();
                    self.look_for_medal(ctx);
                }
                News::Chime(Ok(name)) => {
                    self.settings.chime_name = name;
                    chime::play(true, self.settings.chime_volume);
                }
                News::Chime(Err(e)) => self.notice = Some((format!("Son non changé : {e}"), Instant::now())),
                News::Words(words) => self.notice = Some((words, Instant::now())),
                News::Withdrawn(words, result) => {
                    let text = match (words, result) {
                        // A quiet new try.
                        (None, _) => continue,
                        (Some(words), Ok(())) => words.to_string(),
                        (Some(_), Err(e)) => format!("Lien pas encore retiré : {e}. Replik va réessayer"),
                    };
                    self.notice = Some((text, Instant::now()));
                }
                News::Account(new, account) => {
                    self.asked = false;
                    if new {
                        let text = match &account {
                            Ok(_) => "Partage par lien activé".into(),
                            Err((e, _)) => {
                                // Kept in the field, to try again.
                                self.typed_code = std::mem::take(&mut self.settings.code);
                                format!("Partage non activé : {e}")
                            }
                        };
                        self.notice = Some((text, Instant::now()));
                    }
                    self.account = if self.settings.code.is_empty() { None } else { Some(account) };
                }
            }
        }
        self.follow_sharing(ctx);
        self.follow_fetching(ctx);
        if self.checked.elapsed() >= Duration::from_secs(1) {
            self.checked = Instant::now();
            self.status = system::recorder_status();
            if self.tab == Tab::Settings {
                self.heard = crate::programs::heard();
                self.open = crate::game::open_programs();
                self.mics = crate::audio::microphones().unwrap_or_default();
            }
            self.follow_update(ctx);
            // The recorder, once updated, may leave them after this window opened.
            if self.notes.is_none() {
                self.notes = install::unread();
            }
            let now = cloud::now();
            self.links.retain(|l| l.expires > now);
            if Instant::now() >= self.retry && !self.settings.code.is_empty() {
                self.retry = Instant::now() + Duration::from_secs(300);
                if cloud::anything_leaving() {
                    self.try_withdrawals(ctx, None);
                }
            }
            if !self.saving() {
                for order in system::take_orders() {
                    self.obey(ctx, order);
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// Opens again in the version that was just installed, once nothing is going on.
    fn follow_update(&mut self, ctx: &Context) {
        let now = written(&self.exe.0);
        let typing = self.naming.is_some() || !self.typed_code.is_empty() || !self.typed_name.is_empty();
        let busy = typing || self.copying.is_some() || self.sharing.is_some() || self.fetching.is_some() || self.editor.is_some() || self.asked;
        if now.is_none() || now == self.exe.1 || busy || self.settings != self.saved {
            return;
        }
        self.exe.1 = now;
        if system::start_self(Some("--fenetre-suite")) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn follow_sharing(&mut self, ctx: &Context) {
        let Some(sharing) = &self.sharing else { return };
        ctx.request_repaint_after(Duration::from_millis(60));
        let Ok(result) = sharing.done.try_recv() else { return };
        let stopped = sharing.progress.stop.load(Relaxed);
        self.sharing = None;
        // A test must not touch what the user copied.
        let test = self.picture.is_some();
        let text = match result {
            Ok(Shared::Link(link)) if stopped => {
                // Too late to stop it: it is taken back instead.
                self.links.push(link.clone());
                self.withdraw(ctx, &link.clip, "Partage annulé");
                return;
            }
            _ if stopped => "Partage annulé".into(),
            Err(e) => format!("Partage impossible : {e}"),
            Ok(Shared::File(_)) if test => "Copié ! Colle-le dans Discord avec Ctrl+V".into(),
            Ok(Shared::File(file)) => match system::copy_file(&file) {
                Ok(()) => "Copié ! Colle-le dans Discord avec Ctrl+V".into(),
                Err(e) => format!("Copie impossible : {}", e.message()),
            },
            Ok(Shared::Link(link)) => {
                self.copy_link(ctx, &link);
                self.links = cloud::links();
                self.account = None;
                return;
            }
        };
        self.notice = Some((text, Instant::now()));
    }

    /// Takes offline the copy of a clip, if there is one.
    fn withdraw(&mut self, ctx: &Context, clip: &Path, done: &'static str) {
        let Some(at) = self.links.iter().position(|l| l.clip == clip) else { return };
        let link = self.links.remove(at);
        self.account = None;
        if let Err(e) = cloud::plan_withdrawal(&link) {
            self.notice = Some((format!("Lien non retiré : {e}"), Instant::now()));
            return;
        }
        self.try_withdrawals(ctx, Some(done));
    }

    fn try_withdrawals(&mut self, ctx: &Context, words: Option<&'static str>) {
        self.retry = Instant::now() + Duration::from_secs(300);
        self.ask(ctx, move |code| {
            News::Withdrawn(words, cloud::withdraw_planned(code).map_err(|e| e.to_string()))
        });
    }

    /// The preparation of this clip is useless from now on.
    fn stop_sharing(&mut self, clip: &Path) {
        if let Some(sharing) = self.sharing.as_ref().filter(|s| s.clip == clip) {
            sharing.progress.stop.store(true, Relaxed);
        }
    }

    fn copy_link(&mut self, ctx: &Context, link: &Link) {
        if self.picture.is_none() {
            ctx.copy_text(link.address());
        }
        let left = links::left(link.expires, cloud::now());
        self.notice = Some((format!("Lien copié ! Il marche {left}"), Instant::now()));
    }

    fn follow_fetching(&mut self, ctx: &Context) {
        if self.fetching.is_none()
            && let Some(id) = self.queue.pop()
        {
            self.fetching = Some(Fetching::start(ctx, id, self.settings.folder.clone()));
        }
        let Some(fetching) = &self.fetching else { return };
        ctx.request_repaint_after(Duration::from_millis(60));
        let Ok(result) = fetching.done.try_recv() else { return };
        let stopped = fetching.progress.stop.load(Relaxed);
        self.fetching = None;
        let text = match result {
            _ if stopped => "Réception annulée".into(),
            Err(e) => format!("Clip non reçu : {e}"),
            Ok(_) => "Clip reçu, il est rangé avec les tiens".to_string(),
        };
        self.notice = Some((text, Instant::now()));
        self.look_again();
    }

    /// Lists the clips right now.
    fn look_again(&self) {
        let _ = self.look.send(Look::Folder(self.settings.folder.clone(), self.settings.medal.clone()));
    }

    fn look_for_medal(&self, ctx: &Context) {
        let (tell, ctx, shown) = (self.tell.clone(), ctx.clone(), self.settings.medal.clone());
        std::thread::spawn(move || {
            let _ = tell.send(News::Medal(Found::look(shown)));
            ctx.request_repaint();
        });
    }

    /// Shows the clips of Medal among the others, with their stars.
    fn show_medal(&mut self, ctx: &Context, folder: PathBuf) {
        self.settings.medal = folder.clone();
        let (tell, ctx) = (self.tell.clone(), ctx.clone());
        std::thread::spawn(move || {
            let shelf = Shelf::new(folder);
            let clips = medal::videos(&shelf.folder).into_iter().map(|v| v.0.path());
            let _ = tell.send(News::Stars(clips.filter(|c| !shelf.copied(c) && shelf.about(c).favorite).collect()));
            ctx.request_repaint();
        });
        self.notice = Some(("Tes clips Medal sont maintenant avec les autres".into(), Instant::now()));
    }

    /// Puts all the clips of Medal in the folder of Replik.
    fn copy_medal(&mut self, ctx: &Context, bytes: u64) {
        const SPARE: u64 = 5_000_000_000;
        let folder = self.settings.folder.clone();
        let clips: Vec<Item> = self.clips.iter().flatten().filter(|c| c.medal).cloned().collect();
        let room = system::free_space(&folder).unwrap_or(u64::MAX);
        if !same_disk(&folder, &self.settings.medal) && room < bytes + SPARE {
            let words = format!("Pas assez de place : il faut {}, il reste {}", library::size(bytes + SPARE), library::size(room));
            self.notice = Some((words, Instant::now()));
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.copying = Some(Copying { done: 0, total: clips.len(), stop: stop.clone() });
        let (tell, ctx) = (self.tell.clone(), ctx.clone());
        std::thread::spawn(move || {
            let (mut done, mut problem) = (0, None);
            for clip in &clips {
                if stop.load(Relaxed) {
                    break;
                }
                match medal::copy(&clip.path, &library::own_path(clip, &folder)) {
                    Ok(to) => {
                        done += 1;
                        let _ = tell.send(News::Copied(clip.path.clone(), to));
                    }
                    Err(e) => problem = Some(e),
                }
                ctx.request_repaint();
            }
            let words = match problem {
                Some(e) => format!("{done} clips copiés sur {}. Un problème : {e}", clips.len()),
                None if done < clips.len() => format!("Copie arrêtée : {done} clips copiés sur {}", clips.len()),
                None => format!("{done} clips Medal copiés dans Replik"),
            };
            let _ = tell.send(News::CopyEnded(words));
            ctx.request_repaint();
        });
    }

    fn obey(&mut self, ctx: &Context, order: Order) {
        match order {
            Order::Clip(id) => {
                (self.tab, self.editor) = (Tab::Clips, None);
                self.queue.push(id);
            }
            Order::Invitation(code) => {
                (self.tab, self.editor) = (Tab::Settings, None);
                if self.settings.code == code {
                    self.notice = Some(("Le partage est déjà activé".into(), Instant::now()));
                } else if !self.settings.code.is_empty() {
                    // A link in a web page must not cost the user their own code.
                    let text = "Le partage est déjà activé avec un autre code, qui est gardé";
                    self.notice = Some((text.into(), Instant::now()));
                } else {
                    self.settings.code = code;
                    self.ask_account(ctx, true);
                }
            }
        }
    }

    /// A clip is being cut: leaving the editor now would lose track of it.
    fn saving(&self) -> bool {
        self.editor.as_ref().is_some_and(Editor::saving)
    }

    /// Asks something to the service without freezing the window.
    fn ask(&self, ctx: &Context, question: impl FnOnce(&str) -> News + Send + 'static) {
        let (tell, ctx, code) = (self.tell.clone(), ctx.clone(), self.settings.code.clone());
        std::thread::spawn(move || {
            let _ = tell.send(question(&code));
            ctx.request_repaint();
        });
    }

    fn ask_account(&mut self, ctx: &Context, new: bool) {
        self.asked = true;
        self.ask(ctx, move |code| {
            let account = cloud::account(code).and_then(|a| {
                let friends = if a.admin { cloud::friends(code)? } else { Vec::new() };
                Ok((a, friends))
            });
            News::Account(new, account.map_err(|e| (e.to_string(), e.kind() == std::io::ErrorKind::PermissionDenied)))
        });
    }

    /// Writes the settings once the mouse lets go of the slider.
    fn save(&mut self, ctx: &Context) {
        if self.settings == self.saved || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        if self.settings.folder != self.saved.folder {
            self.clips = None;
            self.naming = None;
            self.favorites = Favorites::load(&self.settings.folder);
            self.filter = Filter::All;
            self.look_again();
        } else if self.settings.medal != self.saved.medal {
            self.look_again();
        }
        if let Err(e) = self.settings.save(&system::settings_path()) {
            self.notice = Some((format!("Réglages non enregistrés : {e}"), Instant::now()));
        }
        // The slider has just been released: lets the user hear the result.
        if self.settings.chime_volume != self.saved.chime_volume && self.picture.is_none() {
            chime::play(!self.settings.chime_name.is_empty(), self.settings.chime_volume);
        }
        self.saved = self.settings.clone();
    }

    /// Gives a title to a clip, or takes it back when it is empty.
    fn rename(&mut self, clip: &Path, title: &str) {
        let Some(item) = self.clips.iter_mut().flatten().find(|c| c.path == clip) else { return };
        if item.medal {
            // The file keeps its name, or Medal would lose it.
            match medal::set_title(clip, title) {
                Ok(()) => item.renamed(clip.into(), title.trim()),
                Err(e) => self.notice = Some((format!("Titre non enregistré : {e}"), Instant::now())),
            }
            return;
        }
        let to = library::titled(item, title);
        if to == clip {
            return;
        }
        if self.sharing.as_ref().is_some_and(|s| s.clip == clip) {
            self.notice = Some(("Attends la fin du partage pour renommer ce clip".into(), Instant::now()));
            return;
        }
        // The same name in other letters is the same file for Windows.
        let same = to.to_string_lossy().to_lowercase() == clip.to_string_lossy().to_lowercase();
        let to = if same { to } else { library::free_name(&to) };
        if std::fs::rename(clip, &to).is_err() {
            self.notice = Some(("Ce clip n'a pas pu être renommé. Il est peut-être ouvert ailleurs.".into(), Instant::now()));
            return;
        }
        item.renamed(to.clone(), title.trim());
        self.links.iter_mut().filter(|l| l.clip == clip).for_each(|l| l.clip = to.clone());
        if let Some(picture) = self.pictures.known.remove(clip) {
            self.pictures.known.insert(to.clone(), picture);
        }
        if let Err(e) = self.favorites.renamed(clip, &to).and(cloud::renamed(clip, &to)) {
            self.notice = Some((format!("Clip renommé, mais pas partout : {e}"), Instant::now()));
        }
    }

    /// Opens the microphone only while the gauge or a try needs it.
    fn follow_mic(&mut self, ctx: &Context) {
        let page = self.tab == Tab::Settings && self.settings.mic && self.picture.is_none();
        // Never behind a game.
        let gauge = page && self.settings.mic_gate && ctx.input(|i| i.focused);
        if !page && matches!(self.trial, Some(Trial::Talking(_))) {
            self.trial = None;
        }
        let ended = match self.trial {
            Some(Trial::Talking(since)) => since.elapsed() >= TRY,
            Some(Trial::Hearing(until)) => Instant::now() >= until,
            None => false,
        };
        if ended {
            self.next_step();
        }
        // Another microphone was just chosen.
        if self.live_mic != self.settings.mic_device {
            (self.live, self.trial) = (None, None);
            self.live_mic.clone_from(&self.settings.mic_device);
        }
        if !gauge && !matches!(self.trial, Some(Trial::Talking(_))) {
            self.live = None;
            self.level = 0.0;
        } else if self.live.is_none() {
            self.live = Some(Live::start(&self.settings.mic_device));
            self.live_mic.clone_from(&self.settings.mic_device);
        }
        if let Some(live) = &self.live {
            // Goes up at once and comes down slowly, to be read.
            let fall = 45.0 * ctx.input(|i| i.stable_dt).min(0.1);
            self.level = live.level().max(self.level - fall);
        }
        if self.live.is_some() || self.trial.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        if self.picture.is_some() {
            self.level = 58.0;
        }
    }

    /// Talks, then hears it back, then nothing.
    fn next_step(&mut self) {
        self.trial = match self.trial.take() {
            None => {
                let live = self.live.get_or_insert_with(|| Live::start(&self.settings.mic_device));
                live.record();
                Some(Trial::Talking(Instant::now()))
            }
            Some(Trial::Talking(_)) => {
                let tape = self.live.as_ref().map(Live::tape).unwrap_or_default();
                let volume = self.settings.mic_volume as f32 / 100.0;
                let samples = voice::kept(&tape, volume, self.settings.voice());
                let silent = |s: &[i16]| s.iter().all(|s| *s == 0);
                let problem = match () {
                    _ if silent(&tape) => Some("Aucun son reçu : ton micro est peut-être coupé ou débranché"),
                    _ if silent(&samples) => Some("Ta voix n'a pas atteint le vert : mets le curseur plus à gauche"),
                    _ => None,
                };
                if let Some(problem) = problem {
                    self.notice = Some((problem.into(), Instant::now()));
                    None
                } else {
                    let sound = chime::Sound { rate: crate::clip::AUDIO_RATE, channels: 2, samples };
                    let length = Duration::from_secs_f32(sound.samples.len() as f32 / 2.0 / sound.rate as f32);
                    std::thread::spawn(move || sound.play());
                    Some(Trial::Hearing(Instant::now() + length))
                }
            }
            Some(Trial::Hearing(until)) => {
                if Instant::now() < until {
                    chime::hush();
                }
                None
            }
        };
    }

    /// What this version brings, over the rest of the window.
    fn tell_news(&mut self, ctx: &Context) {
        let Some(notes) = self.notes else { return };
        let frame = Frame::new().fill(CARD).corner_radius(14).inner_margin(Margin::same(26));
        let answer = Modal::new(Id::unique("nouveautes")).frame(frame).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new("Quoi de neuf ?").font(semibold(21.0)));
            ui.add_space(4.0);
            let room = (ctx.content_rect().height() - 220.0).max(120.0);
            ScrollArea::vertical().max_height(room).show(ui, |ui| {
                for (version, lines) in notes {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("Version {version}")).font(semibold(13.0)).color(ACCENT));
                    for line in *lines {
                        ui.horizontal_top(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(6.0, 20.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 2.5, WEAK);
                            ui.add(Label::new(*line).wrap());
                        });
                    }
                }
            });
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| primary(ui, "C'est noté").clicked()).inner
        });
        if answer.inner || answer.should_close() {
            self.notes = None;
            install::all_read();
        }
    }

    fn listen_for_key(&mut self, ctx: &Context) {
        let Some(ready) = self.asking else { return };
        ctx.request_repaint_after(Duration::from_millis(15));
        let down = |key: u16| unsafe { GetAsyncKeyState(key as i32) as u16 & 0x8000 != 0 };
        // Neither the mouse, nor the keys that go with another one.
        let usable = |k: &u16| !matches!(k, 0x10..=0x12 | 0x5B..=0x5D | 0xA0..=0xA5);
        let pressed = (0x08..=0xFE).filter(usable).find(|&k| down(k));
        match pressed {
            None => self.asking = Some(true),
            Some(_) if !ready => {}
            Some(key) => {
                const ESCAPE: u16 = 0x1B;
                if key != ESCAPE && ctx.input(|i| i.focused) {
                    self.settings.key = key;
                }
                self.asking = None;
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.add(Image::new(&self.logo).fit_to_exact_size(vec2(26.0, 26.0)));
            ui.label(RichText::new("Replik").font(semibold(18.0)));
            ui.add_space(18.0);
            for (tab, name) in [(Tab::Clips, "Clips"), (Tab::Settings, "Réglages")] {
                let color = if self.tab == tab { TEXT } else { WEAK };
                let galley = ui.painter().layout_no_wrap(name.into(), semibold(14.5), color);
                let (area, answer) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, ui.available_height()), Sense::click());
                answer.widget_info(|| WidgetInfo::selected(Role::Button, true, self.tab == tab, name));
                let color = if answer.hovered() || answer.has_focus() { TEXT } else { color };
                ui.painter().galley_with_override_text_color(area.center() - galley.size() / 2.0, galley, color);
                if self.tab == tab {
                    let line = Rect::from_min_max(pos2(area.left() + 10.0, area.bottom() - 2.0), pos2(area.right() - 10.0, area.bottom()));
                    ui.painter().rect_filled(line, 1.0, ACCENT);
                }
                if answer.on_hover_cursor(CursorIcon::PointingHand).clicked() && !self.saving() {
                    self.tab = tab;
                    self.editor = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (color, text) = match self.status.as_ref().map(|(title, _)| title.as_str()) {
                    None => (Color32::from_rgb(0xE5, 0xB4, 0x4B), "Replik est arrêté".to_string()),
                    Some("") => (WEAK, "En attente d'un jeu".to_string()),
                    Some(game) => (ACCENT, format!("Enregistre {game}")),
                };
                if self.status.is_none() && primary(ui, "Démarrer").clicked() {
                    system::start_self(Some("--discret"));
                }
                ui.label(RichText::new(text).color(if self.status.is_none() { TEXT } else { WEAK }));
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                if self.tab == Tab::Clips && self.editor.is_none() {
                    ui.add_space(12.0);
                    let help = "Copie le lien du clip d'un ami, puis clique ici";
                    if ui.button("Coller un lien").on_hover_text(help).clicked() {
                        match system::copied_text().as_deref().and_then(links::order) {
                            Some(order) => self.obey(&ui.ctx().clone(), order),
                            None => self.notice = Some(("Copie d'abord le lien d'un clip Replik".into(), Instant::now())),
                        }
                    }
                }
            });
        });
    }

    fn clips(&mut self, ui: &mut Ui) {
        let pasted = ui.input(|i| i.events.iter().find_map(|e| if let Event::Paste(t) = e { Some(t.clone()) } else { None }));
        let Some(clips) = &self.clips else { return };
        if let Some(Order::Clip(id)) = pasted.as_deref().and_then(links::order) {
            self.queue.push(id);
            // Pasted in the search field too.
            self.search.clear();
        }
        if clips.is_empty() {
            let key = system::key_name(self.settings.key);
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.label(RichText::new("Pas encore de clip").font(semibold(20.0)));
                let length = settings::duration(self.settings.seconds);
                ui.label(RichText::new(format!("En jeu, appuie sur {key} : Replik garde les {length} qui viennent de passer.")).color(WEAK));
            });
            return;
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.doomed = None;
        }
        let mut answer = None;
        let today = system::today();
        ScrollArea::vertical().auto_shrink(false).content_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
            const GAP: f32 = 18.0;
            let width = ui.available_width();
            let columns = ((width + GAP) / (260.0 + GAP)).floor().max(1.0);
            let card = ((width + GAP) / columns - GAP).floor();
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            let frame = ui.ctx().cumulative_frame_nr();
            let choices = Choices {
                sort: &mut self.settings.sort,
                filter: &mut self.filter,
                favorites: &mut self.only_favorites,
                reverse: &mut self.reverse,
                search: &mut self.search,
            };
            if filters(ui, clips, choices) {
                self.limit = PAGE;
            }
            let search = Search::new(&self.search);
            let keep = |c: &Item| self.filter.keeps(c) && (!self.only_favorites || self.favorites.has(&c.path)) && search.finds(c);
            let groups = library::arrange(clips, keep, self.settings.sort, self.reverse, today);
            if groups.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(120.0);
                    let (text, help) = match self.search.trim().is_empty() {
                        true => ("Aucun favori ici", "Clique sur l'étoile d'un clip pour le retrouver ici."),
                        false => ("Aucun clip trouvé", "Essaie un titre, un jeu ou une date."),
                    };
                    ui.label(RichText::new(text).font(semibold(20.0)));
                    ui.label(RichText::new(help).color(WEAK));
                });
            }
            let total: usize = groups.iter().map(|(_, g)| g.len()).sum();
            let mut left = self.limit;
            for (name, group) in &groups {
                if left == 0 {
                    break;
                }
                heading(ui, name, group.len());
                let shown = &group[..group.len().min(left)];
                left -= shown.len();
                for row in shown.chunks(columns as usize) {
                    ui.horizontal_top(|ui| {
                        for clip in row.iter().map(|i| &clips[*i]) {
                            let sharing = self.sharing.as_ref().filter(|s| s.clip == clip.path);
                            let state = State {
                                doomed: self.doomed.as_ref() == Some(&clip.path),
                                sharing: sharing.map(|s| (s.way, s.progress.done.load(Relaxed))),
                                link: self.links.iter().find(|l| l.clip == clip.path),
                                discord: self.settings.discord,
                                favorite: self.favorites.has(&clip.path),
                            };
                            let naming = self.naming.as_mut().filter(|(path, _)| *path == clip.path).map(|(_, text)| text);
                            let place = Rect::from_min_size(ui.cursor().min, vec2(card, card));
                            let near = ui.is_rect_visible(place.expand(120.0));
                            let picture = if near { self.pictures.show(&clip.path, frame, &self.look) } else { None };
                            let asked = show_clip(ui, clip, picture, card, today, &state, naming);
                            if let Some(asked) = asked {
                                answer = Some((asked, clip.path.clone()));
                            }
                        }
                    });
                }
            }
            self.pictures.trim(frame);
            if total > self.limit {
                ui.vertical_centered(|ui| {
                    if ui.button("Afficher plus de clips").clicked() {
                        self.limit += PAGE;
                    }
                });
            }
        });
        match answer {
            Some((Answer::Play, path)) => {
                let clip = self.clips.iter().flatten().find(|c| c.path == path);
                system::play(&path, &clip.map_or(path.clone(), |c| library::own_path(c, &self.settings.folder)));
            }
            Some((Answer::Cut, path)) => {
                let clip = self.clips.iter().flatten().find(|c| c.path == path).cloned();
                match clip.map(|c| (library::own_path(&c, &self.settings.folder), c)).map(|(own, c)| Editor::open(ui.ctx(), c, own)) {
                    Some(Ok(editor)) => self.editor = Some(editor),
                    Some(Err(e)) => self.notice = Some((e, Instant::now())),
                    None => {}
                }
            }
            Some((Answer::CopyLink, path)) => {
                if let Some(link) = self.links.iter().find(|l| l.clip == path).cloned() {
                    self.copy_link(ui.ctx(), &link);
                }
            }
            Some((Answer::Withdraw, path)) => self.withdraw(ui.ctx(), &path, "Lien retiré, le clip n'est plus en ligne"),
            Some((Answer::Share(Way::Link), _)) if self.settings.code.is_empty() => {
                self.notice = Some(("Il te faut une invitation pour créer des liens : voir Réglages, Partage".into(), Instant::now()));
            }
            Some((Answer::Share(way), path)) => {
                if self.sharing.is_some() {
                    self.notice = Some(("Un autre clip est déjà en préparation".into(), Instant::now()));
                } else {
                    let clip = self.clips.iter().flatten().find(|c| c.path == path);
                    let name = clip.map_or(path.clone(), |c| library::own_path(c, &self.settings.folder));
                    self.sharing = Some(Sharing::start(ui.ctx(), path, name, way, &self.settings));
                }
            }
            Some((Answer::StopSharing, _)) => {
                self.sharing.iter().for_each(|s| s.progress.stop.store(true, Relaxed));
            }
            Some((Answer::Star, path)) => {
                let on = !self.favorites.has(&path);
                if let Err(e) = self.favorites.set(&path, on) {
                    self.notice = Some((format!("Favori non enregistré : {e}"), Instant::now()));
                }
            }
            Some((Answer::Name, path)) => {
                let title = self.clips.iter().flatten().find(|c| c.path == path).map(|c| c.title.clone());
                self.naming = Some((path, title.unwrap_or_default()));
            }
            Some((Answer::Named(keep), path)) => {
                if let Some((_, title)) = self.naming.take().filter(|_| keep) {
                    self.rename(&path, &title);
                }
            }
            Some((Answer::Ask, path)) => self.doomed = Some(path),
            Some((Answer::Keep, _)) => self.doomed = None,
            Some((Answer::Delete, path)) => {
                self.doomed = None;
                let text = match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.clips.as_mut().unwrap().retain(|c| c.path != path);
                        self.stop_sharing(&path);
                        let _ = self.favorites.set(&path, false);
                        self.withdraw(ui.ctx(), &path, "Clip supprimé, et son lien retiré");
                        "Clip supprimé"
                    }
                    Err(_) => "Ce clip n'a pas pu être supprimé. Il est peut-être ouvert ailleurs.",
                };
                self.notice = Some((text.into(), Instant::now()));
            }
            None => {}
        }
    }

    fn options(&mut self, ui: &mut Ui) {
        if self.account.is_none() && !self.settings.code.is_empty() && !self.asked {
            self.asked = true;
            self.ask_account(ui.ctx(), false);
        }
        if self.medal.is_none() {
            // Until the answer comes.
            self.medal = Some(None);
            self.look_for_medal(ui.ctx());
        }
        let mut medal_wish = None;
        ScrollArea::vertical().auto_shrink(false).content_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
            let width = ui.available_width().min(700.0);
            ui.vertical_centered(|ui| ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                let (mut wish, mut step, mut read) = (None, false, false);
                let s = &mut self.settings;
                section(ui, "Clip", |ui| {
                    let help = format!("Environ {} Mo par clip", s.clip_megabytes());
                    row(ui, "Durée", &help, |ui| {
                        let mut steps = s.seconds / 15;
                        slider(ui, &mut steps, 1..=20, "Durée", |n| settings::duration(n * 15));
                        if steps != s.seconds / 15 {
                            s.seconds = steps * 15;
                        }
                    });
                    row(ui, "Touche", "Le jeu la reçoit aussi", |ui| {
                        let text = if self.asking.is_some() { "Appuie sur une touche…".into() } else { system::key_name(s.key) };
                        let mut button = Button::new(RichText::new(text)).min_size(vec2(110.0, 32.0));
                        if self.asking.is_some() {
                            button = button.stroke(Stroke::new(1.5, ACCENT));
                        }
                        if ui.add(button).on_hover_text("Cliquer pour changer, Échap pour annuler").clicked() {
                            self.asking = Some(false);
                        }
                    });
                    let folder = s.folder.display().to_string();
                    row(ui, "Dossier", &folder, |ui| {
                        if ui.button("Changer").clicked() {
                            let (tell, ctx, current) = (self.tell.clone(), ui.ctx().clone(), s.folder.clone());
                            std::thread::spawn(move || {
                                if let Some(folder) = system::pick_folder(&current) {
                                    let _ = tell.send(News::Folder(folder));
                                    ctx.request_repaint();
                                }
                            });
                        }
                        if ui.button("Ouvrir").clicked() {
                            let _ = std::fs::create_dir_all(&s.folder);
                            system::open(&s.folder);
                        }
                    });
                });
                if let Some(Some(found)) = &self.medal {
                    section(ui, "Clips Medal", |ui| medal_wish = medal_rows(ui, found, s, &self.copying));
                }
                section(ui, "Jeux", |ui| {
                    let mut removed = None;
                    for (i, game) in s.games.iter().enumerate() {
                        let help = if game.on { "Toujours enregistré" } else { "Jamais enregistré" };
                        row(ui, &title(&game.name), help, |ui| {
                            if ui.button("Retirer").clicked() {
                                removed = Some(i);
                            }
                        });
                    }
                    if let Some(i) = removed {
                        s.games.remove(i);
                    }
                    let questions = [
                        ("Un jeu n'est pas détecté ?", "Lance-le, puis choisis-le ici", true),
                        ("Un programme est pris pour un jeu ?", "Choisis-le ici, il ne sera plus enregistré", false),
                    ];
                    for (question, help, on) in questions {
                        row(ui, question, help, |ui| {
                            ui.menu_button("Choisir", |ui| {
                                ui.set_min_width(180.0);
                                let known = |n: &str| s.games.iter().any(|g| g.name.eq_ignore_ascii_case(n));
                                let names: Vec<_> = self.open.iter().filter(|n| !known(n)).cloned().collect();
                                if names.is_empty() {
                                    ui.label(RichText::new("Aucun autre programme ouvert").color(WEAK));
                                }
                                for name in names {
                                    if ui.button(title(&name)).clicked() {
                                        s.games.push(GameChoice { name, on });
                                        ui.close();
                                    }
                                }
                            });
                        });
                    }
                });
                section(ui, "Son", |ui| {
                    row(ui, "Jeu", "", |ui| {
                        // Same column as the sliders below, which have a switch.
                        ui.add_space(SWITCH.x + ui.spacing().item_spacing.x);
                        volume(ui, &mut s.game_volume, "Volume du jeu");
                    });
                    row(ui, "Mon micro", "Ta voix", |ui| {
                        toggle(ui, &mut s.mic, "Mon micro");
                        if s.mic {
                            volume(ui, &mut s.mic_volume, "Volume du micro");
                        }
                    });
                    if s.mic {
                        mic_row(ui, s, &self.mics);
                        row(ui, "Enlever le bruit de fond", "Souffle, ventilateur, clavier…", |ui| {
                            toggle(ui, &mut s.mic_clean, "Enlever le bruit de fond");
                        });
                        let help = if s.mic_gate { "Règle-le pour que ta voix passe au vert" } else { "Il se rouvre dès que tu parles" };
                        row(ui, "Couper le micro quand je ne parle pas", help, |ui| {
                            toggle(ui, &mut s.mic_gate, "Couper le micro quand je ne parle pas");
                        });
                        if s.mic_gate {
                            gauge(ui, &mut s.mic_floor, self.level);
                        }
                        let (help, button) = match self.trial {
                            _ if self.live.as_ref().is_some_and(Live::broken) => ("Micro introuvable, ou bloqué par Windows".into(), "Tester"),
                            None => ("Parle 5 secondes, puis réécoute-toi".into(), "Tester"),
                            Some(Trial::Talking(since)) => {
                                let left = TRY.saturating_sub(since.elapsed()).as_secs_f32().ceil();
                                (format!("Parle, je t'écoute… {left} s"), "Réécouter")
                            }
                            Some(Trial::Hearing(_)) => ("Voilà ce que tes clips garderont".to_string(), "Arrêter"),
                        };
                        row(ui, "Tester mon micro", &help, |ui| step = ui.button(button).clicked());
                    }
                    let mut removed = None;
                    for (i, app) in s.apps.iter_mut().enumerate() {
                        let discord = app.name == settings::DISCORD;
                        let help = if discord { "Les voix de tes amis et les notifications" } else { "" };
                        row(ui, &title(&app.name), help, |ui| {
                            toggle(ui, &mut app.on, &app.name);
                            if app.on {
                                volume(ui, &mut app.volume, &format!("Volume de {}", app.name));
                            } else if !discord && ui.button("Retirer").clicked() {
                                removed = Some(i);
                            }
                        });
                    }
                    if let Some(i) = removed {
                        s.apps.remove(i);
                    }
                    row(ui, "Autre application", "Musique, navigateur… Lance-la d'abord pour la voir ici", |ui| {
                        ui.menu_button("Ajouter", |ui| {
                            ui.set_min_width(180.0);
                            let game = self.status.as_ref().map(|(_, program)| program.as_str()).unwrap_or_default();
                            let known = |n: &str| n.eq_ignore_ascii_case(game) || s.apps.iter().any(|a| a.name.eq_ignore_ascii_case(n));
                            let new: Vec<_> = self.heard.iter().filter(|n| !known(n)).cloned().collect();
                            if new.is_empty() {
                                ui.label(RichText::new("Aucune autre application n'a fait de son").color(WEAK));
                            }
                            for name in new {
                                if ui.button(title(&name)).clicked() {
                                    s.apps.push(App { name, on: true, volume: 100 });
                                    ui.close();
                                }
                            }
                        });
                    });
                });
                section(ui, "Quand un clip est prêt", |ui| {
                    row(ui, "Message à l'écran", "En haut à droite, il n'apparaît pas dans tes clips", |ui| {
                        toggle(ui, &mut s.toast, "Message à l'écran");
                        if s.toast && ui.button("Voir").clicked() {
                            let here = unsafe { GetForegroundWindow() };
                            toast::show("Clip enregistré", true, here.0 as isize);
                        }
                    });
                    row(ui, "Son de confirmation", "Il n'est pas ajouté à tes clips", |ui| {
                        toggle(ui, &mut s.chime, "Son de confirmation");
                        if s.chime {
                            slider(ui, &mut s.chime_volume, 0..=100, "Volume du son de confirmation", |n| format!("{n} %"));
                        }
                    });
                    if s.chime {
                        let ours = s.chime_name.is_empty();
                        let name = if ours { "Celui de Replik" } else { &s.chime_name }.to_string();
                        row(ui, "Son", &name, |ui| {
                            if ui.button("Changer").on_hover_text("Un fichier à toi : mp3, wav… 5 secondes au plus").clicked() {
                                let (tell, ctx) = (self.tell.clone(), ui.ctx().clone());
                                std::thread::spawn(move || {
                                    let Some(file) = system::pick_sound() else { return };
                                    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                                    let _ = tell.send(News::Chime(chime::choose(&file).map(|_| name)));
                                    ctx.request_repaint();
                                });
                            }
                            if ui.button("Écouter").clicked() {
                                chime::play(!ours, s.chime_volume);
                            }
                            if !ours && ui.button("Par défaut").clicked() {
                                s.chime_name.clear();
                                chime::play(false, s.chime_volume);
                            }
                        });
                    }
                });
                section(ui, "Image", |ui| {
                    let now = QUALITIES.iter().position(|q| (q.1, q.2) == (s.height, s.megabits));
                    let help = format!("{}p, {} Mb/s", s.height, s.megabits);
                    row(ui, "Qualité", &help, |ui| {
                        if let Some(i) = choice(ui, &QUALITIES.map(|q| q.0), now) {
                            (s.height, s.megabits) = (QUALITIES[i].1, QUALITIES[i].2);
                        }
                    });
                    row(ui, "Images par seconde", "", |ui| {
                        const RATES: [u32; 2] = [30, 60];
                        if let Some(i) = choice(ui, &["30", "60"], RATES.iter().position(|r| *r == s.fps)) {
                            s.fps = RATES[i];
                        }
                    });
                });
                section(ui, "Partage", |ui| {
                    let longest = share::longest(s.discord as u64 * 1_000_000);
                    let help = match s.discord {
                        20 => format!("Sans Nitro, jusqu'à {} par clip", settings::duration(longest / 15 * 15)),
                        50 => "Avec Nitro Basic".into(),
                        _ => "Avec Nitro".into(),
                    };
                    row(ui, "Taille pour Discord", &help, |ui| {
                        let now = DISCORD_SIZES.iter().position(|d| *d == s.discord);
                        if let Some(i) = choice(ui, &["20 Mo", "50 Mo", "500 Mo"], now) {
                            s.discord = DISCORD_SIZES[i];
                        }
                    });
                    wish = sharing_rows(ui, s, &self.account, &mut self.typed_code, &mut self.typed_name);
                });
                section(ui, "Replik", |ui| {
                    row(ui, "Démarrer avec Windows", "Sans ouvrir cette fenêtre", |ui| {
                        if toggle(ui, &mut self.autostart, "Démarrer avec Windows") {
                            system::start_with_windows(std::env::current_exe().ok().filter(|_| self.autostart));
                            self.autostart = system::starts_with_windows();
                        }
                    });
                    let version = concat!("Version ", env!("CARGO_PKG_VERSION"));
                    row(ui, version, "Les mises à jour s'installent toutes seules, jamais pendant un jeu", |ui| {
                        read = ui.button("Nouveautés").clicked();
                    });
                });
                if step {
                    self.next_step();
                }
                if let Some(wish) = medal_wish.take() {
                    self.obey_medal(&ui.ctx().clone(), wish);
                }
                if read {
                    self.notes = Some(news::NOTES);
                }
                let ctx = ui.ctx().clone();
                match wish {
                    Some(Wish::Join(code)) => {
                        self.typed_code.clear();
                        match links::order(&code).or_else(|| links::order(&format!("replik://invitation/{}", code.trim()))) {
                            Some(order) => self.obey(&ctx, order),
                            None => self.notice = Some(("Ce code n'est pas complet".into(), Instant::now())),
                        }
                    }
                    Some(Wish::Leave) => {
                        self.settings.code.clear();
                        self.account = None;
                    }
                    Some(Wish::Invite(name)) => {
                        self.typed_name.clear();
                        self.account = None;
                        let (test, copy) = (self.picture.is_some(), ctx.clone());
                        self.ask(&ctx, move |code| {
                            News::Words(match cloud::invite(code, &name) {
                                Ok(address) => {
                                    if !test {
                                        copy.copy_text(address);
                                    }
                                    format!("Invitation copiée ! Envoie-la à {name}")
                                }
                                Err(e) => format!("Pas d'invitation : {e}"),
                            })
                        });
                    }
                    Some(Wish::Forget(friend)) => {
                        self.account = None;
                        self.ask(&ctx, move |code| {
                            News::Words(match cloud::forget_friend(code, &friend.id) {
                                Ok(()) => format!("{} ne peut plus créer de liens", friend.name),
                                Err(e) => format!("Accès non retiré : {e}"),
                            })
                        });
                    }
                    None => {}
                }
            }));
        });
    }

    fn obey_medal(&mut self, ctx: &Context, wish: MedalWish) {
        match (wish, self.medal.iter().flatten().next().map(|f| (f.folder.clone(), f.bytes))) {
            (MedalWish::Show, Some((folder, _))) => self.show_medal(ctx, folder),
            (MedalWish::Copy, Some((_, bytes))) => self.copy_medal(ctx, bytes),
            (MedalWish::Hide, _) => self.settings.medal = PathBuf::new(),
            (MedalWish::Stop, _) => self.copying.iter().for_each(|c| c.stop.store(true, Relaxed)),
            _ => {}
        }
    }

    fn photograph(&mut self, ctx: &Context) {
        let Some(path) = &self.picture else { return };
        ctx.request_repaint_after(Duration::from_millis(30));
        self.frames += 1;
        match self.frames {
            90 => {
                let path = path.clone();
                ctx.request_screenshot(move |image| {
                    let mut out = format!("P6 {} {} 255\n", image.width(), image.height()).into_bytes();
                    out.extend(image.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                    let _ = std::fs::write(path, out);
                });
            }
            110 => ctx.send_viewport_cmd(ViewportCommand::Close),
            _ => {}
        }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        self.listen_for_key(&ctx);
        self.follow_mic(&ctx);
        let bar = Frame::new().fill(CARD).inner_margin(Margin::symmetric(24, 0));
        Panel::top("entete").exact_size(56.0).frame(bar).show_separator_line(false).show(ui, |ui| self.header(ui));
        CentralPanel::no_frame().frame(Frame::new().fill(BACK)).show(ui, |ui| match self.tab {
            Tab::Clips if self.editor.is_some() => {
                if let Some(outcome) = self.editor.as_mut().unwrap().show(ui) {
                    let editor = self.editor.take().unwrap();
                    if let Outcome::Done(text) = outcome {
                        self.notice = Some((text, Instant::now()));
                        if editor.replaced {
                            self.stop_sharing(editor.path());
                            // Online, it still shows what was just cut out.
                            self.withdraw(ui.ctx(), editor.path(), "Clip remplacé, et l'ancien lien retiré");
                        }
                    }
                }
            }
            Tab::Clips => self.clips(ui),
            Tab::Settings => self.options(ui),
        });
        if let Some((text, since)) = &self.notice {
            if since.elapsed() > Duration::from_secs(4) {
                self.notice = None;
            } else {
                Area::new(Id::unique("message")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0)).show(&ctx, |ui| {
                    Frame::new().fill(RAISED).corner_radius(8).inner_margin(Margin::symmetric(18, 11)).show(ui, |ui| ui.add(Label::new(text).extend()));
                });
            }
        }
        if let Some(fetching) = &self.fetching {
            Area::new(Id::unique("reception")).anchor(Align2::RIGHT_BOTTOM, vec2(-24.0, -24.0)).show(&ctx, |ui| {
                Frame::new().fill(RAISED).corner_radius(10).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
                    ui.set_width(230.0);
                    ui.label(RichText::new("Réception d'un clip").font(semibold(14.5)));
                    let (bar, _) = ui.allocate_exact_size(vec2(230.0, 6.0), Sense::hover());
                    ui.painter().rect_filled(bar, 3.0, CARD);
                    let part = fetching.progress.done.load(Relaxed) as f32 / 1000.0;
                    let done = Rect::from_min_size(bar.min, vec2(230.0 * part.clamp(0.02, 1.0), 6.0));
                    ui.painter().rect_filled(done, 3.0, ACCENT);
                    ui.add_space(4.0);
                    if ui.add(Button::new("Annuler").fill(CARD)).clicked() {
                        fetching.progress.stop.store(true, Relaxed);
                    }
                });
            });
        }
        self.tell_news(&ctx);
        self.save(&ctx);
        self.photograph(&ctx);
    }
}

enum Answer {
    Play,
    Cut,
    Share(Way),
    CopyLink,
    Withdraw,
    StopSharing,
    Star,
    /// Starts to type a title, then keeps it or not.
    Name,
    Named(bool),
    Ask,
    Keep,
    Delete,
}

struct State<'a> {
    doomed: bool,
    /// Out of 1000.
    sharing: Option<(Way, u32)>,
    link: Option<&'a Link>,
    discord: u32,
    favorite: bool,
}

/// One clip, and what the user wants to do about deleting it.
fn show_clip(
    ui: &mut Ui,
    clip: &Item,
    picture: Option<&TextureHandle>,
    width: f32,
    today: [i64; 3],
    state: &State,
    naming: Option<&mut String>,
) -> Option<Answer> {
    let height = (width * 9.0 / 16.0).round();
    let (area, _) = ui.allocate_exact_size(vec2(width, height + 54.0), Sense::hover());
    let image = Rect::from_min_size(area.min, vec2(width, height));
    let over = ui.rect_contains_pointer(area);
    let answer = ui.interact(image, ui.scope_id().with(&clip.path), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    answer.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Lire le clip de {}", clip.game)));
    let painter = ui.painter();
    painter.rect_filled(image, 9.0, CARD);
    if let Some(picture) = picture {
        // Crops what does not fit instead of squeezing it.
        let size = picture.resolution_vec2();
        let shown = (size * (image.size() / size).max_elem()).max(image.size());
        let uv = Rect::from_center_size(pos2(0.5, 0.5), image.size() / shown);
        painter.add(epaint::RectShape::filled(image, 9.0, Color32::WHITE).with_texture(picture.id(), uv));
    }
    if !state.doomed && state.sharing.is_none() && (answer.hovered() || answer.has_focus()) {
        painter.rect_filled(image, 9.0, Color32::from_black_alpha(90));
        painter.circle_filled(image.center(), 25.0, ACCENT);
        painter.text(image.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, PLAY, icons(20.0), ON_ACCENT);
    }
    let badge = |text: String, corner: Align2| {
        let galley = painter.layout_no_wrap(text, FontId::proportional(12.5), TEXT);
        let place = corner.align_size_within_rect(galley.size() + vec2(12.0, 4.0), image.shrink(8.0));
        painter.rect_filled(place, 5.0, Color32::from_black_alpha(190));
        painter.galley(place.center() - galley.size() / 2.0, galley, TEXT);
    };
    if !clip.title.is_empty() {
        badge(clip.game.clone(), Align2::LEFT_TOP);
    }
    if let Some(seconds) = clip.seconds {
        badge(format!("{}:{:02}", seconds / 60, seconds % 60), Align2::RIGHT_BOTTOM);
    }
    let about = [(clip.received, "Reçu"), (clip.cut, "Coupé"), (state.link.is_some(), "En ligne"), (clip.medal, "Medal")];
    let about: Vec<_> = about.iter().filter(|a| a.0).map(|a| a.1).collect();
    if !about.is_empty() {
        badge(about.join(" · "), Align2::LEFT_BOTTOM);
    }
    let mut wanted = None;
    if state.doomed {
        painter.rect_filled(image, 9.0, Color32::from_black_alpha(215));
        let question = image.center() - vec2(0.0, 24.0);
        let words = match (clip.medal, state.favorite) {
            (true, _) => "Le supprimer aussi de Medal ?",
            (_, true) => "Supprimer ce favori définitivement ?",
            _ => "Supprimer définitivement ?",
        };
        painter.text(question, Align2::CENTER_CENTER, words, semibold(14.5), TEXT);
        let place = |x: f32| Rect::from_center_size(image.center() + vec2(x, 20.0), vec2(100.0, 34.0));
        if ui.place(place(-55.0), Button::new("Annuler")).clicked() {
            wanted = Some(Answer::Keep);
        }
        let delete = RichText::new("Supprimer").font(semibold(14.0)).color(TEXT);
        if ui.place(place(55.0), Button::new(delete).fill(DANGER)).clicked() {
            wanted = Some(Answer::Delete);
        }
    } else if let Some((way, done)) = state.sharing {
        painter.rect_filled(image, 9.0, Color32::from_black_alpha(215));
        let title = if way == Way::Discord { "Préparation pour Discord" } else { "Mise en ligne" };
        painter.text(image.center() - vec2(0.0, 34.0), Align2::CENTER_CENTER, title, semibold(14.5), TEXT);
        let bar = Rect::from_center_size(image.center() - vec2(0.0, 8.0), vec2(width * 0.7, 6.0));
        painter.rect_filled(bar, 3.0, RAISED);
        let part = bar.width() * (done as f32 / 1000.0).clamp(0.02, 1.0);
        painter.rect_filled(Rect::from_min_size(bar.min, vec2(part, 6.0)), 3.0, ACCENT);
        let place = Rect::from_center_size(image.center() + vec2(0.0, 28.0), vec2(100.0, 32.0));
        if ui.place(place, Button::new("Annuler")).clicked() {
            wanted = Some(Answer::StopSharing);
        }
    } else {
        if answer.clicked() {
            wanted = Some(Answer::Play);
        }
        let place = Rect::from_center_size(image.right_top() + vec2(-23.0, 23.0), Vec2::splat(30.0));
        let name = if state.favorite { "Retirer des favoris" } else { "Ajouter aux favoris" };
        let star = ui.interact(place, ui.scope_id().with((&clip.path, "favori")), Sense::click());
        star.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, state.favorite, name));
        if state.favorite || over || star.has_focus() {
            let bright = state.favorite || star.hovered() || star.has_focus();
            ui.painter().circle_filled(place.center(), 15.0, Color32::from_black_alpha(190));
            let (sign, color) = (if state.favorite { STAR_FULL } else { STAR }, if bright { ACCENT } else { TEXT });
            ui.painter().text(place.center(), Align2::CENTER_CENTER, sign, icons(15.0), color);
        }
        if star.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            wanted = Some(Answer::Star);
        }
    }

    if let Some(text) = naming {
        let place = Rect::from_min_size(pos2(area.left(), image.bottom() + 9.0), vec2(width, 36.0));
        let hint = RichText::new("Titre du clip, puis Entrée").color(WEAK);
        let edit = TextEdit::singleline(text).hint_text(hint).char_limit(library::LONGEST_TITLE).margin(Margin::symmetric(10, 8));
        let edit = ui.place(place, edit);
        if edit.lost_focus() {
            return Some(Answer::Named(!ui.input(|i| i.key_pressed(Key::Escape))));
        }
        if !edit.has_focus() {
            edit.request_focus();
        }
        return wanted;
    }
    let buttons = 128.0;
    let line = |y: f32| Rect::from_min_size(pos2(area.left() + 2.0, image.bottom() + y), vec2(width - buttons, 20.0));
    let put = |ui: &mut Ui, area: Rect, text: RichText| {
        let mut place = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::left_to_right(Align::Center)));
        place.add(Label::new(text).truncate());
    };
    let title = if clip.title.is_empty() { &clip.game } else { &clip.title };
    let name = ui.interact(line(8.0), ui.scope_id().with((&clip.path, "nom")), Sense::click());
    name.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Renommer {title}")));
    let mut text = epaint::text::LayoutJob::default();
    text.append(title, 0.0, TextFormat { font_id: semibold(14.5), color: TEXT, ..Default::default() });
    if over || name.has_focus() {
        let color = if name.hovered() || name.has_focus() { ACCENT } else { WEAK };
        text.append(PENCIL, 8.0, TextFormat { font_id: icons(12.0), color, valign: Align::Center, ..Default::default() });
    }
    text.wrap = epaint::text::TextWrapping::truncate_at_width(line(8.0).width());
    let galley = ui.painter().layout_job(text);
    ui.painter().galley(line(8.0).min, galley, TEXT);
    if name.on_hover_text("Renommer").on_hover_cursor(CursorIcon::PointingHand).clicked() {
        wanted = Some(Answer::Name);
    }
    let size = library::size(clip.bytes);
    let about = format!("{} · {size}", library::when(clip.date, today));
    put(ui, line(28.0), RichText::new(about).size(12.5).color(WEAK));

    let action = |icon: &str, from_right: f32, name: &str| {
        let place = Rect::from_center_size(pos2(area.right() - from_right, image.bottom() + 27.0), Vec2::splat(30.0));
        let answer = ui.interact(place, ui.scope_id().with((&clip.path, name)), Sense::click());
        answer.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let bright = answer.hovered() || answer.has_focus();
        if bright {
            ui.painter().rect_filled(place, 7.0, RAISED);
        }
        ui.painter().text(place.center(), Align2::CENTER_CENTER, icon, icons(15.0), if bright { TEXT } else { WEAK });
        answer.on_hover_text(name)
    };
    let share = action(SHARE, 106.0, "Partager");
    Popup::menu(&share).show(|ui| {
        ui.set_min_width(230.0);
        let mut choice = |ui: &mut Ui, name: &str, help: &str, answer: Answer| {
            let mut text = epaint::text::LayoutJob::default();
            let plain = |font, color| TextFormat { font_id: font, color, ..Default::default() };
            text.append(name, 0.0, plain(FontId::proportional(14.5), TEXT));
            text.append(&format!("\n{help}"), 0.0, plain(FontId::proportional(12.5), WEAK));
            if ui.add(Button::new(text).fill(CARD).min_size(vec2(230.0, 0.0))).clicked() {
                wanted = Some(answer);
                ui.close();
            }
        };
        choice(ui, "Copier pour Discord", &format!("Une vidéo de moins de {} Mo", state.discord), Answer::Share(Way::Discord));
        match state.link {
            None => choice(ui, "Créer un lien", "Pleine qualité, valable 5 jours", Answer::Share(Way::Link)),
            Some(link) => {
                choice(ui, "Copier le lien", &format!("Valable {}", links::left(link.expires, cloud::now())), Answer::CopyLink);
                choice(ui, "Retirer le lien", "Le clip reste sur ton PC", Answer::Withdraw);
            }
        }
    });
    if action(CUT, 76.0, "Couper").clicked() {
        wanted = Some(Answer::Cut);
    }
    if action(FOLDER, 46.0, "Voir dans le dossier").clicked() {
        system::show_in_folder(&clip.path);
    }
    if action(TRASH, 16.0, "Supprimer").clicked() {
        wanted = Some(Answer::Ask);
    }
    wanted
}

/// How the clips are arranged, and which ones are shown.
struct Choices<'a> {
    sort: &'a mut Sort,
    filter: &'a mut Filter,
    favorites: &'a mut bool,
    reverse: &'a mut bool,
    search: &'a mut String,
}

/// Whether the search has changed.
fn filters(ui: &mut Ui, clips: &[Item], choices: Choices) -> bool {
    let Choices { sort, filter, favorites, reverse, search } = choices;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (name, way) in [("Par date", Sort::Date), ("Par jeu", Sort::Game), ("Par taille", Sort::Size)] {
            let on = *sort == way;
            let text = RichText::new(name).color(if on { ON_ACCENT } else { TEXT });
            if ui.add(Button::new(text).fill(if on { ACCENT } else { RAISED })).clicked() {
                *sort = way;
            }
        }
        ui.add_space(10.0);
        let received = clips.iter().filter(|c| c.received).count();
        let mut names = vec![(Filter::All, "Tous les jeux".to_string(), clips.len())];
        names.extend(library::games(clips).into_iter().map(|(name, count)| (Filter::Game(name.clone()), name, count)));
        if received > 0 {
            names.push((Filter::Received, "Clips reçus".into(), received));
        }
        let now = match &*filter {
            Filter::All => "Tous les jeux",
            Filter::Game(name) => name,
            Filter::Received => "Clips reçus",
        };
        let label = |name: &str| match name.char_indices().nth(34) {
            Some((at, _)) => format!("{}…", &name[..at]),
            None => name.to_string(),
        };
        let mut chosen = None;
        let mut text = epaint::text::LayoutJob::default();
        let format = |font| TextFormat { font_id: font, color: TEXT, valign: Align::Center, ..Default::default() };
        text.append(&label(now), 0.0, format(FontId::proportional(14.5)));
        text.append(DOWN, 10.0, format(icons(9.0)));
        ui.menu_button(text, |ui| {
            ui.set_min_width(230.0);
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (kind, name, count) in names {
                    let on = kind == *filter;
                    let name = RichText::new(format!("{}  ({count})", label(&name))).color(if on { ACCENT } else { TEXT });
                    if ui.add(Button::new(name).fill(CARD).min_size(vec2(230.0, 0.0))).clicked() {
                        chosen = Some(kind);
                        ui.close();
                    }
                }
            });
        });
        if let Some(chosen) = chosen {
            *filter = chosen;
        }
        let mut text = epaint::text::LayoutJob::default();
        let color = if *favorites { ON_ACCENT } else { TEXT };
        let format = |font| TextFormat { font_id: font, color, valign: Align::Center, ..Default::default() };
        text.append(if *favorites { STAR_FULL } else { STAR }, 0.0, format(icons(12.0)));
        text.append("Favoris", 7.0, format(FontId::proportional(14.5)));
        if ui.add(Button::new(text).fill(if *favorites { ACCENT } else { RAISED })).clicked() {
            *favorites = !*favorites;
        }
        let way = match (*sort, *reverse) {
            (Sort::Size, false) => "Plus lourds d'abord",
            (Sort::Size, true) => "Plus légers d'abord",
            (_, false) => "Plus récents d'abord",
            (_, true) => "Plus anciens d'abord",
        };
        if ui.button(way).on_hover_text("Inverser l'ordre").clicked() {
            *reverse = !*reverse;
        }
        let hint = RichText::new("Rechercher").color(WEAK);
        let field = TextEdit::singleline(search).hint_text(hint).desired_width(170.0).char_limit(60).margin(Margin::symmetric(10, 7));
        let field = ui.add(field).on_hover_text("Un titre, un jeu ou une date (Ctrl+F)");
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            field.request_focus();
        }
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            search.clear();
        }
        field.changed()
    })
    .inner
}

fn heading(ui: &mut Ui, name: &str, count: usize) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(RichText::new(name).font(semibold(16.0)));
        ui.label(RichText::new(count.to_string()).color(WEAK));
    });
}

enum Wish {
    Join(String),
    Leave,
    Invite(String),
    Forget(Friend),
}

fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> bool {
    let edit = TextEdit::singleline(text).hint_text(RichText::new(hint).color(WEAK)).desired_width(width).margin(Margin::symmetric(10, 8));
    ui.add(edit).lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Everything about links, in the settings.
fn sharing_rows(
    ui: &mut Ui,
    s: &Settings,
    account: &Option<Status>,
    code: &mut String,
    name: &mut String,
) -> Option<Wish> {
    let mut wish = None;
    if s.code.is_empty() {
        row(ui, "Liens de partage", "Demande une invitation à celui qui t'a passé Replik", |ui| {
            let ready = !code.trim().is_empty();
            let clicked = ui.add_enabled(ready, Button::new("Activer")).clicked();
            if (field(ui, code, "Code ou lien d'invitation", 190.0) || clicked) && ready {
                wish = Some(Wish::Join(code.clone()));
            }
        });
        return wish;
    }
    let help = match account {
        None => "Vérification…".to_string(),
        Some(Err((e, _))) => format!("Problème : {e}"),
        Some(Ok((a, _))) => {
            if a.admin {
                format!("Activé · {} en ligne sur {}, tous ensemble", library::size(a.used), library::size(a.limit))
            } else {
                format!("Activé pour {} · {} en ligne sur {}", a.name, library::size(a.own), library::size(a.share))
            }
        }
    };
    let admin = matches!(account, Some(Ok((a, _))) if a.admin);
    row(ui, "Liens de partage", &help, |ui| {
        // Not for the one who runs the service, nor when nobody knows who it is.
        let refused = matches!(account, Some(Err((_, true))));
        if (refused || matches!(account, Some(Ok((a, _))) if !a.admin)) && ui.button("Désactiver").clicked() {
            wish = Some(Wish::Leave);
        }
    });
    if let Some(Ok((_, friends))) = account.as_ref().filter(|_| admin) {
        row(ui, "Inviter quelqu'un", "Copie un lien qui installe Replik et active le partage", |ui| {
            let ready = !name.trim().is_empty();
            let clicked = ui.add_enabled(ready, Button::new("Inviter")).clicked();
            if (field(ui, name, "Son prénom", 190.0) || clicked) && ready {
                wish = Some(Wish::Invite(name.trim().to_string()));
            }
        });
        for friend in friends {
            let help = match friend.used {
                0 => "Peut créer des liens, rien en ligne".to_string(),
                used => format!("Peut créer des liens · {} en ligne", library::size(used)),
            };
            row(ui, &friend.name, &help, |ui| {
                if ui.button("Retirer").on_hover_text("Ses liens déjà créés marchent jusqu'à leur fin").clicked() {
                    wish = Some(Wish::Forget(friend.clone()));
                }
            });
        }
    }
    wish
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    ui.label(RichText::new(title).font(semibold(16.0)));
    Frame::new().fill(CARD).corner_radius(10).inner_margin(Margin::symmetric(18, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        content(ui);
    });
    ui.add_space(16.0);
}

/// A name and its explanation on the left, what changes it on the right.
fn row(ui: &mut Ui, name: &str, help: &str, control: impl FnOnce(&mut Ui)) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    if ui.min_rect().top() < area.top() - 1.0 {
        ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, LINE));
    }
    let left = area.with_max_x(area.right() - CONTROLS - 12.0);
    // Children placed by hand: they must not move the next row.
    let mut words = ui.new_child(UiBuilder::new().max_rect(left).layout(Layout::top_down(Align::Min)));
    words.spacing_mut().item_spacing.y = 1.0;
    words.add_space(if help.is_empty() { 19.0 } else { 9.0 });
    words.add(Label::new(name).truncate());
    if !help.is_empty() {
        words.add(Label::new(RichText::new(help).size(12.5).color(WEAK)).truncate());
    }
    let right = area.with_min_x(area.right() - CONTROLS);
    control(&mut ui.new_child(UiBuilder::new().max_rect(right).layout(Layout::right_to_left(Align::Center)).id_salt(name)));
}

fn volume(ui: &mut Ui, value: &mut u32, name: &str) {
    slider(ui, value, 0..=200, name, |n| format!("{n} %"));
}

/// "chrome" reads better as "Chrome".
fn title(name: &str) -> String {
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn slider(ui: &mut Ui, value: &mut u32, range: std::ops::RangeInclusive<u32>, name: &str, text: impl Fn(u32) -> String) {
    ui.allocate_ui_with_layout(vec2(66.0, 32.0), Layout::right_to_left(Align::Center), |ui| {
        ui.set_min_width(66.0);
        ui.label(text(*value));
    });
    ui.spacing_mut().slider_width = ui.available_width();
    ui.spacing_mut().interact_size.y = 18.0;
    let answer = ui.add(Slider::new(value, range).show_value(false));
    answer.widget_info(|| WidgetInfo::slider(true, *value as f64, name));
}

enum MedalWish {
    Show,
    Hide,
    Copy,
    Stop,
}

fn medal_rows(ui: &mut Ui, found: &Found, s: &Settings, copying: &Option<Copying>) -> Option<MedalWish> {
    let mut wish = None;
    let folder = found.folder.display();
    if s.medal.as_os_str().is_empty() {
        row(ui, &format!("{} clips trouvés", found.count), &format!("Dans {folder}"), |ui| {
            if primary(ui, "Importer").on_hover_text("Les montre avec les autres, sans les déplacer").clicked() {
                wish = Some(MedalWish::Show);
            }
        });
        return wish;
    }
    row(ui, "Avec tes autres clips", &format!("Ils restent dans {folder}"), |ui| {
        if copying.is_none() && ui.button("Ne plus montrer").clicked() {
            wish = Some(MedalWish::Hide);
        }
    });
    if let Some(copying) = copying {
        row(ui, "Copie en cours", &format!("{} sur {}", copying.done, copying.total), |ui| {
            if ui.button("Arrêter").clicked() {
                wish = Some(MedalWish::Stop);
            }
        });
    } else if found.left > 0 {
        let room = if same_disk(&s.folder, &found.folder) { "sans prendre de place".into() } else { format!("{} de plus", library::size(found.bytes)) };
        let help = format!("{} clips, {room}", found.left);
        row(ui, "Les copier dans Replik", &help, |ui| {
            if ui.button("Copier").on_hover_text("Medal garde les siens").clicked() {
                wish = Some(MedalWish::Copy);
            }
        });
    } else {
        row(ui, "Tous copiés dans Replik", "Ils resteront même si Medal supprime les siens", |_| {});
    }
    wish
}

/// "Microphone (Casque)" is only "Casque" to people.
fn short(name: &str) -> &str {
    let inside = name.split_once(" (").filter(|(kind, _)| kind.to_lowercase().starts_with("micro"));
    inside.and_then(|(_, rest)| rest.strip_suffix(')')).unwrap_or(name)
}

/// Which microphone goes into the clips.
fn mic_row(ui: &mut Ui, s: &mut Settings, (first, all): &(Option<Mic>, Vec<Mic>)) {
    let there = all.iter().find(|m| m.id == s.mic_device);
    let first = first.as_ref().map_or("aucun", |m| short(&m.name));
    let help = match (s.mic_device.is_empty(), there) {
        (true, _) => format!("Celui de Windows : {first}"),
        (_, Some(mic)) => short(&mic.name).to_string(),
        _ => format!("{} est débranché, celui de Windows le remplace", short(&s.mic_name)),
    };
    row(ui, "Micro utilisé", &help, |ui| {
        ui.menu_button("Changer", |ui| {
            ui.set_min_width(260.0);
            if ui.button(format!("Celui de Windows ({first})")).clicked() {
                (s.mic_device, s.mic_name) = Default::default();
                ui.close();
            }
            for mic in all {
                if ui.button(short(&mic.name)).clicked() {
                    (s.mic_device, s.mic_name) = (mic.id.clone(), mic.name.clone());
                    ui.close();
                }
            }
        });
    });
}

/// How loud the voice is, from -100 to 0 decibels, and the level that opens the
/// microphone, that the user moves. `floor` is the opposite of that level.
fn gauge(ui: &mut Ui, floor: &mut u32, level: f32) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    // The handle may go past the start of the line, which begins under the words.
    let rail = area.with_max_x(area.right() - 76.0).with_min_x(area.left() - 8.0);
    ui.painter().text(area.right_center(), Align2::RIGHT_CENTER, format!("−{floor} dB"), FontId::proportional(14.5), TEXT);
    let below = ui.painter().add(Shape::Noop);
    let mut ui = ui.new_child(UiBuilder::new().max_rect(rail).layout(Layout::left_to_right(Align::Center)).id_salt("jauge"));
    ui.spacing_mut().slider_width = rail.width();
    ui.spacing_mut().interact_size.y = 20.0;
    ui.visuals_mut().slider_trailing_fill = false;
    // Only its moves are kept: everything is drawn here.
    let looks = &mut ui.visuals_mut().widgets;
    for look in [&mut looks.inactive, &mut looks.hovered, &mut looks.active] {
        (look.bg_fill, look.fg_stroke, look.bg_stroke) = (Color32::TRANSPARENT, Stroke::NONE, Stroke::NONE);
    }
    let most = *settings::MIC_FLOOR.end();
    let mut value = most - (*floor).min(most);
    let answer = ui.add(Slider::new(&mut value, settings::MIC_FLOOR).show_value(false));
    answer.widget_info(|| WidgetInfo::slider(true, value as f64 - most as f64, "Niveau qui ouvre le micro"));
    *floor = most - value;

    // As the slider places its handle.
    let line = answer.rect.x_range().shrink(answer.rect.height() / 2.5);
    let place = |v: f32| lerp(line.min..=line.max, (v / most as f32).clamp(0.0, 1.0));
    let (limit, now) = (place(value as f32), place(level));
    let part = |from: f32, to: f32, color: Color32| {
        let area = Rect::from_x_y_ranges(from..=to.max(from), Rangef::point(answer.rect.center().y).expand(3.0));
        Shape::rect_filled(area, 3.0, color)
    };
    let mut shapes = vec![part(line.min, limit, MUTED.gamma_multiply(0.3)), part(limit, line.max, HEARD.gamma_multiply(0.3))];
    if level > 0.0 {
        shapes.push(part(line.min, now.min(limit), MUTED));
        if now > limit {
            shapes.push(part(limit, now, HEARD));
        }
    }
    ui.painter().set(below, shapes);
    let handle = pos2(limit, answer.rect.center().y);
    ui.painter().circle_filled(handle, 8.5, TEXT);
    if answer.has_focus() {
        ui.painter().circle_stroke(handle, 11.0, Stroke::new(1.5, ACCENT));
    }
}

fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> bool {
    let (area, answer) = ui.allocate_exact_size(SWITCH, Sense::click());
    if answer.clicked() {
        *on = !*on;
    }
    answer.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *on, name));
    let t = ui.ctx().animate_bool(answer.id, *on);
    ui.painter().rect_filled(area, 12.0, RAISED.lerp_to_gamma(ACCENT, t));
    if answer.has_focus() {
        ui.painter().rect_stroke(area.expand(2.0), 14.0, Stroke::new(1.5, TEXT), StrokeKind::Outside);
    }
    let x = lerp(area.left() + 12.0..=area.right() - 12.0, t);
    ui.painter().circle_filled(pos2(x, area.center().y), 8.5, TEXT);
    answer.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A few options side by side. Gives the one that was just clicked.
fn choice(ui: &mut Ui, names: &[&str], now: Option<usize>) -> Option<usize> {
    let mut clicked = None;
    ui.spacing_mut().item_spacing.x = 6.0;
    for (i, name) in names.iter().enumerate().rev() {
        let on = now == Some(i);
        let text = RichText::new(*name).color(if on { ON_ACCENT } else { TEXT });
        if ui.add(Button::new(text).fill(if on { ACCENT } else { RAISED })).clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(RichText::new(text).font(semibold(14.0)).color(ON_ACCENT)).fill(ACCENT))
}
