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
}
