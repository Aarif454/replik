//! The screen where a clip is cut: a preview, and a strip with two handles.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui::*;

use crate::library::{self, Item};
use crate::player::{self, Picture, Player};
use crate::window::*;

const PICTURES: usize = 12;
const STRIP: f32 = 58.0;
const HANDLE: f32 = 12.0;
/// Shortest clip, in seconds.
const SHORTEST: f64 = 1.0;

#[derive(Clone, Copy, PartialEq)]
enum Grip {
    Start,
    End,
    Head,
}

pub enum Outcome {
    Back,
    /// What to tell the user once back to the clips.
    Done(String),
}

pub struct Editor {
    clip: Item,
    /// What the names of the copies come from.
    own: PathBuf,
    seconds: f64,
    start: f64,
    end: f64,
    /// Gone while the original is being replaced.
    player: Option<Player>,
    picture: Option<TextureHandle>,
    strip: Vec<Option<TextureHandle>>,
    strip_news: Receiver<(usize, Picture)>,
    grip: Option<Grip>,
    /// The next click replaces the original.
    sure: bool,
    saving: Option<Receiver<Result<String, String>>>,
    /// The original is gone, or about to be.
    pub replaced: bool,
}

fn image(p: &Picture) -> ColorImage {
    let pixels = p.pixels.chunks_exact(4).map(|c| Color32::from_rgb(c[2], c[1], c[0])).collect();
    ColorImage::new([p.width, p.height], pixels)
}

