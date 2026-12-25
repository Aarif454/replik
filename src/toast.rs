//! The message that a clip is saved: the logo appears at the top right of the
//! screen, and its frame stretches to make room for the words. Nothing of it
//! exists before a clip, nor a few seconds after.

const CORAL: [f32; 3] = [255.0, 107.0, 74.0];
const LIGHT: [f32; 3] = [241.0, 241.0, 243.0];
const GREY: [f32; 3] = [150.0, 154.0, 160.0];
const DARK: [f32; 3] = [19.0, 20.0, 22.0];

/// Sizes on a screen at 100 %.
const HEIGHT: f32 = 60.0;
/// Room around the message, for its little jump.
const MARGIN: f32 = 6.0;
/// From the edge of the message to its frame.
const PAD: f32 = 10.0;
const LINE: f32 = 3.6;
const SIGN: f32 = HEIGHT - 2.0 * PAD;
/// Where the words start.
const WORDS_AT: f32 = HEIGHT - 8.0;

/// Moments of the show, in seconds.
const OPENS: f32 = 0.28;
const OPENED: f32 = 0.72;
const CLOSES: f32 = 2.6;
const CLOSED: f32 = 2.95;
pub const END: f32 = 3.2;

/// The words, as white on black, one byte per pixel.
pub struct Words {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// What the show looks like at some moment.
#[derive(Debug, PartialEq)]
struct Pose {
    /// From nothing to its full size. It goes a little beyond.
    size: f32,
    opaque: f32,
    /// From the logo alone to the whole message.
    open: f32,
    words: f32,
}

/// Slow, fast, slow.
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Quick at first, goes a little too far and comes back.
fn bounce(t: f32, by: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (by + 1.0) * t.powi(3) + by * t.powi(2)
}

fn pose(time: f32) -> Pose {
    let part = |from: f32, to: f32| (time - from) / (to - from);
    if time < CLOSES {
        Pose {
            size: 0.55 + 0.45 * bounce(part(0.0, OPENS), 1.9),
            opaque: smooth(part(0.0, 0.14)),
            open: bounce(part(OPENS, OPENED), 0.9).max(0.0),
            words: smooth(part(OPENS + 0.16, OPENED)),
        }
    } else {
        Pose {
            size: 1.0 - 0.3 * smooth(part(CLOSED, END)),
            opaque: 1.0 - smooth(part(CLOSED, END)),
            open: 1.0 - smooth(part(CLOSES, CLOSED)),
            words: 1.0 - smooth(part(CLOSES, CLOSES + 0.16)),
        }
    }
}

/// Whether the picture stays the same for now.
pub fn still(time: f32) -> bool {
    (OPENED..CLOSES).contains(&time)
}

/// Width of the message once it is open.
fn whole(words: &Words, scale: f32) -> f32 {
    WORDS_AT + words.width as f32 / scale + PAD + LINE + 12.0
}

/// Size in pixels of the picture for these words.
pub fn size(words: &Words, scale: f32) -> (usize, usize) {
    let width = whole(words, scale) + 2.0 * MARGIN;
    // The frame opens a little too wide before it settles.
    (((width * 1.04) * scale).ceil() as usize, ((HEIGHT + 2.0 * MARGIN) * scale).ceil() as usize)
}

/// Distance to a rectangle with round corners, negative inside.
fn rounded(x: f32, y: f32, half: (f32, f32), r: f32) -> f32 {
    let (dx, dy) = (x.abs() - (half.0 - r), y.abs() - (half.1 - r));
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// Distance to the play sign, negative inside.
fn play(x: f32, y: f32, size: f32) -> f32 {
    let r = 0.045 * size;
    let points = [(-0.125, -0.156), (0.16, 0.0), (-0.125, 0.156)].map(|(x, y)| (x * size, y * size));
    let (mut near, mut inside) = (f32::MAX, true);
    for i in 0..3 {
        let ((x1, y1), (x2, y2)) = (points[i], points[(i + 1) % 3]);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let t = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        near = near.min((x - x1 - t * dx).hypot(y - y1 - t * dy));
        inside &= (x - x1) * dy - (y - y1) * dx <= 0.0;
    }
    if inside { -near - r } else { near - r }
}

/// Draws one moment as premultiplied BGRA, the format that Windows wants.
/// `good`: grey instead of coral when the clip could not be saved.
pub fn paint(out: &mut [u8], words: &Words, scale: f32, time: f32, good: bool) {
    let (width, height) = size(words, scale);
    let pose = pose(time);
    let sign = if good { CORAL } else { GREY };
    let wide = HEIGHT + (whole(words, scale) - HEIGHT) * pose.open;
    // The right side stays in place: the message opens towards the left.
    let right = width as f32 / scale - MARGIN;
    let middle = (right - wide / 2.0, HEIGHT / 2.0 + MARGIN);
    // It grows around the logo it starts with.
    let anchor = (right - HEIGHT / 2.0, middle.1);
    let left = -wide / 2.0;
    let half = (wide / 2.0 - PAD, SIGN / 2.0);
    let arm = SIGN * 0.33;
    let words_left = left + WORDS_AT + (1.0 - pose.words) * 10.0;
    for (i, pixel) in out.chunks_exact_mut(4).enumerate().take(width * height) {
        let (px, py) = ((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
        let x = (px / scale - anchor.0) / pose.size + anchor.0 - middle.0;
        let y = (py / scale - anchor.1) / pose.size;
        // One pixel of blur on the edges.
        let share = |distance: f32| (0.5 - distance * scale * pose.size).clamp(0.0, 1.0);
        let back = share(rounded(x, y, (wide / 2.0, HEIGHT / 2.0), 14.0));
        if back == 0.0 || pose.opaque == 0.0 {
            pixel.fill(0);
            continue;
        }
        let mut color = DARK;
        let mut cover = |over: [f32; 3], share: f32| {
            color.iter_mut().zip(over).for_each(|(c, o)| *c += (o - *c) * share);
        };
        let ring = rounded(x, y, half, SIGN * 0.15).max(-rounded(x, y, (half.0 - LINE, half.1 - LINE), SIGN * 0.09));
        let gaps = (half.0 - arm - x.abs()).max(half.1 - arm - y.abs());
        cover(LIGHT, share(ring.max(gaps)));
        cover(sign, share(play(x - left - HEIGHT / 2.0, y, SIGN)));
        if pose.words > 0.0 {
            let column = ((x - words_left) * scale).floor();
            let line = (y * scale + words.height as f32 / 2.0).floor();
            // Never over the frame that is still opening.
            let room = x < half.0 - LINE - 2.0;
            if room && column >= 0.0 && line >= 0.0 && column < words.width as f32 && line < words.height as f32 {
                let at = line as usize * words.width + column as usize;
                cover(LIGHT, words.pixels[at] as f32 / 255.0 * pose.words);
            }
        }
        let alpha = back * pose.opaque * 0.94;
        pixel.copy_from_slice(&[color[2] * alpha, color[1] * alpha, color[0] * alpha, 255.0 * alpha].map(|c| c.round() as u8));
    }
}

#[cfg(windows)]
pub use screen::show;

#[cfg(windows)]
mod screen {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, Result, w};

    use super::*;

    /// The last message asked: it takes the place of the one before.
    static LAST: AtomicU32 = AtomicU32::new(0);

    /// Shows the message on the screen where `near` is, without waiting.
    pub fn show(text: &str, good: bool, near: isize) {
        let (text, turn) = (text.to_string(), LAST.fetch_add(1, Relaxed) + 1);
        let _ = std::thread::Builder::new().name("message".into()).spawn(move || {
            if let Err(e) = unsafe { run(&text, good, HWND(near as _), turn) } {
                crate::log!("message impossible : {e}");
            }
        });
    }

    /// A picture in memory that Windows can draw into.
    struct Canvas {
        context: HDC,
        bitmap: HBITMAP,
        before: HGDIOBJ,
        bits: *mut u8,
        length: usize,
    }

    impl Canvas {
        unsafe fn new(width: usize, height: usize) -> Result<Self> {
            unsafe {
                let mut about = BITMAPINFO::default();
                about.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let bitmap = CreateDIBSection(None, &about, DIB_RGB_COLORS, &mut bits, None, 0)?;
                let context = CreateCompatibleDC(None);
                let before = SelectObject(context, bitmap.into());
                Ok(Self { context, bitmap, before, bits: bits as _, length: width * height * 4 })
            }
        }

        fn pixels(&mut self) -> &mut [u8] {
            unsafe {
                let _ = GdiFlush();
                std::slice::from_raw_parts_mut(self.bits, self.length)
            }
        }
    }

    impl Drop for Canvas {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.context, self.before);
                let _ = DeleteDC(self.context);
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }

    pub unsafe fn write(text: &str, scale: f32) -> Result<Words> {
        unsafe {
            let font = CreateFontW(
                -(17.0 * scale).round() as i32, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI Semibold"),
            );
            let letters: Vec<u16> = HSTRING::from(text).to_vec();
            let mut room = SIZE::default();
            let measure = CreateCompatibleDC(None);
            let before = SelectObject(measure, font.into());
            let _ = GetTextExtentPoint32W(measure, &letters, &mut room);
            SelectObject(measure, before);
            let _ = DeleteDC(measure);
            let (width, height) = (room.cx.max(1) as usize, room.cy.max(1) as usize);
            let result = Canvas::new(width, height).map(|mut canvas| {
                let before = SelectObject(canvas.context, font.into());
                SetBkMode(canvas.context, TRANSPARENT);
                SetTextColor(canvas.context, COLORREF(0xFFFFFF));
                let _ = TextOutW(canvas.context, 0, 0, &letters);
                SelectObject(canvas.context, before);
                Words { width, height, pixels: canvas.pixels().chunks_exact(4).map(|p| p[1]).collect() }
            });
            let _ = DeleteObject(font.into());
            result
        }
    }

    unsafe extern "system" fn quiet(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    unsafe fn run(text: &str, good: bool, near: HWND, turn: u32) -> Result<()> {
        unsafe {
            let monitor = MonitorFromWindow(near, MONITOR_DEFAULTTOPRIMARY);
            let mut about = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut about).ok()?;
            let (mut dpi, mut same) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            let scale = dpi as f32 / 96.0;
            let words = write(text, scale)?;
            let (width, height) = super::size(&words, scale);
            let mut canvas = Canvas::new(width, height)?;

            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(quiet),
                hInstance: instance.into(),
                lpszClassName: w!("Replik message"),
                ..Default::default()
            };
            RegisterClassW(&class);
            // Seen above the game, but the mouse and the keyboard ignore it.
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let gap = (18.0 * scale) as i32;
            let at = POINT { x: about.rcMonitor.right - width as i32 - gap, y: about.rcMonitor.top + gap };
            let (w, h) = (width as i32, height as i32);
            let window = CreateWindowExW(style, w!("Replik message"), w!(""), WS_POPUP, at.x, at.y, w, h, None, None, Some(instance.into()), None)?;
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let (start, mut shown, mut settled) = (Instant::now(), false, false);
            loop {
                let time = start.elapsed().as_secs_f32();
                if time >= END || LAST.load(Relaxed) != turn {
                    break;
                }
                if !(settled && still(time)) {
                    settled = still(time);
                    paint(canvas.pixels(), &words, scale, time, good);
                    let (size, origin) = (SIZE { cx: w, cy: h }, POINT::default());
                    let done = UpdateLayeredWindow(
                        window, None, Some(&at), Some(&size), Some(canvas.context), Some(&origin), COLORREF(0), Some(&blend), ULW_ALPHA,
                    );
                    if let Err(e) = done {
                        let _ = DestroyWindow(window);
                        return Err(e);
                    }
                    if !shown {
                        shown = true;
                        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                    }
                }
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                if settled {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }
                // About sixty pictures per second, in step with the screen.
                let drawn = Instant::now();
                while drawn.elapsed() < Duration::from_millis(11) {
                    if DwmFlush().is_err() || drawn.elapsed() < Duration::from_millis(1) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
            DestroyWindow(window)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Words {
        Words { width: 120, height: 20, pixels: vec![255; 2400] }
    }

    #[test]
    fn the_show_starts_and_ends_with_nothing() {
        let words = words();
        let (width, height) = size(&words, 1.0);
        let mut out = vec![9; width * height * 4];
        let seen = |out: &mut Vec<u8>, time| {
            paint(out, &words, 1.0, time, true);
            // Premultiplied: no colour may be above the opacity.
            assert!(out.chunks_exact(4).all(|p| p[..3].iter().all(|c| *c <= p[3])), "{time}");
            // The widest line.
            out[height / 2 * width * 4..][..width * 4].chunks_exact(4).filter(|p| p[3] > 128).count()
        };
        assert_eq!((seen(&mut out, 0.0), seen(&mut out, END)), (0, 0));
        let (logo, whole) = (seen(&mut out, OPENS), seen(&mut out, 1.5));
        assert!((58..=63).contains(&logo) && whole > logo + 120, "{logo} {whole}");
        // Even when it opens a little too far, it stays inside the picture.
        for i in 0..64 {
            seen(&mut out, i as f32 * 0.05);
            let edge = |x: usize| (0..height).all(|y| out[(y * width + x) * 4 + 3] == 0);
            assert!(edge(0) && edge(width - 1), "{i}");
        }
    }

    #[test]
    fn nothing_jumps_between_two_moments() {
        for i in 0..320 {
            let (a, b) = (pose(i as f32 * 0.01), pose(i as f32 * 0.01 + 0.001));
            let far = |a: f32, b: f32| (a - b).abs() > 0.05;
            assert!(!far(a.size, b.size) && !far(a.opaque, b.opaque) && !far(a.open, b.open) && !far(a.words, b.words), "{i}");
        }
        assert_eq!(pose(1.5), Pose { size: 1.0, opaque: 1.0, open: 1.0, words: 1.0 });
    }
}
