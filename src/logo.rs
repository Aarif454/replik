//! The logo, drawn by code: a speech bubble (a "réplique") holding a play sign.
//! Also used by build.rs for the icon of the executable.

/// Straight RGBA pixels of a square image. Grey when Replik records nothing.
pub fn draw(size: usize, active: bool) -> Vec<u8> {
    const STEPS: usize = 4;
    let color = if active { [255.0, 107.0, 74.0] } else { [150.0, 154.0, 160.0] };
    let mut out = Vec::with_capacity(size * size * 4);
    for i in 0..size * size {
        let (mut bubble, mut sign) = (0, 0);
        for s in 0..STEPS * STEPS {
            let at = |pixel: usize, step: usize| (pixel as f32 + (step as f32 + 0.5) / STEPS as f32) / size as f32;
            let (x, y) = (at(i % size, s % STEPS), at(i / size, s / STEPS));
            if inside_bubble(x, y) {
                bubble += 1;
                sign += inside_play(x, y) as usize;
            }
        }
        let share = if bubble > 0 { sign as f32 / bubble as f32 } else { 0.0 };
        out.extend(color.map(|c| (c + (255.0 - c) * share).round() as u8));
        out.push((bubble * 255 / (STEPS * STEPS)) as u8);
    }
    out
}

fn inside_bubble(x: f32, y: f32) -> bool {
    // Rounded body, then a tail at the bottom left.
    let (half_w, half_h, r) = (0.46, 0.39, 0.2);
    let (dx, dy) = ((x - 0.5).abs() - (half_w - r), (y - 0.43).abs() - (half_h - r));
    let body = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) <= r;
    let tail = x >= 0.2 && y >= 0.7 && (x - 0.2) + (y - 0.7) * 0.95 <= 0.27;
    body || tail
}

fn inside_play(x: f32, y: f32) -> bool {
    let (left, right, half) = (0.385, 0.68, 0.18);
    x >= left && (y - 0.43).abs() <= half * (right - x) / (right - left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logo_fills_its_square_and_leaves_the_corners_empty() {
        let image = draw(32, true);
        let alpha = |x: usize, y: usize| image[(y * 32 + x) * 4 + 3];
        assert_eq!((image.len(), alpha(0, 0), alpha(31, 31), alpha(16, 14)), (4096, 0, 0, 255));
    }
}
