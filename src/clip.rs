//! Turns the replay buffer into a clip, without re-encoding anything.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use crate::mp4::{self, Codec, ParameterSets, Sample, Track};
use crate::ring::{Packet, Ring, Snapshot};
use crate::timeline::mix;
use crate::voice::{Filter, Voice};

pub const VIDEO: u8 = 0;
/// Name of the track that holds every sound.
const MIX: &str = "Tout";
/// Name of the source that `Filter` applies to.
pub const MIC: &str = "Micro";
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
    Save { seconds: u32, until: i64, voice: Filter, path: std::path::PathBuf, done: Box<dyn FnOnce(io::Result<Saved>) + Send> },
}

/// Compresses sound: asks for each block of samples until there are none left,
/// and gives the AAC packets back in order.
pub type Encode = fn(u32, &mut dyn FnMut(&mut Vec<i16>) -> bool, &mut dyn FnMut(&[u8])) -> io::Result<()>;

#[derive(Clone)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Name of each sound source, in order: stream 1, 2, 3... Their packets hold
    /// raw 16-bit stereo, or nothing at all for silence: compressing them all the
    /// time would cost memory for each source.
    pub audio: Vec<String>,
    pub audio_bitrate: u32,
    pub encode: Encode,
}

/// Owns the replay buffer: the capture threads never touch the disk.
pub fn store(messages: Receiver<Message>, mut ring: Ring, format: Format) {
    let mut sets = ParameterSets::default();
    let mut failing = false;
    for message in messages {
        match message {
            Message::Packet { stream, key, time, data } => {
                let result = if stream == VIDEO {
                    let data = mp4::annexb_to_mp4(&data, &mut sets);
                    ring.push(stream, key, time, &data)
                } else {
                    ring.push(stream, key, time, &data)
                };
                // Once is enough for the log.
                match result {
                    Err(e) if !std::mem::replace(&mut failing, true) => crate::log!("tampon : {e}"),
                    _ => {}
                }
            }
            Message::Save { seconds, until, voice, path, done } => match ring.snapshot() {
                Ok(snapshot) => {
                    failing = false;
                    let (sets, format) = (sets.clone(), format.clone());
                    std::thread::spawn(move || done(write(snapshot, &sets, &format, seconds, until, voice, &path)));
                }
                Err(e) => done(Err(e)),
            },
        }
    }
}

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

/// The sources, cut to the same blocks between two moments.
fn aligned(packets: &[Packet], count: usize, start: i64, end: i64) -> Vec<Vec<Packet>> {
    let of = |id: usize| packets.iter().filter(move |p| p.stream as usize == id && p.time >= start && p.time <= end);
    // One source may have lost its oldest block just before the others.
    let from = (1..=count).filter_map(|id| of(id).next()).map(|p| p.time).max().unwrap_or(0);
    let mut out: Vec<Vec<_>> = (1..=count).map(|id| of(id).filter(|p| p.time >= from).copied().collect()).collect();
    let shortest = out.iter().map(Vec::len).min().unwrap_or(0);
    out.iter_mut().for_each(|source| source.truncate(shortest));
    out
}

const SAMPLES: usize = AUDIO_FRAME as usize * 2;

/// Cleaned blocks waiting for a track. Few of them: cleaning is quicker than
/// compressing, and would fill the memory.
const WAITING: usize = 64;

type Block = Arc<Vec<i16>>;

/// The blocks of one source, in order.
struct Sound<'a> {
    snapshot: &'a Snapshot,
    packets: std::slice::Iter<'a, Packet>,
    /// Where the blocks come from once cleaned, instead of the disk.
    cleaned: Option<Receiver<Block>>,
    bytes: Vec<u8>,
    block: Vec<i16>,
}

impl<'a> Sound<'a> {
    fn new(snapshot: &'a Snapshot, packets: &'a [Packet], cleaned: Option<Receiver<Block>>) -> Self {
        Self { snapshot, packets: packets.iter(), cleaned, bytes: Vec::new(), block: vec![0; SAMPLES] }
    }

