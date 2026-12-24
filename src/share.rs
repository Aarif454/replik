//! Makes a light copy of a clip, that fits in a given size. Only the full sound
//! is kept, since nobody chooses a track in a conversation.

use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::clip::{AUDIO_FRAME, AUDIO_RATE};
use crate::cut::{self, Data, Piece, Progress, Recode, Stored};
use crate::mp4::{Codec, Sample};

/// Compresses the full sound of a clip again. The first packet only prepares the
/// decoder, and the sound of the first original one is lost.
pub type Resound = fn(&Path, u32) -> io::Result<Vec<Vec<u8>>>;

#[derive(Debug, PartialEq)]
pub struct Plan {
    pub height: u32,
    pub fps: u32,
    pub video: u32,
    /// `None` keeps the sound as it is.
    pub sound: Option<u32>,
}

/// Best picture first: fewer pixels look better than many blurry ones.
const PICTURES: [(u32, u32); 6] = [(1440, 60), (1080, 60), (720, 60), (720, 30), (540, 30), (480, 30)];
/// Bits needed for each pixel of a game to look right, then to be bearable.
const GOOD: f64 = 0.045;
const BEARABLE: f64 = 0.028;

/// How to make `seconds` of video fit in `limit` bytes. `None` when it would be ugly.
pub fn plan(seconds: f64, height: u32, fps: u32, limit: u64) -> Option<Plan> {
    // Encoders go up to a tenth over what they are asked, and trying again takes
    // as long as the first time.
    let total = limit as f64 * 0.86 * 8.0 / seconds.max(0.1);
    let sound = if total > 3e6 { None } else { Some(96_000) };
    let video = total - sound.unwrap_or(200_000) as f64;
    let bits = |(h, f): (u32, u32)| video / (h as f64 * h as f64 * 16.0 / 9.0 * f as f64);
    let mut sizes: Vec<_> = PICTURES.iter().map(|&(h, f)| (h.min(height), f.min(fps))).collect();
    sizes.dedup();
    let last = *sizes.last()?;
    let chosen = sizes.into_iter().find(|&s| bits(s) >= GOOD).or((bits(last) >= BEARABLE).then_some(last))?;
    Some(Plan { height: chosen.0, fps: chosen.1, video: video.min(50e6) as u32, sound })
}

/// For a copy that only loses its separate sounds.
pub const NO_LIMIT: u64 = 1 << 50;

/// Which pictures to keep for a lower rate.
fn thin(times: &[f64], fps: u32) -> Vec<bool> {
    let step = 1.0 / fps as f64;
    let mut due = f64::MIN;
    let keep = |t: &f64| {
        // Half a source picture of tolerance: recorded times are never even.
        let kept = *t >= due - 0.004;
        if kept {
            due = if *t > due + step { t + step } else { due + step };
        }
        kept
    };
    times.iter().map(keep).collect()
}

fn lighter(from: &Path, video: &Stored, sound: Option<&Stored>, plan: &Plan, recode: Recode, resound: Resound, progress: &Arc<Progress>) -> io::Result<Vec<Stored>> {
    let Codec::H264 { width, height, .. } = video.track.codec else { return Err(io::ErrorKind::Other.into()) };
    let times = video.times();
    let count = video.track.samples.len();
    let keep = thin(&times[..count], plan.fps);
    let out_height = plan.height.min(height as u32) & !1;
    let out_width = (width as f64 * out_height as f64 / height as f64 / 2.0).round() as u32 * 2;
    let piece = Piece {
        first: times[0],
        count,
        width: width as u32,
        height: height as u32,
        size: (out_width, out_height),
        fps: plan.fps,
        bitrate: plan.video,
        keep: Some(keep.clone()),
        progress: progress.clone(),
    };
    let redone = recode(from, &piece)?;
    let mut kept: Vec<f64> = times[..count].iter().zip(&keep).filter(|(_, k)| **k).map(|(t, _)| *t).collect();
    if redone.packets.len() != kept.len() {
        return Err(io::Error::other("il manque des images"));
    }
    kept.push(times[count]);
    let scale = video.track.timescale as f64;
    let ticks = |t: f64| ((t - times[0]) * scale).round() as u32;
    let mut picture = video.clone();
    picture.track.codec =
        Codec::H264 { width: out_width as u16, height: out_height as u16, sps: redone.sets.sps, pps: redone.sets.pps };
    picture.track.samples = redone
        .packets
        .iter()
        .zip(kept.windows(2))
        .map(|((key, data), t)| Sample { size: data.len() as u32, duration: (ticks(t[1]) - ticks(t[0])).max(1), key: *key })
        .collect();
    picture.data = redone.packets.into_iter().map(|(_, data)| Data::New(data)).collect();
    let mut out = vec![picture];
    let Some(sound) = sound else { return Ok(out) };
    let mut sound = sound.clone();
    if let Some(bitrate) = plan.sound {
        let packets = resound(from, bitrate)?;
        sound.track.codec = Codec::Aac { config: vec![0x11, 0x90], channels: 2, rate: AUDIO_RATE, bitrate };
        sound.track.start_ms += AUDIO_FRAME as u64 * 1000 / AUDIO_RATE as u64;
        let packets = packets.into_iter().skip(1);
        (sound.track.samples, sound.data) = packets
            .map(|p| (Sample { size: p.len() as u32, duration: AUDIO_FRAME, key: true }, Data::New(p)))
            .unzip();
    }
    if !sound.data.is_empty() {
        out.push(sound);
    }
    Ok(out)
}

