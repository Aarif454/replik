//! The window: clips on one side, settings on the other. It is a process of its
//! own, so that it costs nothing while playing. It only talks to the recorder
//! through the settings file.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
use windows::core::{PCWSTR, w};

use crate::cut::Progress;
use crate::editor::{Editor, Outcome};
use crate::library::{self, Item};
use crate::settings::{self, App, DISCORD_SIZES, QUALITIES, Settings};
use crate::{recode, share};
use crate::system;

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
const SHARE: &str = "\u{E8C8}";
const FOLDER: &str = "\u{E838}";
const TRASH: &str = "\u{E74D}";

/// Clips shown at first, and added by each click on the button below them.
const PAGE: usize = 60;
const CONTROLS: f32 = 300.0;
const SWITCH: Vec2 = vec2(42.0, 24.0);

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn run() {
    if !system::alone("fenetre") {
        unsafe {
            if let Ok(window) = FindWindowW(PCWSTR::null(), w!("Replik")) {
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
    let icon = IconData { rgba: crate::logo::draw(64, true), width: 64, height: 64 };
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

/// A light copy being made for Discord.
struct Sharing {
    clip: PathBuf,
    progress: Arc<Progress>,
    done: Receiver<std::io::Result<PathBuf>>,
}

impl Sharing {
    fn start(ctx: &Context, clip: PathBuf, megabytes: u32) -> Self {
        let progress = Arc::new(Progress::default());
        let (send, done) = channel();
        let (from, shared, ctx) = (clip.clone(), progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let folder = system::data_folder().join("discord");
            // The last copy has been pasted by now.
            let _ = std::fs::remove_dir_all(&folder);
            let to = folder.join(from.file_name().unwrap_or_default());
            let limit = megabytes as u64 * 1_000_000;
            let result = std::fs::create_dir_all(&folder)
                .and_then(|_| share::lighten(&from, &to, limit, recode::recode, recode::resound, &shared));
            let _ = send.send(result.map(|_| to));
            ctx.request_repaint();
        });
        Self { clip, progress, done }
    }
}

enum News {
    Clips(Vec<Item>),
    Picture(PathBuf, ColorImage),
    Folder(PathBuf),
}

struct Window {
    tab: Tab,
    settings: Settings,
    saved: Settings,
    autostart: bool,
    logo: TextureHandle,
    clips: Option<Vec<Item>>,
    pictures: HashMap<PathBuf, TextureHandle>,
    limit: usize,
    news: Receiver<News>,
    tell: Sender<News>,
    /// The folder to look into, for the thread that lists the clips.
    look: Sender<PathBuf>,
    status: Option<String>,
    /// Programs that could be added to the clips.
    heard: Vec<String>,
    checked: Instant,
    /// Waiting for a key, once every key has been released.
    asking: Option<bool>,
    editor: Option<Editor>,
    sharing: Option<Sharing>,
    /// The clip about to be deleted, until the user confirms.
    doomed: Option<PathBuf>,
    /// Short message at the bottom, and when it appeared.
    notice: Option<(String, Instant)>,
    picture: Option<String>,
    frames: u32,
}

/// Lists the clips and reads their pictures away from the window.
fn librarian(ctx: Context, tell: Sender<News>, folders: Receiver<PathBuf>, mut folder: PathBuf) {
    unsafe {
        use windows::Win32::System::Com::*;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut known: Option<Vec<Item>> = None;
    let mut done = std::collections::HashSet::new();
    loop {
        let clips = library::scan(&folder);
        if known.as_ref() != Some(&clips) {
            if tell.send(News::Clips(clips.clone())).is_err() {
                return;
            }
            ctx.request_repaint();
            for clip in clips.iter().take(PAGE * 4) {
                if done.insert(clip.path.clone())
                    && let Ok((w, h, pixels)) = system::thumbnail(&clip.path, 400, 225)
                {
                    let image = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
                    let _ = tell.send(News::Picture(clip.path.clone(), image));
                    ctx.request_repaint();
                }
            }
            known = Some(clips);
        }
        match folders.recv_timeout(Duration::from_secs(2)) {
            Ok(new) => folder = new,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
    }
}

impl Window {
    fn new(ctx: &Context, picture: Option<String>) -> Self {
        dress(ctx);
        let settings = system::load_settings();
        let (tell, news) = channel();
        let (look, folders) = channel();
        let (context, sender, folder) = (ctx.clone(), tell.clone(), settings.folder.clone());
        std::thread::spawn(move || librarian(context, sender, folders, folder));
        let logo = ColorImage::from_rgba_unmultiplied([64, 64], &crate::logo::draw(64, true));
        let tab = if picture.as_ref().is_some_and(|p| p.contains("reglages")) { Tab::Settings } else { Tab::Clips };
        Self {
            tab,
            saved: settings.clone(),
            settings,
            autostart: system::starts_with_windows(),
            logo: ctx.load_texture("logo", logo, TextureOptions::LINEAR),
            clips: None,
            pictures: HashMap::new(),
            limit: PAGE,
            news,
            tell,
            look,
            status: system::recorder_status(),
            heard: Vec::new(),
            checked: Instant::now(),
            asking: None,
            editor: None,
            sharing: None,
            doomed: None,
            notice: None,
            picture,
            frames: 0,
        }
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Clips(clips) => {
                    self.pictures.retain(|path, _| clips.iter().any(|c| c.path == *path));
                    if self.picture.as_ref().is_some_and(|p| p.contains("couper")) && self.editor.is_none() {
                        self.editor = clips.first().and_then(|c| Editor::open(ctx, c.clone()).ok());
                    }
                    self.clips = Some(clips);
                }
                News::Picture(path, image) => {
                    let texture = ctx.load_texture("clip", image, TextureOptions::LINEAR);
                    self.pictures.insert(path, texture);
                }
                News::Folder(folder) => self.settings.folder = folder,
            }
        }
        if let Some(sharing) = &self.sharing {
            ctx.request_repaint_after(Duration::from_millis(60));
            if let Ok(result) = sharing.done.try_recv() {
                let stopped = sharing.progress.stop.load(Relaxed);
                self.sharing = None;
                let copied = result.map_err(|e| e.to_string()).and_then(|file| {
                    // A test must not touch what the user copied.
                    if self.picture.is_some() { Ok(()) } else { system::copy_file(&file).map_err(|e| e.message()) }
                });
                let text = match copied {
                    _ if stopped => "Copie annulée".into(),
                    Ok(()) => "Copié ! Colle-le dans Discord avec Ctrl+V".into(),
                    Err(e) => format!("Pas de copie : {e}"),
                };
                self.notice = Some((text, Instant::now()));
            }
        }
        if self.checked.elapsed() >= Duration::from_secs(1) {
            self.checked = Instant::now();
            self.status = system::recorder_status();
            if self.tab == Tab::Settings {
                self.heard = crate::programs::heard();
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// Writes the settings once the mouse lets go of the slider.
    fn save(&mut self, ctx: &Context) {
        if self.settings == self.saved || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        if self.settings.folder != self.saved.folder {
            self.clips = None;
            let _ = self.look.send(self.settings.folder.clone());
        }
        if let Err(e) = self.settings.save(&system::settings_path()) {
            self.notice = Some((format!("Réglages non enregistrés : {e}"), Instant::now()));
        }
        self.saved = self.settings.clone();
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
                if answer.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.tab = tab;
                    self.editor = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (color, text) = match self.status.as_deref() {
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
            });
        });
    }

    fn clips(&mut self, ui: &mut Ui) {
        let Some(clips) = &self.clips else { return };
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
            for row in clips[..clips.len().min(self.limit)].chunks(columns as usize) {
                ui.horizontal_top(|ui| {
                    for clip in row {
                        let doomed = self.doomed.as_ref() == Some(&clip.path);
                        let sharing = self.sharing.as_ref().filter(|s| s.clip == clip.path);
                        let sharing = sharing.map(|s| s.progress.done.load(Relaxed));
                        let asked = show_clip(ui, clip, self.pictures.get(&clip.path), card, today, doomed, sharing);
                        if let Some(asked) = asked {
                            answer = Some((asked, clip.path.clone()));
                        }
                    }
                });
            }
            if clips.len() > self.limit {
                ui.vertical_centered(|ui| {
                    if ui.button("Afficher plus de clips").clicked() {
                        self.limit += PAGE;
                    }
                });
            }
        });
        match answer {
            Some((Answer::Cut, path)) => {
                let clip = self.clips.iter().flatten().find(|c| c.path == path).cloned();
                match clip.map(|c| Editor::open(ui.ctx(), c)) {
                    Some(Ok(editor)) => self.editor = Some(editor),
                    Some(Err(e)) => self.notice = Some((e, Instant::now())),
                    None => {}
                }
            }
            Some((Answer::Share, path)) => {
                if self.sharing.is_some() {
                    self.notice = Some(("Un autre clip est déjà en préparation".into(), Instant::now()));
                } else {
                    self.sharing = Some(Sharing::start(ui.ctx(), path, self.settings.discord));
                }
            }
            Some((Answer::StopSharing, _)) => {
                self.sharing.iter().for_each(|s| s.progress.stop.store(true, Relaxed));
            }
            Some((Answer::Ask, path)) => self.doomed = Some(path),
            Some((Answer::Keep, _)) => self.doomed = None,
            Some((Answer::Delete, path)) => {
                self.doomed = None;
                let text = match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.clips.as_mut().unwrap().retain(|c| c.path != path);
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
        ScrollArea::vertical().auto_shrink(false).content_margin(Margin::symmetric(24, 20)).show(ui, |ui| {
            let width = ui.available_width().min(700.0);
            ui.vertical_centered(|ui| ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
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
                            let game = self.status.as_deref().unwrap_or_default();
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
                });
                section(ui, "Replik", |ui| {
                    row(ui, "Son de confirmation", "Quand le clip est prêt", |ui| {
                        toggle(ui, &mut s.chime, "Son de confirmation");
                    });
                    row(ui, "Démarrer avec Windows", "Sans ouvrir cette fenêtre", |ui| {
                        if toggle(ui, &mut self.autostart, "Démarrer avec Windows") {
                            system::start_with_windows(self.autostart);
                            self.autostart = system::starts_with_windows();
                        }
                    });
                });
            }));
        });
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
        let bar = Frame::new().fill(CARD).inner_margin(Margin::symmetric(24, 0));
        Panel::top("entete").exact_size(56.0).frame(bar).show_separator_line(false).show(ui, |ui| self.header(ui));
        CentralPanel::no_frame().frame(Frame::new().fill(BACK)).show(ui, |ui| match self.tab {
            Tab::Clips if self.editor.is_some() => {
                if let Some(outcome) = self.editor.as_mut().unwrap().show(ui) {
                    self.editor = None;
                    if let Outcome::Done(text) = outcome {
                        self.notice = Some((text, Instant::now()));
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
                    Frame::new().fill(RAISED).corner_radius(8).inner_margin(Margin::symmetric(18, 11)).show(ui, |ui| ui.label(text));
                });
            }
        }
        self.save(&ctx);
        self.photograph(&ctx);
    }
}

