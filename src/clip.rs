//! Turns the replay buffer into a clip, without re-encoding anything.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};

use crate::mp4::{self, Codec, ParameterSets, Sample, Track};
use crate::ring::{Packet, Ring, Snapshot};

pub const VIDEO: u8 = 0;
const SECOND: i64 = 10_000_000;
const VIDEO_TIMESCALE: u32 = 90_000;
pub const AUDIO_RATE: u32 = 48_000;
pub const AUDIO_FRAME: u32 = 1024;

pub struct Saved {
    pub seconds: f64,
    pub bytes: u64,
}

pub enum Message {
    Packet { stream: u8, key: bool, time: i64, data: Vec<u8> },
    /// Saves the `seconds` before `until`.
    Save { seconds: u32, until: i64, path: std::path::PathBuf, done: Box<dyn FnOnce(io::Result<Saved>) + Send> },
}

#[derive(Clone)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Name of each audio stream, in order: stream 1, 2, 3...
    pub audio: Vec<String>,
    pub audio_bitrate: u32,
}

/// Owns the replay buffer: the capture threads never touch the disk.
pub fn store(messages: Receiver<Message>, mut ring: Ring, format: Format) {
    let mut sets = ParameterSets::default();
    for message in messages {
        match message {
            Message::Packet { stream, key, time, data } => {
                let result = if stream == VIDEO {
                    let data = mp4::annexb_to_mp4(&data, &mut sets);
                    ring.push(stream, key, time, &data)
                } else {
                    ring.push(stream, key, time, &data)
                };
                if let Err(e) = result {
                    crate::log!("tampon : {e}");
                }
            }
            Message::Save { seconds, until, path, done } => match ring.snapshot() {
                Ok(snapshot) => {
                    let (sets, format) = (sets.clone(), format.clone());
                    std::thread::spawn(move || done(write(snapshot, &sets, &format, seconds, until, &path)));
                }
                Err(e) => done(Err(e)),
            },
        }
    }
}

pub type Packets = Sender<Message>;

/// The last keyframe that still gives the requested length, or the oldest one.
fn first_frame(video: &[Packet], seconds: u32) -> Option<usize> {
    let from = video.last()?.time - seconds as i64 * SECOND;
    let keys = || video.iter().enumerate().filter(|(_, p)| p.key).map(|(i, _)| i);
    keys().take_while(|&i| video[i].time <= from).last().or_else(|| keys().next())
}

fn video_samples(video: &[Packet], fps: u32) -> Vec<Sample> {
    let start = video[0].time;
    let ticks = |t: i64| ((t - start) as i128 * VIDEO_TIMESCALE as i128 / SECOND as i128) as i64;
    (0..video.len())
        .map(|i| Sample {
            size: video[i].size,
            duration: match video.get(i + 1) {
                Some(next) => (ticks(next.time) - ticks(video[i].time)).max(1) as u32,
                None => VIDEO_TIMESCALE / fps,
            },
            key: video[i].key,
        })
        .collect()
}

fn write(
    mut snapshot: Snapshot,
    sets: &ParameterSets,
    format: &Format,
    seconds: u32,
    until: i64,
    path: &Path,
) -> io::Result<Saved> {
    let empty = || io::Error::other("rien a enregistrer pour l'instant");
    let of = |id: u8| snapshot.packets.iter().filter(move |p| p.stream == id && p.time <= until).copied().collect::<Vec<_>>();
    let video = of(VIDEO);
    let first = first_frame(&video, seconds).ok_or_else(empty)?;
    let video = video[first..].to_vec();
    if sets.sps.is_empty() {
        return Err(empty());
    }
    let (start, end) = (video[0].time, video[video.len() - 1].time);

    let mut tracks = vec![Track {
        name: "Video".into(),
        codec: Codec::H264 {
            width: format.width as u16,
            height: format.height as u16,
            sps: sets.sps.clone(),
            pps: sets.pps.clone(),
        },
        timescale: VIDEO_TIMESCALE,
        start_ms: 0,
        enabled: true,
        samples: video_samples(&video, format.fps),
    }];
    let mut packets = vec![video];
    for (i, name) in format.audio.iter().enumerate() {
        let mut audio = of(i as u8 + 1);
        audio.retain(|p| p.time >= start && p.time <= end);
        let Some(head) = audio.first() else { continue };
        tracks.push(Track {
            name: name.clone(),
            codec: Codec::Aac {
                // AAC-LC, 48 kHz, stereo.
                config: vec![0x11, 0x90],
                channels: 2,
                rate: AUDIO_RATE,
                bitrate: format.audio_bitrate,
            },
            timescale: AUDIO_RATE,
            start_ms: ((head.time - start) / 10_000) as u64,
            enabled: tracks.len() == 1,
            samples: audio.iter().map(|p| Sample { size: p.size, duration: AUDIO_FRAME, key: true }).collect(),
        });
        packets.push(audio);
    }

    let layout = mp4::layout(&tracks);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // A half-written clip never carries the final name.
    let partial = path.with_extension("part");
    let mut out = BufWriter::with_capacity(1 << 20, File::create(&partial)?);
    out.write_all(&layout.header)?;
    let mut bytes = layout.header.len() as u64;
    let mut data = Vec::new();
    for chunk in &layout.chunks {
        data.clear();
        for p in &packets[chunk.track][chunk.first..chunk.first + chunk.count] {
            snapshot.read(p, &mut data)?;
        }
        out.write_all(&data)?;
        bytes += data.len() as u64;
    }
    out.into_inner().map_err(|e| e.into_error())?;
    fs::rename(&partial, path)?;
    Ok(Saved { seconds: (end - start) as f64 / SECOND as f64, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: i64) -> Vec<Packet> {
        (0..n)
            .map(|i| Packet { stream: 0, key: i % 120 == 0, time: i * SECOND / 60, size: 100, offset: 0 })
            .collect()
    }

    #[test]
    fn clip_starts_on_a_keyframe_and_is_never_too_short() {
        let video = frames(1200);
        let first = first_frame(&video, 5).unwrap();
        assert!(video[first].key);
        let length = video.last().unwrap().time - video[first].time;
        assert!((5 * SECOND..=7 * SECOND).contains(&length));
    }

    #[test]
    fn asking_for_more_than_available_gives_everything() {
        assert_eq!(first_frame(&frames(300), 60), Some(0));
        assert_eq!(first_frame(&[], 60), None);
    }

    #[test]
    fn rounding_never_makes_the_video_drift() {
        let video = frames(18_000);
        let total: i64 = video_samples(&video, 60)[..17_999].iter().map(|s| s.duration as i64).sum();
        assert!((total - 17_999 * 1500).abs() <= 1);
    }
}
