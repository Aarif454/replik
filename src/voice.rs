//! Cleans the voice of the microphone while a clip is being written: nothing
//! runs during the game. The noise is found by RNNoise, a small neural network.

use std::collections::VecDeque;

use nnnoiseless::DenoiseState;

/// 10 ms.
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// Shorter noises, like a key or a click, do not open the microphone.
const SPEECH: usize = 3;
/// The microphone opens this long before the voice, to keep the start of the words.
const AHEAD: usize = 8;
/// And stays open this long after it, to keep the ends and the short pauses.
const HOLD: usize = 40;
/// After this many frames of pure silence, the network has nothing left to say.
const ASLEEP: usize = 10;
const OPENING: f32 = 1.0 / FRAME as f32;
const CLOSING: f32 = 1.0 / (15 * FRAME) as f32;

#[derive(Clone, Copy, Default)]
pub struct Filter {
    /// Removes the background noise.
    pub clean: bool,
    /// Mutes whatever stays under this level, on the scale of 16-bit samples.
    pub floor: Option<f32>,
}

impl Filter {
    pub fn active(&self) -> bool {
        self.clean || self.floor.is_some()
    }
}

/// Takes stereo in, gives as much stereo out, at the same moments.
pub struct Voice {
    filter: Filter,
    network: Box<DenoiseState<'static>>,
    input: Vec<f32>,
    /// The frame that the network, always one late, is about to give.
    before: Option<Vec<f32>>,
    /// Frames not given yet, and whether each is loud enough.
    waiting: VecDeque<(Vec<f32>, bool)>,
    /// Frames of pure silence in a row, as when the headset is muted.
    silent: usize,
    /// How loud the last frames were, and the loudest that `SPEECH` of them
    /// in a row have been: what opens the microphone.
    levels: [f32; SPEECH],
    loudest: f32,
    /// Frames before the microphone closes.
    open: usize,
    gain: f32,
    ready: VecDeque<f32>,
}

impl Voice {
    pub fn new(filter: Filter) -> Self {
        Self {
            filter,
            network: trained(),
            input: Vec::new(),
            before: None,
            waiting: VecDeque::new(),
            silent: 0,
            levels: [0.0; SPEECH],
            loudest: 0.0,
            open: 0,
            gain: if filter.floor.is_some() { 0.0 } else { 1.0 },
            ready: VecDeque::new(),
        }
    }

    pub fn push(&mut self, stereo: &[i16]) {
        // A microphone plugged into one side of a sound card is not half a voice.
        let silent = |side: usize| stereo.iter().skip(side).step_by(2).all(|s| *s == 0);
        let scale = if silent(0) || silent(1) { 1.0 } else { 0.5 };
        self.input.extend(stereo.chunks_exact(2).map(|s| (s[0] as f32 + s[1] as f32) * scale));
        let input = std::mem::take(&mut self.input);
        let frames = input.chunks_exact(FRAME);
        self.input.extend(frames.remainder());
        frames.for_each(|frame| self.frame(frame));
    }

    /// Only tells how loud the voice is, to compare with `Filter::floor`.
    pub fn measure(&mut self, stereo: &[i16]) -> Option<f32> {
        self.push(stereo);
        let heard = !self.ready.is_empty();
        self.ready.clear();
        heard.then(|| std::mem::take(&mut self.loudest))
    }

    /// Lets the last samples out, once everything has been pushed.
    pub fn finish(&mut self) {
        self.push(&[0; (AHEAD + 3) * FRAME * 2]);
    }

    /// Whether `take` can fill that many samples.
    pub fn ready(&self, samples: usize) -> bool {
        self.ready.len() >= samples / 2
    }

    pub fn take(&mut self, stereo: &mut [i16]) {
        let samples = self.ready.drain(..stereo.len() / 2);
        for (slot, sample) in stereo.chunks_exact_mut(2).zip(samples) {
            slot.fill(sample as i16);
        }
    }