    /// False at the end.
    fn load(&mut self) -> io::Result<bool> {
        let Some(packet) = self.packets.next() else { return Ok(false) };
        if let Some(cleaned) = &self.cleaned {
            let block = cleaned.recv().map_err(|_| io::Error::other("micro non nettoye"))?;
            self.block.copy_from_slice(&block);
            return Ok(true);
        }
        self.bytes.clear();
        self.snapshot.read(packet, &mut self.bytes)?;
        self.block.clear();
        self.block.extend(self.bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        self.block.resize(SAMPLES, 0);
        Ok(true)
    }
}

/// Cleans the microphone once, for every track that holds it.
fn clean(mut sound: Sound, filter: Filter, mut tracks: Vec<SyncSender<Block>>) -> io::Result<()> {
    #[cfg(windows)]
    crate::audio::stay_behind();
    let mut voice = Voice::new(filter);
    for _ in 0..sound.packets.len() {
        // The voice is judged on what follows: it needs a few blocks in advance.
        while !voice.ready(SAMPLES) {
            match sound.load()? {
                true => voice.push(&sound.block),
                false => voice.finish(),
            }
        }
        let mut block = vec![0; SAMPLES];
        voice.take(&mut block);
        let block = Arc::new(block);
        // A track that failed does not stop the others.
        tracks.retain(|t| t.send(block.clone()).is_ok());
    }
    Ok(())
}

/// Compresses the sum of some sources into AAC packets. `cleaned` gives the place
/// of the microphone among them, and its blocks, when it has to be cleaned.
fn compress(
    snapshot: &Snapshot,
    sources: &[Vec<Packet>],
    mut cleaned: Option<(usize, Receiver<Block>)>,
    format: &Format,
) -> io::Result<Vec<Vec<u8>>> {
    let mut sounds: Vec<_> = sources
        .iter()
        .enumerate()
        .map(|(i, packets)| Sound::new(snapshot, packets, cleaned.take_if(|c| c.0 == i).map(|c| c.1)))
        .collect();
    let (mut left, mut failed) = (sources[0].len(), None);
    let mut read = |out: &mut Vec<i16>| {
        if left == 0 {
            return false;
        }
        if let Err(e) = sounds.iter_mut().try_for_each(|s| s.load().map(drop)) {
            failed = Some(e);
            return false;
        }
        out.resize(SAMPLES, 0);
        match &sounds[..] {
            [only] => out.copy_from_slice(&only.block),
            _ => mix(&sounds.iter().map(|s| &s.block[..]).collect::<Vec<_>>(), out),
        }
        left -= 1;
        true
    };
    let mut packets = Vec::new();
    (format.encode)(format.audio_bitrate, &mut read, &mut |packet| packets.push(packet.to_vec()))?;
    match failed {
        Some(e) => Err(e),
        None => Ok(packets),
    }
}

fn write(
    snapshot: Snapshot,
    sets: &ParameterSets,
    format: &Format,
    seconds: u32,
    until: i64,
    voice: Filter,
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
    let sources = aligned(&snapshot.packets, format.audio.len(), start, end);
    let mic = format.audio.iter().position(|name| name == MIC).filter(|_| voice.active());
    // Most players read the first track, so it holds everything.
    let mut wanted: Vec<(&str, &[Vec<Packet>], Option<usize>)> = Vec::new();
    if sources.len() > 1 {
        wanted.push((MIX, &sources, mic));
    }
    let alone = |i| (mic == Some(i)).then_some(0);
    wanted.extend(format.audio.iter().zip(&sources).enumerate().map(|(i, (name, s))| (&name[..], std::slice::from_ref(s), alone(i))));
    let compressed: Vec<_> = std::thread::scope(|scope| {
        let snapshot = &snapshot;
        let mut tracks = Vec::new();
        let mut work = |s, mic: Option<usize>| {
            let cleaned = mic.map(|place| {
                let (send, blocks) = sync_channel(WAITING);
                tracks.push(send);
                (place, blocks)
            });
            scope.spawn(move || compress(snapshot, s, cleaned, format))
        };
        let threads: Vec<_> = wanted.iter().filter(|w| w.1.first().is_some_and(|s| s.len() > 1)).map(|&(n, s, m)| (n, s, work(s, m))).collect();
        if let Some(mic) = mic.filter(|_| !tracks.is_empty()) {
            let sound = Sound::new(snapshot, &sources[mic], None);
            scope.spawn(move || clean(sound, voice, tracks).inspect_err(|e| crate::log!("micro : {e}")));
        }
        threads.into_iter().map(|(n, s, thread)| (n, s[0][0].time, thread.join())).collect()
    });
    let mut sounds = Vec::new();
    for (name, time, result) in compressed {
        // A clip without one of its sounds is better than no clip.
        let packets = match result {
            Ok(Ok(packets)) if packets.len() > 1 => packets,
            Ok(Err(e)) => {
                crate::log!("piste {name} perdue : {e}");
                continue;
            }
            _ => continue,
        };
        tracks.push(Track {
            name: name.into(),
            codec: Codec::Aac {
                // AAC-LC, 48 kHz, stereo.
                config: vec![0x11, 0x90],
                channels: 2,
                rate: AUDIO_RATE,
                bitrate: format.audio_bitrate,
            },
            timescale: AUDIO_RATE,
            start_ms: ((time - start) / 10_000) as u64,
            enabled: tracks.len() == 1,
            // The first packet only prepares the decoder, and plays as silence.
            samples: packets[1..].iter().map(|p| Sample { size: p.len() as u32, duration: AUDIO_FRAME, key: true }).collect(),
        });
        sounds.push(packets);
    }

    let mixed = tracks.iter().position(|t| t.name == MIX);
    let layout = mp4::layout(&tracks, mixed);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // A half-written clip never carries the final name.
    let partial = path.with_extension("part");
    let fill = || {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&partial)?);
        out.write_all(&layout.header)?;
        let mut bytes = layout.header.len() as u64;
        let mut data = Vec::new();
        for chunk in &layout.chunks {
            data.clear();
            let range = chunk.first..chunk.first + chunk.count;
            match chunk.track {
                0 => video[range].iter().try_for_each(|p| snapshot.read(p, &mut data))?,
                n => sounds[n - 1][1..][range].iter().for_each(|p| data.extend(p)),
            }
            out.write_all(&data)?;
            bytes += data.len() as u64;
        }
        out.into_inner().map_err(|e| e.into_error())?;
        fs::rename(&partial, path)?;
        io::Result::Ok(bytes)
    };
    // On a full disk, the start of the clip would only take more room.
    let bytes = fill().inspect_err(|_| {
        let _ = fs::remove_file(&partial);
    })?;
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

    #[test]
    fn sources_are_cut_to_the_same_blocks() {
        let packet = |stream, time| Packet { stream, key: true, time, size: 0, offset: 0 };
        let packets = [packet(2, 10), packet(0, 15), packet(1, 20), packet(2, 20), packet(1, 30), packet(2, 30), packet(1, 40)];
        let times = |s: Vec<Vec<Packet>>| s.iter().map(|s| s.iter().map(|p| p.time).collect()).collect::<Vec<Vec<_>>>();
        assert_eq!(times(aligned(&packets, 2, 0, 100)), [[20, 30], [20, 30]]);
        assert_eq!(times(aligned(&packets, 1, 25, 35)), [[30]]);
        assert!(aligned(&packets, 3, 0, 100).iter().all(Vec::is_empty));
    }

    #[test]
    fn a_clip_holds_the_mix_then_each_source() {
        // Fake compression: one byte per block, its first sample.
        fn encode(_: u32, read: &mut dyn FnMut(&mut Vec<i16>) -> bool, out: &mut dyn FnMut(&[u8])) -> io::Result<()> {
            let mut block = Vec::new();
            while read(&mut block) {
                out(&[block[0] as u8]);
            }
            Ok(())
        }
        let folder = std::env::temp_dir();
        let name = |end: &str| folder.join(format!("replik-clip-{}.{end}", std::process::id()));
        let mut ring = Ring::create(&name("bin"), 1 << 20, i64::MAX / 2).unwrap();
        for i in 0..60 {
            ring.push(VIDEO, i % 30 == 0, i * SECOND / 60, &[0xEE; 9]).unwrap();
            ring.push(1, true, i * SECOND / 60, &[5u8, 0].repeat(2048)).unwrap();
            // Silence takes no room.
            ring.push(2, true, i * SECOND / 60, if i < 30 { &[] } else { &[3, 0] }).unwrap();
        }
        let format = Format { width: 64, height: 64, fps: 60, audio: vec!["Jeu".into(), "Micro".into()], audio_bitrate: 1, encode };
        let sets = ParameterSets { sps: vec![0x67, 100, 0, 42], pps: vec![0x68] };
        let mut clip = |voice| {
            write(ring.snapshot().unwrap(), &sets, &format, 60, SECOND, voice, &name("mp4")).unwrap();
            let file = fs::read(name("mp4")).unwrap();
            fs::remove_file(name("mp4")).unwrap();
            file
        };
        // The microphone is too quiet for a voice: it goes away, in the mix as well.
        let file = clip(Filter { clean: false, floor: Some(1000.0) });
        let count = |byte: u8| file[file.len() - 60 * 9 - 59 * 3..].iter().filter(|b| **b == byte).count();
        assert_eq!((count(0xEE), count(5), count(8), count(3), count(0)), (540, 59 * 2, 0, 0, 59));
        let file = clip(Filter::default());
        let count = |byte: u8| file[file.len() - 60 * 9 - 59 * 3..].iter().filter(|b| **b == byte).count();
        // 59 blocks each: the first one never plays. Silence of the microphone: 29.
        assert_eq!((count(0xEE), count(5), count(8), count(3), count(0)), (540, 59 + 29, 30, 30, 29));
        for name in [&b"Tout"[..], b"Jeu", b"Micro"] {
            assert!(file.windows(name.len()).any(|w| w == name));
        }
    }
}