enum Answer {
    Cut,
    Share,
    StopSharing,
    Ask,
    Keep,
    Delete,
}

/// One clip, and what the user wants to do about deleting it.
fn show_clip(
    ui: &mut Ui,
    clip: &Item,
    picture: Option<&TextureHandle>,
    width: f32,
    today: [i64; 3],
    doomed: bool,
    sharing: Option<u32>,
) -> Option<Answer> {
    let height = (width * 9.0 / 16.0).round();
    let (area, _) = ui.allocate_exact_size(vec2(width, height + 54.0), Sense::hover());
    let image = Rect::from_min_size(area.min, vec2(width, height));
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
    if !doomed && sharing.is_none() && (answer.hovered() || answer.has_focus()) {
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
    if let Some(seconds) = clip.seconds {
        badge(format!("{}:{:02}", seconds / 60, seconds % 60), Align2::RIGHT_BOTTOM);
    }
    if clip.cut {
        badge("Coupé".into(), Align2::LEFT_BOTTOM);
    }
    let mut wanted = None;
    if doomed {
        painter.rect_filled(image, 9.0, Color32::from_black_alpha(215));
        let question = image.center() - vec2(0.0, 24.0);
        painter.text(question, Align2::CENTER_CENTER, "Supprimer définitivement ?", semibold(14.5), TEXT);
        let place = |x: f32| Rect::from_center_size(image.center() + vec2(x, 20.0), vec2(100.0, 34.0));
        if ui.place(place(-55.0), Button::new("Annuler")).clicked() {
            wanted = Some(Answer::Keep);
        }
        let delete = RichText::new("Supprimer").font(semibold(14.0)).color(TEXT);
        if ui.place(place(55.0), Button::new(delete).fill(DANGER)).clicked() {
            wanted = Some(Answer::Delete);
        }
    } else if let Some(done) = sharing {
        painter.rect_filled(image, 9.0, Color32::from_black_alpha(215));
        painter.text(image.center() - vec2(0.0, 34.0), Align2::CENTER_CENTER, "Préparation pour Discord", semibold(14.5), TEXT);
        let bar = Rect::from_center_size(image.center() - vec2(0.0, 8.0), vec2(width * 0.7, 6.0));
        painter.rect_filled(bar, 3.0, RAISED);
        let part = bar.width() * (done as f32 / 1000.0).clamp(0.02, 1.0);
        painter.rect_filled(Rect::from_min_size(bar.min, vec2(part, 6.0)), 3.0, ACCENT);
        let place = Rect::from_center_size(image.center() + vec2(0.0, 28.0), vec2(100.0, 32.0));
        if ui.place(place, Button::new("Annuler")).clicked() {
            wanted = Some(Answer::StopSharing);
        }
    } else if answer.clicked() {
        system::open(&clip.path);
    }

    let buttons = 128.0;
    let line = |y: f32| Rect::from_min_size(pos2(area.left() + 2.0, image.bottom() + y), vec2(width - buttons, 20.0));
    let put = |ui: &mut Ui, area: Rect, text: RichText| {
        let mut place = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::left_to_right(Align::Center)));
        place.add(Label::new(text).truncate());
    };
    put(ui, line(8.0), RichText::new(&clip.game).font(semibold(14.5)));
    let size = format!("{} Mo", (clip.bytes as f64 / 1e6).ceil());
    let about = clip.taken.map_or(size.clone(), |t| format!("{} · {size}", library::when(t, today)));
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
        answer.on_hover_text(name).clicked()
    };
    if action(SHARE, 106.0, "Copier pour Discord") {
        wanted = Some(Answer::Share);
    }
    if action(CUT, 76.0, "Couper") {
        wanted = Some(Answer::Cut);
    }
    if action(FOLDER, 46.0, "Voir dans le dossier") {
        system::show_in_folder(&clip.path);
    }
    if action(TRASH, 16.0, "Supprimer") {
        wanted = Some(Answer::Ask);
    }
    wanted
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