    fn frame(&mut self, frame: &[f32]) {
        let mut clean = vec![0.0; FRAME];
        self.silent = if frame.iter().all(|s| *s == 0.0) { self.silent + 1 } else { 0 };
        // Numbers close to zero make it three times slower.
        if self.silent < ASLEEP {
            self.network.process_frame(&mut clean, frame);
        }
        let Some(before) = self.before.replace(frame.to_vec()) else { return };
        // Judged without its noise, so that a fan never counts as a voice.
        let level = (clean.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt();
        self.levels.rotate_left(1);
        self.levels[SPEECH - 1] = level;
        self.loudest = self.loudest.max(self.levels.iter().copied().fold(f32::MAX, f32::min));
        let loud = self.filter.floor.is_none_or(|floor| level >= floor);
        self.waiting.push_back((if self.filter.clean { clean } else { before }, loud));
        if self.waiting.len() <= AHEAD {
            return;
        }
        let loud: Vec<_> = self.waiting.iter().map(|w| w.1).collect();
        self.open = if loud.windows(SPEECH).any(|w| w.iter().all(|l| *l)) { HOLD } else { self.open.saturating_sub(1) };
        let (frame, _) = self.waiting.pop_front().unwrap();
        for sample in frame {
            self.gain = if self.open > 0 { (self.gain + OPENING).min(1.0) } else { (self.gain - CLOSING).max(0.0) };
            self.ready.push_back(sample * self.gain);
        }
    }
}

/// The whole sound of a microphone as a clip would keep it.
pub fn kept(stereo: &[i16], volume: f32, filter: Filter) -> Vec<i16> {
    let mut sound: Vec<i16> = stereo.iter().map(|s| (*s as f32 * volume) as i16).collect();
    if filter.active() {
        let mut voice = Voice::new(filter);
        voice.push(&sound);
        voice.finish();
        voice.take(&mut sound);
    }
    sound
}

/// The network only tells a breath of air from a voice once it has heard a voice,
/// which may come late in a clip. It gets a second of a made-up vowel first.
fn trained() -> Box<DenoiseState<'static>> {
    const RATE: usize = 100 * FRAME;
    let mut network = DenoiseState::new();
    let (mut frame, mut out) = (vec![0.0; FRAME], vec![0.0; FRAME]);
    let turns = |i: usize, speed: f32| (i as f32 / RATE as f32 * speed * std::f32::consts::TAU).sin();
    for start in (0..RATE).step_by(FRAME) {
        for (i, slot) in (start..).zip(&mut frame) {
            let buzz: f32 = (1..12).map(|h| turns(i, 150.0 * h as f32) / h as f32).sum();
            *slot = buzz * (1.0 + turns(i, 4.0)) * 1500.0;
        }
        network.process_frame(&mut out, &frame);
    }
    // What is left of it must not be heard.
    frame.fill(0.0);
    for _ in 0..ASLEEP {
        network.process_frame(&mut out, &frame);
    }
    network
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = 48_000;

    fn through(filter: Filter, stereo: &[i16]) -> Vec<i16> {
        let mut voice = Voice::new(filter);
        let (mut out, mut block) = (Vec::new(), [0; 2048]);
        for part in stereo.chunks(2048) {
            voice.push(part);
            while voice.ready(2048) {
                voice.take(&mut block);
                out.extend(block);
            }
        }
        voice.finish();
        while out.len() < stereo.len() {
            voice.take(&mut block);
            out.extend(block);
        }
        out
    }

    /// A buzz with a few harmonics, close enough to a held vowel.
    fn vowel(from: usize, to: usize, length: usize, loud: f32) -> Vec<i16> {
        let wave = |i: usize| (1..12).map(|h| (i as f32 * 150.0 * h as f32 * std::f32::consts::TAU / 48_000.0).sin() / h as f32).sum::<f32>();
        (0..length).flat_map(|i| [if (from..to).contains(&i) { (wave(i) * loud) as i16 } else { 0 }; 2]).collect()
    }

    fn level(stereo: &[i16]) -> f32 {
        (stereo.iter().map(|s| (*s as f32).powi(2)).sum::<f32>() / stereo.len() as f32).sqrt()
    }

    #[test]
    fn an_open_microphone_stays_in_time_and_untouched() {
        let sound = vowel(0, SECOND, SECOND / 2048 * 2048, 4000.0);
        assert_eq!(through(Filter::default(), &sound), sound);
    }

    #[test]
    fn silence_is_cut_and_the_voice_kept_whole() {
        let sound = vowel(SECOND, 2 * SECOND, 150 * 1024, 4000.0);
        let out = through(Filter { clean: false, floor: Some(100.0) }, &sound);
        assert_eq!(out.len(), sound.len());
        assert_eq!(out[2 * SECOND..4 * SECOND], sound[2 * SECOND..4 * SECOND]);
        // Too quiet to be meant for the clip.
        let whisper = vowel(SECOND, 2 * SECOND, 150 * 1024, 40.0);
        assert!(through(Filter { clean: false, floor: Some(1000.0) }, &whisper).iter().all(|s| *s == 0));
    }

    #[test]
    fn a_steady_noise_goes_away_and_never_opens_the_microphone() {
        let mut seed = 1u32;
        let noise: Vec<i16> = (0..100 * 1024)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(seed >> 21) as i16 - 1024; 2]
            })
            .collect();
        let clean = through(Filter { clean: true, floor: None }, &noise);
        assert!(level(&clean[SECOND * 2..]) < level(&noise) / 10.0);
        let cut = through(Filter { clean: false, floor: Some(100.0) }, &noise);
        assert!(cut[SECOND * 2..].iter().all(|s| *s == 0));
    }

    #[test]
    fn the_gauge_agrees_with_the_microphone() {
        let sound = vowel(0, SECOND, SECOND, 400.0);
        let mut meter = Voice::new(Filter::default());
        let level = sound.chunks(960).filter_map(|s| meter.measure(s)).fold(0.0, f32::max);
        let cut = |floor| kept(&sound, 1.0, Filter { clean: false, floor: Some(floor) }).iter().all(|s| *s == 0);
        assert!(level > 100.0 && !cut(level * 0.99) && cut(level * 1.01), "{level}");
        assert_eq!(kept(&[100, -100], 2.0, Filter::default()), [200, -200]);
    }

    #[test]
    fn a_microphone_on_one_side_keeps_its_strength() {
        let mut sound = vowel(0, SECOND, 40 * 1024, 4000.0);
        let both = sound.clone();
        sound.iter_mut().skip(1).step_by(2).for_each(|s| *s = 0);
        assert_eq!(through(Filter::default(), &sound), both);
    }
}