/// Length of the longest clip that can weigh `limit` bytes, in seconds.
pub fn longest(limit: u64) -> u32 {
    (1..=3600).take_while(|&s| plan(s as f64, 1080, 60, limit).is_some()).last().unwrap_or(0)
}

/// Writes in `to` a copy of `from` that weighs less than `limit` bytes.
pub fn lighten(from: &Path, to: &Path, limit: u64, recode: Recode, resound: Resound, progress: &Arc<Progress>) -> io::Result<()> {
    let mut source = File::open(from)?;
    let tracks = cut::read(&mut source)?;
    let (video, sound) = (&tracks[0], tracks.get(1));
    let room = limit / 100 * 98;
    let weight = |s: &Stored| s.track.samples.iter().map(|s| s.size as u64 + 16).sum::<u64>();
    if weight(video) + sound.map_or(0, weight) < room {
        let kept: Vec<_> = tracks.iter().take(2).cloned().collect();
        return cut::write(source, to, &kept);
    }
    let Codec::H264 { height, .. } = video.track.codec else { return Err(io::ErrorKind::Other.into()) };
    let seconds = video.times().last().copied().unwrap_or(0.0);
    let fps = cut::rate(&video.track);
    let too_long = || io::Error::other("il est trop long pour cette taille, coupe-le d'abord");
    let mut plan = plan(seconds, height as u32, fps, limit).ok_or_else(too_long)?;
    for _ in 0..3 {
        let kept = lighter(from, video, sound, &plan, recode, resound, progress)?;
        cut::write(File::open(from)?, to, &kept)?;
        let size = fs::metadata(to)?.len();
        if size < room {
            return Ok(());
        }
        // The encoder went over what it was asked.
        plan.video = (plan.video as f64 * room as f64 / size as f64 * 0.93) as u32;
    }
    let _ = fs::remove_file(to);
    Err(too_long())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    #[test]
    fn the_picture_shrinks_as_the_clip_gets_longer() {
        let sizes = [15.0, 23.0, 50.0, 100.0, 170.0, 250.0].map(|s| plan(s, 1080, 60, 20 * MB).map(|p| (p.height, p.fps)));
        let expected = [(1080, 60), (1080, 60), (720, 60), (720, 30), (540, 30), (480, 30)];
        assert_eq!(sizes, expected.map(Some));
        assert_eq!(plan(300.0, 1080, 60, 2 * MB), None);
    }

    #[test]
    fn the_longest_clip_grows_with_the_size() {
        assert!((280..330).contains(&longest(20 * MB)));
        assert!(longest(50 * MB) > 600);
    }

    #[test]
    fn a_plan_never_enlarges_and_stays_under_the_limit() {
        for seconds in [5.0, 30.0, 90.0, 200.0] {
            for (height, fps) in [(1440, 60), (1080, 30), (720, 60), (360, 30)] {
                let p = plan(seconds, height, fps, 20 * MB).unwrap();
                assert!(p.height <= height && p.fps <= fps);
                let bytes = (p.video + p.sound.unwrap_or(200_000)) as f64 * seconds / 8.0;
                assert!(bytes < 19e6, "{seconds} s : {bytes}");
            }
        }
    }

    #[test]
    fn half_of_the_pictures_are_kept_for_half_the_rate() {
        // Times as they are recorded, never exactly 60 per second.
        let times: Vec<f64> = (0..600).map(|i| i as f64 / 60.0 + [0.0, 0.002, -0.002][i % 3]).collect();
        let kept = thin(&times, 30);
        assert_eq!(kept.iter().filter(|k| **k).count(), 300);
        assert!(thin(&times, 60).iter().filter(|k| **k).count() >= 598);
        // After a freeze, it does not try to catch up.
        let gap: Vec<f64> = (0..60).map(|i| i as f64 / 60.0 + if i >= 30 { 2.0 } else { 0.0 }).collect();
        assert_eq!(thin(&gap, 30).iter().filter(|k| **k).count(), 30);
    }
}
