//! Puts the audio of one source on the common clock. Sources start late, stop
//! talking or drift; whatever is missing comes out as silence.

use std::collections::VecDeque;

/// Small timing jitter is ignored, otherwise every packet would click.
const TOLERANCE: i64 = 48_000 / 20;

#[derive(Default)]
pub struct Timeline {
    /// Position of the first stored frame.
    start: i64,
    /// Interleaved stereo.
    data: VecDeque<i16>,
}

impl Timeline {
    fn end(&self) -> i64 {
        self.start + self.data.len() as i64 / 2
    }

    /// Stores stereo frames captured at `position`, or right after the previous
    /// ones when the position is unknown.
    pub fn place(&mut self, position: Option<i64>, frames: &[i16]) {
        let end = self.end();
        let mut frames = frames;
        match position {
            Some(p) if self.data.is_empty() && (p - end).abs() > TOLERANCE => self.start = p,
            Some(p) if p - end > TOLERANCE => {
                self.data.extend(std::iter::repeat_n(0, (p - end) as usize * 2));
            }
            Some(p) if end - p > TOLERANCE => {
                frames = &frames[frames.len().min((end - p) as usize * 2)..];
            }
            _ => {}
        }
        self.data.extend(frames);
    }

    /// Reads the frames starting at `position` and forgets everything before their end.
    pub fn take(&mut self, position: i64, out: &mut [i16]) {
        out.fill(0);
        let count = out.len() as i64 / 2;
        let stale = (position - self.start).clamp(0, self.data.len() as i64 / 2);
        self.data.drain(..stale as usize * 2);
        self.start += stale;
        let skip = (self.start - position).max(0);
        if skip < count {
            let ready = ((count - skip) * 2).min(self.data.len() as i64) as usize;
            for (slot, value) in out[skip as usize * 2..].iter_mut().zip(self.data.drain(..ready)) {
                *slot = value;
            }
            self.start += ready as i64 / 2;
        }
        if self.data.is_empty() {
            self.start = self.start.max(position + count);
        }
    }
}

/// Adds the sources up. Loud ones together would crackle: the peaks are bent
/// instead of being cut.
pub fn mix(sources: &[&[i16]], out: &mut [i16]) {
    const KNEE: f32 = 26_000.0;
    const ROOM: f32 = 32_767.0 - KNEE;
    for (i, slot) in out.iter_mut().enumerate() {
        let sum: i32 = sources.iter().map(|s| s[i] as i32).sum();
        let loud = sum.unsigned_abs() as f32;
        *slot = if loud <= KNEE {
            sum as i16
        } else {
            ((KNEE + ROOM * ((loud - KNEE) / ROOM).tanh()) as i16) * sum.signum() as i16
        };
    }
}

/// Undoes the slider of the Windows volume mixer. Under 2 % there is nothing
/// left worth amplifying.
pub fn makeup(slider: Option<f32>) -> f32 {
    slider.filter(|v| *v >= 0.02).map_or(1.0, |v| 1.0 / v)
}

/// How much of each speaker goes to the left and right of the clip. Windows can
/// do it too, but it divides a stereo game by five on a 7.1 headset.
pub fn downmix(channels: u16, mask: u32) -> Vec<[f32; 2]> {
    const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let mut speakers = (0..32).map(|bit| 1u32 << bit).filter(|bit| mask & bit != 0);
    (0..channels)
        .map(|i| match (channels, speakers.next()) {
            (1, _) => [1.0, 1.0],
            // Without a layout, the first two channels are left and right.
            (_, None) => [(i == 0) as u8 as f32, (i == 1) as u8 as f32],
            (_, Some(speaker)) => match speaker {
                0x1 => [1.0, 0.0],
                0x2 => [0.0, 1.0],
                0x4 | 0x100 => [SIDE, SIDE],
                0x10 | 0x40 | 0x200 => [SIDE, 0.0],
                0x20 | 0x80 | 0x400 => [0.0, SIDE],
                _ => [0.0, 0.0],
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(from: i16, n: i16) -> Vec<i16> {
        (from..from + n).flat_map(|v| [v, v]).collect()
    }

    fn read(t: &mut Timeline, position: i64, n: usize) -> Vec<i16> {
        let mut out = vec![-1; n * 2];
        t.take(position, &mut out);
        out.chunks(2).map(|c| c[0]).collect()
    }

    #[test]
    fn jitter_does_not_cut_the_sound() {
        let mut t = Timeline::default();
        t.place(Some(10_000), &stereo(1, 100));
        t.place(Some(10_130), &stereo(101, 100));
        assert_eq!(read(&mut t, 10_000, 200), (1..=200).collect::<Vec<_>>());
    }

    #[test]
    fn silence_fills_the_gaps() {
        let mut t = Timeline::default();
        t.place(Some(10_000), &stereo(1, 10));
        t.place(Some(20_000), &stereo(50, 10));
        assert_eq!(read(&mut t, 9_995, 20), [0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 0, 0, 0, 0]);
        assert_eq!(read(&mut t, 19_998, 5), [0, 0, 50, 51, 52]);
    }

    #[test]
    fn late_or_missing_sound_never_shifts_the_rest() {
        let mut t = Timeline::default();
        assert_eq!(read(&mut t, 0, 5000), vec![0; 5000]);
        t.place(Some(100_000), &stereo(7, 3));
        assert_eq!(read(&mut t, 50_000, 4), [0; 4]);
        assert_eq!(read(&mut t, 100_000, 4), [7, 8, 9, 0]);
        t.place(None, &stereo(20, 2));
        assert_eq!(read(&mut t, 100_004, 3), [20, 21, 0]);
    }

    #[test]
    fn a_game_turned_down_is_brought_back_to_its_own_level() {
        assert_eq!((makeup(Some(0.25)), makeup(Some(1.0))), (4.0, 1.0));
        assert_eq!((makeup(Some(0.0)), makeup(None)), (1.0, 1.0));
    }

    #[test]
    fn loud_sources_together_are_bent_and_not_cut() {
        let mut out = [0; 4];
        mix(&[&[100, 20_000, -30_000, 32_767], &[-40, 5_000, -30_000, 32_767]], &mut out);
        assert_eq!(out[..2], [60, 25_000]);
        assert!(out[2] < -30_000 && out[3] > 30_000);
    }

    #[test]
    fn a_stereo_game_keeps_its_level_on_any_speakers() {
        for (channels, mask) in [(2, 0x3), (6, 0x60f), (6, 0x3f), (8, 0x63f), (2, 0)] {
            let mix = downmix(channels, mask);
            assert_eq!((mix.len(), mix[0], mix[1]), (channels as usize, [1.0, 0.0], [0.0, 1.0]));
        }
        assert_eq!(downmix(1, 0x4), [[1.0, 1.0]]);
    }
}
