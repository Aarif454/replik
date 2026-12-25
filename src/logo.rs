//! The logo, drawn by code: a play sign in the middle of a viewfinder. Also used
//! by build.rs for the icon of the executable.

const CORAL: [f32; 3] = [255.0, 107.0, 74.0];
const LIGHT: [f32; 3] = [241.0, 241.0, 243.0];
const GREY: [f32; 3] = [150.0, 154.0, 160.0];
const DARK: [f32; 3] = [28.0, 30.0, 33.0];

/// Straight RGBA pixels of a square image. Without `tile`, the logo alone, for a
/// dark background. With it, a dark square behind makes it readable anywhere.
/// The play sign is grey when Replik records nothing.
pub fn draw(size: usize, active: bool, tile: bool) -> Vec<u8> {
    const STEPS: usize = 6;
    // Next to the clock, thin lines would melt.
    let small = size <= 32;
    let scale = if !tile { 0.98 } else if small { 0.82 } else { 0.62 };
    let line = if small { 0.13 } else { 0.095 };
    let sign = if active { CORAL } else { GREY };
    let mut out = Vec::with_capacity(size * size * 4);
    for i in 0..size * size {
        let (mut sum, mut count) = ([0.0f32; 3], 0);
        for s in 0..STEPS * STEPS {
            let at = |pixel: usize, step: usize| (pixel as f32 + (step as f32 + 0.5) / STEPS as f32) / size as f32 - 0.5;
            let (x, y) = (at(i % size, s % STEPS), at(i / size, s / STEPS));
            let (u, v) = (x / scale, y / scale);
            let color = if play(u, v) {
                sign
            } else if corners(u, v, line) {
                LIGHT
            } else if tile && rounded(x, y, 0.49, 0.22) {
                DARK
            } else {
                continue;
            };
            sum.iter_mut().zip(color).for_each(|(a, b)| *a += b);
            count += 1;
        }
        out.extend(sum.map(|c| (c / count.max(1) as f32).round() as u8));
        out.push((count * 255 / (STEPS * STEPS)) as u8);
    }
    out
}

/// A square around the origin, with round corners.
fn rounded(x: f32, y: f32, half: f32, r: f32) -> bool {
    let (dx, dy) = (x.abs() - (half - r), y.abs() - (half - r));
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) <= r
}

/// The edge of the square, cut in the middle of each side.
fn corners(x: f32, y: f32, line: f32) -> bool {
    let gap = 0.17;
    x.abs() > gap && y.abs() > gap && rounded(x, y, 0.5, 0.15) && !rounded(x, y, 0.5 - line, 0.15 - line * 0.7)
}

/// A triangle whose corners are slightly round.
fn play(x: f32, y: f32) -> bool {
    let r = 0.045;
    let (a, b, c) = ((-0.17 + r, -0.235 + r * 1.75), (0.25 - r * 2.0, 0.0), (-0.17 + r, 0.235 - r * 1.75));
    let edge = |(x1, y1): (f32, f32), (x2, y2): (f32, f32)| {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let t = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((x - x1 - t * dx).hypot(y - y1 - t * dy), (x - x1) * dy - (y - y1) * dx)
    };
    let edges = [edge(a, b), edge(b, c), edge(c, a)];
    edges.iter().all(|e| e.1 <= 0.0) || edges.iter().any(|e| e.0 <= r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_fills_its_square_and_leaves_the_corners_empty() {
        for tile in [true, false] {
            let image = draw(64, true, tile);
            let pixel = |x: usize, y: usize| &image[(y * 64 + x) * 4..][..4];
            assert_eq!(image.len(), 64 * 64 * 4);
            assert_eq!(pixel(0, 0)[3], 0);
            assert_eq!(pixel(32, 32), [255, 107, 74, 255]);
            // Between two corners: the background.
            assert_eq!(pixel(32, 3)[3] > 0, tile);
        }
    }
}