/// "1:05,3"
fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02},{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

impl Editor {
    /// `own`: see `library::own_path`.
    pub fn open(ctx: &Context, clip: Item, own: PathBuf) -> Result<Self, String> {
        let seconds = crate::cut::length(&clip.path).map_err(|e| format!("Impossible de couper ce clip : {e}"))?;
        let player = Player::open(&clip.path).map_err(|e| format!("Lecture impossible : {e}"))?;
        let (send, strip_news) = channel();
        let (path, context) = (clip.path.clone(), ctx.clone());
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Com::*;
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let _ = player::strip(&path, seconds, PICTURES, STRIP as usize * 2, |i, picture| {
                context.request_repaint();
                send.send((i, picture)).is_ok()
            });
        });
        Ok(Self {
            clip,
            own,
            seconds,
            start: 0.0,
            end: seconds,
            player: Some(player),
            picture: None,
            strip: vec![None; PICTURES],
            strip_news,
            grip: None,
            sure: false,
            saving: None,
            replaced: false,
        })
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok((i, picture)) = self.strip_news.try_recv() {
            self.strip[i] = Some(ctx.load_texture("frise", image(&picture), TextureOptions::LINEAR));
        }
        let Some(player) = &mut self.player else { return };
        if player.playing() && player.time() >= self.end {
            player.pause();
        }
        if let Some(picture) = player.picture() {
            let image = image(&picture);
            match &mut self.picture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.picture = Some(ctx.load_texture("apercu", image, TextureOptions::LINEAR)),
            }
        }
        if player.playing() {
            ctx.request_repaint();
        } else if player.busy() {
            ctx.request_repaint_after(Duration::from_millis(10));
        }
    }

    fn toggle_play(&mut self) {
        let Some(player) = &mut self.player else { return };
        if player.playing() {
            player.pause();
            return;
        }
        let now = player.time();
        if now < self.start - 0.05 || now >= self.end - 0.05 {
            player.seek(self.start);
        }
        player.play();
    }

    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    pub fn path(&self) -> &std::path::Path {
        &self.clip.path
    }

    fn save(&mut self, ctx: &Context, replace: bool) {
        self.replaced = replace;
        let from = self.clip.path.clone();
        let to = if replace { from.clone() } else { library::cut_name(&self.own) };
        if replace {
            // Windows would refuse to replace a file that is being played.
            self.player = None;
        } else if let Some(player) = &self.player {
            player.pause();
        }
        let (send, saving) = channel();
        let (start, end, context) = (self.start, self.end, ctx.clone());
        std::thread::spawn(move || {
            // The first copy of a game of Medal.
            let _ = to.parent().map(std::fs::create_dir_all);
            let result = match crate::cut::cut(&from, &to, start, end, crate::recode::recode) {
                Ok(false) => Ok("Clip coupé, mais il commence jusqu'à 2 secondes trop tôt".to_string()),
                Ok(true) if replace => Ok("Clip coupé, l'original est remplacé".to_string()),
                Ok(true) => Ok("Clip coupé enregistré, l'original est gardé".to_string()),
                Err(e) => Err(format!("La découpe a échoué : {e}")),
            };
            let _ = send.send(result);
            context.request_repaint();
        });
        self.saving = Some(saving);
    }

    pub fn show(&mut self, ui: &mut Ui) -> Option<Outcome> {
        let ctx = ui.ctx().clone();
        self.receive(&ctx);
        if let Some(saving) = &self.saving
            && let Ok(result) = saving.try_recv()
        {
            self.replaced &= result.is_ok();
            return Some(Outcome::Done(result.unwrap_or_else(|e| e)));
        }
        if self.player.as_ref().is_some_and(Player::failed) {
            return Some(Outcome::Done("Windows n'arrive pas à lire ce clip".into()));
        }
        let mut outcome = None;
        let (space, left, right, escape) = ctx.input_mut(|i| {
            let mut key = |k| i.consume_key(Modifiers::NONE, k);
            (key(Key::Space), key(Key::ArrowLeft), key(Key::ArrowRight), key(Key::Escape))
        });
        if self.saving.is_none() {
            if space {
                self.toggle_play();
            }
            if left || right {
                let step = if right { 1.0 } else { -1.0 };
                self.go(|s, now| (now + step).clamp(0.0, s));
            }
            if escape {
                outcome = Some(Outcome::Back);
            }
        }

        let area = ui.available_rect_before_wrap().shrink2(vec2(24.0, 16.0));
        let mut ui = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
        let ui = &mut ui;
        ui.horizontal(|ui| {
            if ui.button("Retour").clicked() && self.saving.is_none() {
                outcome = Some(Outcome::Back);
            }
            ui.add_space(6.0);
            let name = if self.clip.title.is_empty() { &self.clip.game } else { &self.clip.title };
            ui.label(RichText::new(name).font(semibold(16.0)));
            ui.label(RichText::new(library::when(self.clip.date, crate::system::today())).color(WEAK));
        });

        let below = STRIP + 46.0 + 3.0 * ui.spacing().item_spacing.y + 8.0;
        let room = vec2(ui.available_width(), (ui.available_height() - below).max(80.0));
        let (screen, answer) = ui.allocate_exact_size(room, Sense::click());
        self.preview(ui, screen);
        if answer.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.toggle_play();
        }
        ui.add_space(4.0);
        self.timeline(ui);
        ui.add_space(4.0);
        self.controls(ui);
        outcome
    }

    /// Moves inside the clip. `to` gets its length and the current moment.
    fn go(&mut self, to: impl Fn(f64, f64) -> f64) {
        let seconds = self.seconds;
        if let Some(player) = &mut self.player {
            let now = player.time();
            player.seek(to(seconds, now));
        }
    }

    fn preview(&self, ui: &Ui, screen: Rect) {
        let painter = ui.painter();
        painter.rect_filled(screen, 9.0, Color32::BLACK);
        let Some(texture) = &self.picture else { return };
        let size = texture.resolution_vec2();
        let shown = Rect::from_center_size(screen.center(), size * (screen.size() / size).min_elem());
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        painter.add(epaint::RectShape::filled(shown, 9.0, Color32::WHITE).with_texture(texture.id(), whole));
        if !self.player.as_ref().is_some_and(Player::playing) && self.grip.is_none() {
            painter.circle_filled(shown.center(), 28.0, ACCENT);
            painter.text(shown.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, PLAY, icons(22.0), ON_ACCENT);
        }
    }

    fn timeline(&mut self, ui: &mut Ui) {
        let (whole, answer) = ui.allocate_exact_size(vec2(ui.available_width(), STRIP), Sense::click_and_drag());
        // The handles stay outside of what they keep.
        let strip = whole.shrink2(vec2(HANDLE, 0.0));
        let x = |time: f64| lerp(strip.x_range(), (time / self.seconds) as f32);
        let (from, to) = (x(self.start), x(self.end));

        if let Some(at) = answer.interact_pointer_pos() {
            let time = (((at.x - strip.left()) / strip.width()) as f64 * self.seconds).clamp(0.0, self.seconds);
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(at).x;
            let grip = *self.grip.get_or_insert_with(|| {
                let (near_start, near_end) = ((origin - from + HANDLE / 2.0).abs(), (origin - to - HANDLE / 2.0).abs());
                match near_start.min(near_end) > 14.0 {
                    true => Grip::Head,
                    false if near_start < near_end => Grip::Start,
                    false => Grip::End,
                }
            });
            self.sure = false;
            let shown = match grip {
                Grip::Start => {
                    self.start = time.min(self.end - SHORTEST).max(0.0);
                    self.start
                }
                Grip::End => {
                    self.end = time.max(self.start + SHORTEST).min(self.seconds);
                    // The last picture that is kept.
                    self.end - 0.02
                }
                Grip::Head => time,
            };
            if let Some(player) = &mut self.player {
                if grip != Grip::Head {
                    player.pause();
                }
                player.seek(shown);
            }
        } else {
            self.grip = None;
        }
        let over = ui.input(|i| i.pointer.hover_pos()).filter(|p| whole.contains(*p));
        if let Some(p) = over
            && ((p.x - from).abs() < 16.0 || (p.x - to).abs() < 16.0)
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        let painter = ui.painter_at(whole);
        painter.rect_filled(strip, 6.0, CARD);
        let width = strip.width() / PICTURES as f32;
        for (i, texture) in self.strip.iter().enumerate() {
            let Some(texture) = texture else { continue };
            let place = Rect::from_min_size(strip.min + vec2(i as f32 * width, 0.0), vec2(width + 0.5, STRIP));
            let size = texture.resolution_vec2();
            let uv = Rect::from_center_size(pos2(0.5, 0.5), place.size() / (size * (place.size() / size).max_elem()));
            painter.image(texture.id(), place, uv, Color32::WHITE);
        }
        let x = |time: f64| lerp(strip.x_range(), (time / self.seconds) as f32);
        let (from, to) = (x(self.start), x(self.end));
        let shade = Color32::from_black_alpha(175);
        painter.rect_filled(whole.with_max_x(from), 0.0, shade);
        painter.rect_filled(whole.with_min_x(to), 0.0, shade);
        for y in [whole.top() + 1.5, whole.bottom() - 1.5] {
            painter.hline(from..=to, y, Stroke::new(3.0, ACCENT));
        }
        let round = |left: bool| {
            let (l, r) = if left { (6, 0) } else { (0, 6) };
            CornerRadius { nw: l, sw: l, ne: r, se: r }
        };
        for (left, handle) in [(true, whole.with_min_x(from - HANDLE).with_max_x(from)), (false, whole.with_min_x(to).with_max_x(to + HANDLE))] {
            painter.rect_filled(handle, round(left), ACCENT);
            painter.vline(handle.center().x, handle.center().y - 9.0..=handle.center().y + 9.0, Stroke::new(2.0, ON_ACCENT));
        }
        if let Some(player) = &self.player {
            let head = x(player.time().clamp(0.0, self.seconds));
            painter.vline(head, whole.y_range(), Stroke::new(4.0, Color32::from_black_alpha(140)));
            painter.vline(head, whole.y_range(), Stroke::new(2.0, TEXT));
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.set_height(36.0);
            let kept = self.end - self.start;
            let now = self.player.as_ref().map_or(self.start, Player::time);
            let size = (self.clip.bytes as f64 / 1e6 * kept / self.seconds).ceil();
            ui.label(RichText::new(clock(now)).font(semibold(14.5)));
            ui.label(RichText::new(format!("Gardé : {} (environ {size} Mo)", clock(kept))).color(WEAK));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.saving.is_some() {
                    ui.label(RichText::new("Enregistrement…").color(WEAK));
                    return;
                }
                let changed = kept < self.seconds - 0.05;
                ui.add_enabled_ui(changed, |ui| {
                    if primary(ui, "Enregistrer une copie").clicked() {
                        self.save(&ctx, false);
                    }
                    // The files of Medal stay as they are.
                    if self.clip.medal {
                        return;
                    }
                    let (text, fill) = if self.sure { ("Effacer l'original ?", DANGER) } else { ("Remplacer l'original", RAISED) };
                    if ui.add(Button::new(text).fill(fill)).clicked() {
                        if self.sure {
                            self.save(&ctx, true);
                        }
                        self.sure = true;
                    }
                });
            });
        });
    }
}
