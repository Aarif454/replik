//! The sound that tells that a clip is saved: the one of Replik, or a file of the
//! user, converted once and for all when it is chosen.

const OURS: &[u8] = include_bytes!("chime.wav");
/// Longest sound kept, in seconds.
const LONGEST: usize = 5;

#[derive(Debug, PartialEq)]
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl Sound {
    /// Reads a WAV file, only in the format that `wav` writes.
    pub fn read(data: &[u8]) -> Option<Self> {
        let number = |at: usize, size: usize| {
            let bytes = data.get(at..at + size)?;
            Some(bytes.iter().rev().fold(0u32, |n, b| n << 8 | *b as u32))
        };
        if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
            return None;
        }
        let (mut at, mut format) = (12, None);
        loop {
            let (name, size) = (data.get(at..at + 4)?, number(at + 4, 4)? as usize);
            let start = at + 8;
            match name {
                b"fmt " => {
                    let plain = number(start, 2)? == 1 && number(start + 14, 2)? == 16;
                    let channels = number(start + 2, 2)? as u16;
                    format = Some((channels, number(start + 4, 4)?)).filter(|f| plain && f.0 > 0 && f.1 > 0);
                }
                b"data" => {
                    let (channels, rate) = format?;
                    let data = &data[start..data.len().min(start.checked_add(size)?)];
                    let samples = data.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])).collect();
                    return Some(Self { rate, channels, samples });
                }
                _ => {}
            }
            at = start.checked_add(size.next_multiple_of(2))?;
        }
    }

    pub fn wav(&self) -> Vec<u8> {
        let size = self.samples.len() as u32 * 2;
        let mut out = Vec::with_capacity(44 + size as usize);
        let frame = self.channels as u32 * 2;
        out.extend(b"RIFF");
        out.extend((36 + size).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend([1, self.channels].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([self.rate, self.rate * frame].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([frame as u16, 16].iter().flat_map(|v| v.to_le_bytes()));
        out.extend(b"data");
        out.extend(size.to_le_bytes());
        out.extend(self.samples.iter().flat_map(|s| s.to_le_bytes()));
        out
    }

    fn scale(&mut self, by: f32) {
        self.samples.iter_mut().for_each(|s| *s = (*s as f32 * by).round() as i16);
    }

    /// How loud the loudest twentieth of a second is.
    fn loudness(&self) -> f32 {
        let piece = (self.rate as usize * self.channels as usize / 20).max(1);
        let power = |s: &[i16]| s.iter().map(|s| (*s as f32).powi(2)).sum::<f32>() / piece as f32;
        self.samples.chunks(piece).map(power).fold(0.0, f32::max).sqrt()
    }

    /// Without its silent start, not too long, and as loud as the one of Replik:
    /// the volume chosen by the user then suits any sound.
    pub fn ready(mut self) -> Option<Self> {
        let channels = self.channels as usize;
        let peak = |s: &[i16]| s.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        let highest = peak(&self.samples);
        if highest < 30 {
            return None;
        }
        let start = self.samples.chunks(channels).position(|f| peak(f) > highest / 50)?;
        self.samples.drain(..start * channels);
        let most = LONGEST * self.rate as usize * channels;
        if self.samples.len() > most {
            self.samples.truncate(most);
            let fade = self.rate as usize / 3 * channels;
            for (i, s) in self.samples[most - fade..].iter_mut().enumerate() {
                *s = (*s as f32 * (1.0 - i as f32 / fade as f32)) as i16;
            }
        }
        let target = Self::read(OURS)?.loudness();
        let most = i16::MAX as f32 / highest as f32;
        self.scale((target / self.loudness().max(1.0)).min(most));
        Some(self)
    }
}

/// The ear hears proportions, hence the square. Even at its highest, the sound
/// stays below the file, which is loud.
fn strength(volume: u32) -> f32 {
    (volume.min(100) as f32 / 100.0 * 0.8).powi(2)
}

#[cfg(windows)]
pub use play::*;

#[cfg(windows)]
mod play {
    use std::path::{Path, PathBuf};

    use windows::Win32::Media::Audio::{PlaySoundA, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    use windows::core::PCSTR;

    use super::*;

    fn path() -> PathBuf {
        crate::system::data_folder().join("son.wav")
    }

    /// Plays the sound without waiting for its end. `chosen`: the one of the user.
    pub fn play(chosen: bool, volume: u32) {
        if volume == 0 {
            return;
        }
        std::thread::spawn(move || {
            let own = if chosen { std::fs::read(path()).ok().and_then(|d| Sound::read(&d)) } else { None };
            let Some(mut sound) = own.or_else(|| Sound::read(OURS)) else { return };
            sound.scale(strength(volume));
            sound.play();
        });
    }

    impl Sound {
        /// Until its end, or until another one.
        pub fn play(&self) {
            let data = self.wav();
            unsafe {
                let _ = PlaySoundA(PCSTR(data.as_ptr()), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT);
            }
        }
    }

    /// Stops the sound being played.
    pub fn hush() {
        unsafe {
            let _ = PlaySoundA(PCSTR::null(), None, Default::default());
        }
    }

    /// Keeps a copy of this sound: the file of the user can then go away.
    pub fn choose(file: &Path) -> Result<(), String> {
        let sound = crate::recode::sound(file, LONGEST as f64 + 5.0).map_err(|_| "Windows ne sait pas lire ce fichier")?;
        let sound = sound.ready().ok_or("ce fichier ne contient aucun son")?;
        let partial = path().with_extension("part");
        std::fs::create_dir_all(crate::system::data_folder())
            .and_then(|_| std::fs::write(&partial, sound.wav()))
            .and_then(|_| std::fs::rename(&partial, path()))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, channels: u16, seconds: f32, height: f32) -> Sound {
        let count = (rate as f32 * seconds) as usize * channels as usize;
        let wave = |i: usize| ((i / channels as usize) as f32 * 0.1).sin() * height;
        Sound { rate, channels, samples: (0..count).map(|i| wave(i) as i16).collect() }
    }

    #[test]
    fn what_is_written_is_read_back() {
        let sound = tone(48000, 2, 0.1, 900.0);
        assert_eq!(Sound::read(&sound.wav()), Some(sound));
        assert!(Sound::read(OURS).is_some_and(|s| s.samples.len() > 1000));
    }

    #[test]
    fn damaged_files_are_refused() {
        let good = tone(44100, 1, 0.01, 900.0).wav();
        for end in 0..44 {
            assert_eq!(Sound::read(&good[..end]), None);
        }
        // Cut in the middle: what is there is played.
        assert!(Sound::read(&good[..100]).is_some());
        let mut huge = good.clone();
        huge[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(Sound::read(&huge), None);
        assert_eq!(Sound::read(b"ID3 un mp3"), None);
    }

    #[test]
    fn any_sound_becomes_as_loud_as_ours() {
        let target = Sound::read(OURS).unwrap().loudness();
        for height in [300.0, 30000.0] {
            let ready = tone(48000, 2, 1.0, height).ready().unwrap();
            assert!((ready.loudness() / target - 1.0).abs() < 0.05, "{height}");
        }
        let long = tone(8000, 1, 9.0, 9000.0).ready().unwrap();
        assert!(long.samples.len() == 40000 && long.samples.last().unwrap().abs() < 10);
        assert_eq!(tone(8000, 1, 1.0, 0.0).ready(), None);
        let late = Sound { samples: [vec![0; 8000], tone(8000, 1, 0.1, 9000.0).samples].concat(), ..tone(8000, 1, 0.0, 0.0) };
        assert!(late.ready().unwrap().samples.len() <= 800);
    }

    #[test]
    fn the_middle_of_the_slider_is_quiet() {
        let percents = [0, 50, 100, 400].map(|v| (strength(v) * 100.0).round() as u32);
        assert_eq!(percents, [0, 16, 64, 64]);
    }
}
