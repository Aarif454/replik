//! Keeps a part of a clip. A video can only start on a keyframe, and there is
//! one every two seconds: the pictures before the next one are encoded again,
//! and everything else is copied as it is. Hiding them with an edit list would
//! be simpler, but the players of Windows ignore it.
//! Reads the clips made by Replik, and those of Medal that keep their pictures
//! in order.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32};

use crate::mp4::{self, Codec, ParameterSets, Sample, Track};

/// Pictures to encode again.
pub struct Piece {
    /// Moment of the first one, in seconds.
    pub first: f64,
    pub count: usize,
    pub width: u32,
    pub height: u32,
    /// Size of the pictures to make.
    pub size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    /// Leaves some pictures out.
    pub keep: Option<Vec<bool>>,
    pub progress: Arc<Progress>,
}

/// Shared with the window during a long job.
#[derive(Default)]
pub struct Progress {
    /// Out of 1000.
    pub done: AtomicU32,
    pub stop: AtomicBool,
}

/// Those pictures, each with whether it is a keyframe.
pub struct Redone {
    pub packets: Vec<(bool, Vec<u8>)>,
    pub sets: ParameterSets,
}

pub type Recode = fn(&Path, &Piece) -> io::Result<Redone>;

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    /// Position in the original file.
    At(u64),
    New(Vec<u8>),
}

/// A track, and where to find each of its samples.
#[derive(Clone)]
pub struct Stored {
    pub track: Track,
    pub data: Vec<Data>,
}

impl Stored {
    /// When each sample is shown, in seconds, plus the end of the last one.
    pub fn times(&self) -> Vec<f64> {
        let (origin, scale) = (self.track.start_ms as f64 / 1000.0, self.track.timescale as f64);
        let mut at = 0u64;
        let mut out = Vec::with_capacity(self.track.samples.len() + 1);
        for duration in self.track.samples.iter().map(|s| s.duration as u64).chain([0]) {
            out.push(origin + at as f64 / scale);
            at += duration;
        }
        out
    }

    /// Keeps some samples, starting `delay` seconds after the beginning.
    fn keep(&self, range: Range<usize>, delay: f64) -> Self {
        Self {
            track: Track {
                samples: self.track.samples[range.clone()].to_vec(),
                start_ms: (delay.max(0.0) * 1000.0).round() as u64,
                ..self.track.clone()
            },
            data: self.data[range].to_vec(),
        }
    }
}

type Boxes<'a> = Vec<(&'a [u8], &'a [u8])>;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn boxes(mut b: &[u8]) -> Boxes<'_> {
    let mut out = Vec::new();
    while let Some(size) = u32_at(b, 0) {
        let Some(inside) = b.get(8..size as usize) else { break };
        out.push((&b[4..8], inside));
        b = &b[size as usize..];
    }
    out
}

/// Follows a path of names, one box inside the other.
fn inside<'a>(mut b: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for name in path {
        b = boxes(b).into_iter().find(|(kind, _)| kind == name)?.1;
    }
    Some(b)
}

/// The numbers of a table, after its version and its count of lines.
fn table(b: &[u8], columns: usize) -> Option<impl Iterator<Item = Vec<u32>>> {
    let count = u32_at(b, 4)? as usize;
    let lines = b.get(8..8 + count * columns * 4)?;
    let number = |n: &[u8]| u32::from_be_bytes([n[0], n[1], n[2], n[3]]);
    Some(lines.chunks_exact(columns * 4).map(move |l| l.chunks_exact(4).map(number).collect()))
}

fn codec(table: &[u8], timescale: u32) -> Option<Codec> {
    let find = |name: &[u8]| table.windows(4).position(|w| w == name).map(|i| i + 4);
    if let Some(at) = find(b"avcC") {
        let entry = find(b"avc1")?;
        let short = |at: usize| Some(u16::from_be_bytes([*table.get(at)?, *table.get(at + 1)?]));
        let set = |at: usize| Some(table.get(at + 2..at + 2 + short(at)? as usize)?.to_vec());
        // Ours have their sizes on four bytes, and the parts must agree.
        if table.get(at + 4)? & 3 != 3 {
            return None;
        }
        let sps = set(at + 6)?;
        let pps = set(at + 6 + 2 + sps.len() + 1)?;
        return Some(Codec::H264 { width: short(entry + 24)?, height: short(entry + 26)?, sps, pps });
    }
    let descriptor = table.get(find(b"esds")? + 4..)?;
    // Nested one in the other, after the number of the track, then after the
    // kind of sound, two sizes and two rates.
    let decoder = nested(nested(descriptor, 3)?.get(3..)?, 4)?;
    let bitrate = u32_at(decoder, 9)?;
    let config = nested(decoder.get(13..)?, 5)?.to_vec();
    if !(2..64).contains(&config.len()) {
        return None;
    }
    let entry = find(b"mp4a")?;
    let channels = u16::from_be_bytes([*table.get(entry + 16)?, *table.get(entry + 17)?]);
    Some(Codec::Aac { config, channels, rate: timescale, bitrate })
}

/// What a descriptor of this kind holds. Its size takes one byte or several.
fn nested(b: &[u8], kind: u8) -> Option<&[u8]> {
    let (first, rest) = b.split_first()?;
    let more = rest.iter().take(3).take_while(|b| **b & 0x80 != 0).count();
    let size = rest.get(..=more)?.iter().fold(0usize, |n, b| n << 7 | (*b & 0x7F) as usize);
    if *first == kind { rest.get(more + 1..)?.get(..size) } else { None }
}

/// A track, and when it starts, in seconds: before zero if its beginning is
/// hidden. `clock`: ticks per second of the whole file.
fn track(b: &[u8], clock: u32) -> Option<(Stored, f64)> {
    let header = inside(b, &[b"mdia", b"mdhd"])?;
    let name = inside(b, &[b"mdia", b"hdlr"])?.get(24..)?;
    let samples = inside(b, &[b"mdia", b"minf", b"stbl"])?;
    if inside(samples, &[b"ctts"]).is_some() {
        return None;
    }
    // Nothing could be placed in time without it.
    let timescale = u32_at(header, if header.first() == Some(&1) { 20 } else { 12 }).filter(|t| *t > 0)?;

    let sizes = inside(samples, &[b"stsz"])?;
    if u32_at(sizes, 4)? != 0 {
        return None;
    }
    let sizes: Vec<u32> = table(&sizes[4..], 1)?.map(|l| l[0]).collect();
    let durations = table(inside(samples, &[b"stts"])?, 2)?.flat_map(|l| std::iter::repeat_n(l[1], l[0] as usize));
    let keys: Option<Vec<u32>> = match inside(samples, &[b"stss"]) {
        Some(b) => Some(table(b, 1)?.map(|l| l[0]).collect()),
        None => None,
    };
    let kept: Vec<Sample> = sizes
        .iter()
        .zip(durations)
        .enumerate()
        .map(|(i, (&size, duration))| {
            let key = keys.as_ref().is_none_or(|k| k.binary_search(&(i as u32 + 1)).is_ok());
            Sample { size, duration, key }
        })
        .collect();

    let groups: Vec<_> = table(inside(samples, &[b"stsc"])?, 3)?.collect();
    let mut data = Vec::with_capacity(sizes.len());
    let mut left = sizes.iter();
    let chunks: Vec<_> = match inside(samples, &[b"co64"]) {
        Some(long) => table(long, 2)?.collect(),
        None => table(inside(samples, &[b"stco"])?, 1)?.collect(),
    };
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut at = chunk.iter().fold(0u64, |n, part| n << 32 | *part as u64);
        let count = groups.iter().take_while(|g| g[0] as usize <= i + 1).last()?[1];
        for size in left.by_ref().take(count as usize) {
            data.push(Data::At(at));
            at += *size as u64;
        }
    }
    if data.len() != kept.len() || kept.iter().all(|s| s.duration == 0) {
        return None;
    }

    let mut begins = 0.0;
    if let Some(edits) = inside(b, &[b"edts", b"elst"]) {
        let long = edits.first() == Some(&1);
        let count = u32_at(edits, 4)?;
        // A wait, then the part of the track that is shown.
        if count > 2 {
            return None;
        }
        for i in 0..count as usize {
            let (length, from) = if long {
                (u64_at(edits, 8 + i * 20)?, u64_at(edits, 16 + i * 20)? as i64)
            } else {
                (u32_at(edits, 8 + i * 12)? as u64, u32_at(edits, 12 + i * 12)? as i32 as i64)
            };
            match from {
                -1 => begins += length as f64 / clock as f64,
                from if from >= 0 => begins -= from as f64 / timescale as f64,
                _ => return None,
            }
        }
    }
    let track = Track {
        name: String::from_utf8_lossy(name.strip_suffix(&[0]).unwrap_or(name)).into_owned(),
        codec: codec(inside(samples, &[b"stsd"])?, timescale)?,
        timescale,
        start_ms: 0,
        enabled: inside(b, &[b"tkhd"])?.get(3)? & 1 != 0,
        samples: kept,
    };
    Some((Stored { track, data }, begins))
}

pub fn read(file: &mut File) -> io::Result<Vec<Stored>> {
    read_all(file).map(|(tracks, _)| tracks)
}

/// Among several sounds, the players of Windows take the one that announces the
/// highest bitrate, or the last one of those. With Medal it may be the game alone,
/// while the first sound holds them all. Writes in `to` a copy with only that
/// one. False if `from` is fine as it is.
pub fn for_windows(from: &Path, to: &Path) -> io::Result<bool> {
    let mut source = File::open(from)?;
    let (mut tracks, again) = read_all(&mut source)?;
    let others = tracks.iter().skip(2).map(bitrate).max();
    let mix = tracks.get(1).map(bitrate);
    if others.is_none() || mix > others || (again && mix == others) {
        return Ok(false);
    }
    tracks.truncate(2);
    write(source, to, &tracks).map(|_| true)
}

/// What a sound announces, whatever its real size.
fn bitrate(sound: &Stored) -> u32 {
    if let Codec::Aac { bitrate, .. } = sound.track.codec { bitrate } else { 0 }
}

/// The tracks, and whether the first sound is listed again at the end.
fn read_all(file: &mut File) -> io::Result<(Vec<Stored>, bool)> {
    let unknown = || io::Error::other("Replik ne sait pas lire ce format de vidéo");
    let mut head = [0u8; 8];
    file.seek(SeekFrom::Start(0))?;
    let index = loop {
        file.read_exact(&mut head)?;
        let mut left = (u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64).wrapping_sub(8);
        if &head[4..] == b"moov" {
            if left > 1 << 28 {
                return Err(unknown());
            }
            let mut index = vec![0; left as usize];
            file.read_exact(&mut index)?;
            break index;
        }
        // Too big for four bytes: the size comes after the name.
        if left == 1u64.wrapping_sub(8) {
            let mut long = [0; 8];
            file.read_exact(&mut long)?;
            left = u64::from_be_bytes(long).wrapping_sub(16);
        }
        file.seek(SeekFrom::Current(i64::try_from(left).map_err(|_| unknown())?))?;
    };
    let clock = inside(&index, &[b"mvhd"]).and_then(|h| u32_at(h, if h.first() == Some(&1) { 20 } else { 12 }));
    let clock = clock.filter(|c| *c > 0).ok_or_else(unknown)?;
    let tracks = boxes(&index).into_iter().filter(|(kind, _)| kind == b"trak").map(|(_, b)| track(b, clock));
    let tracks: Vec<(Stored, f64)> = tracks.collect::<Option<_>>().ok_or_else(unknown)?;
    // Everything is placed after the first picture. A video cut by Medal hides
    // its first pictures: they come back, and the sound still fits.
    let origin = tracks.first().map_or(0.0, |t| t.1);
    let place = |(mut stored, begins): (Stored, f64)| {
        stored.track.start_ms = ((begins - origin).max(0.0) * 1000.0).round() as u64;
        stored
    };
    let mut tracks: Vec<Stored> = tracks.into_iter().map(place).collect();
    // The last one may be the first sound listed again: see `mp4::layout`.
    let again = tracks.len() > 3 && tracks[tracks.len() - 1].data == tracks[1].data;
    if again {
        tracks.pop();
    }
    // The clip of a friend may lie about where its data is.
    let size = file.metadata()?.len();
    let inside = |(data, sample): (&Data, &Sample)| match data {
        Data::At(at) => at.checked_add(sample.size as u64).is_some_and(|end| end <= size),
        Data::New(_) => true,
    };
    if !tracks.iter().all(|t| t.data.iter().zip(&t.track.samples).all(inside)) {
        return Err(unknown());
    }
    match tracks.first().map(|t| &t.track.codec) {
        Some(Codec::H264 { .. }) => Ok((tracks, again)),
        _ => Err(unknown()),
    }
}

/// What is shown between two moments, and whether it starts exactly there.
fn choose(from: &Path, tracks: &[Stored], start: f64, end: f64, recode: Recode) -> Option<(Vec<Stored>, bool)> {
    const HAIR: f64 = 0.001;
    let video = &tracks[0];
    let times = video.times();
    let samples = &video.track.samples;
    let last = times[..samples.len()].partition_point(|t| *t < end - HAIR);
    let shown = times[..last].partition_point(|t| *t <= start + HAIR).max(1) - 1;
    if last <= shown {
        return None;
    }
    let (picture, first, exact) = if samples[shown].key {
        (video.keep(shown..last, 0.0), shown, true)
    } else {
        match restart(from, video, &times, shown..last, recode) {
            Ok(picture) => (picture, shown, true),
            // A clip that starts a little early is better than none.
            Err(e) => {
                crate::log!("coupe a l'image cle : {e}");
                let key = (0..shown).rev().find(|&i| samples[i].key)?;
                (video.keep(key..last, 0.0), key, false)
            }
        }
    };
    let start = times[first];
    let mut out = vec![picture];
    for sound in &tracks[1..] {
        let at = sound.times();
        let count = sound.track.samples.len();
        let first = at[..count].partition_point(|t| *t < start - HAIR);
        let last = at[..count].partition_point(|t| *t < end);
        if first < last {
            out.push(sound.keep(first..last, at[first] - start));
        }
    }
    Some((out, exact))
}

/// Pictures per second, one of the two that Replik offers: the encoder writes
/// it in the file, and all its parts must agree.
pub fn rate(video: &Track) -> u32 {
    let mut steps: Vec<u32> = video.samples.iter().map(|s| s.duration).collect();
    steps.sort();
    if video.timescale / steps[steps.len() / 2].max(1) < 45 { 30 } else { 60 }
}

/// The pictures of `range`, the first ones being encoded again.
fn restart(from: &Path, video: &Stored, times: &[f64], range: Range<usize>, recode: Recode) -> io::Result<Stored> {
    let samples = &video.track.samples;
    let Codec::H264 { width, height, sps, pps } = &video.track.codec else { return Err(io::ErrorKind::Other.into()) };
    let length = times[samples.len()] - times[0];
    let average = samples.iter().map(|s| s.size as f64).sum::<f64>() * 8.0 / length;
    let piece = |range: &Range<usize>| Piece {
        first: times[range.start],
        count: range.len(),
        width: *width as u32,
        height: *height as u32,
        fps: rate(&video.track),
        size: (*width as u32, *height as u32),
        keep: None,
        progress: Arc::default(),
        // Generous: the pictures already lost a little the first time.
        bitrate: (average * 1.5).clamp(4e6, 60e6) as u32,
    };
    let next = range.clone().find(|&i| samples[i].key).unwrap_or(range.end);
    let mut again = range.start..next;
    let mut redone = recode(from, &piece(&again))?;
    let mut out = video.keep(range.clone(), 0.0);
    if (&redone.sets.sps, &redone.sets.pps) != (sps, pps) {
        // Made by another card or another driver: the two cannot share a track.
        again = range.clone();
        if next < range.end {
            redone = recode(from, &piece(&again))?;
        }
        out.track.codec = Codec::H264 { width: *width, height: *height, sps: redone.sets.sps, pps: redone.sets.pps };
    }
    if redone.packets.len() != again.len() {
        return Err(io::Error::other("il manque des images"));
    }
    for (i, (key, packet)) in redone.packets.into_iter().enumerate() {
        (out.track.samples[i].key, out.track.samples[i].size) = (key, packet.len() as u32);
        out.data[i] = Data::New(packet);
    }
    Ok(out)
}

/// Length of what a clip shows, in seconds. Fails if it cannot be cut.
pub fn length(path: &Path) -> io::Result<f64> {
    let tracks = read(&mut File::open(path)?)?;
    Ok(tracks[0].times().last().copied().unwrap_or(0.0))
}

/// Width, height and seconds of a clip.
pub fn about(path: &Path) -> io::Result<(u16, u16, f64)> {
    let tracks = read(&mut File::open(path)?)?;
    match tracks[0].track.codec {
        Codec::H264 { width, height, .. } => Ok((width, height, tracks[0].times().last().copied().unwrap_or(0.0))),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Writes in `to` what `from` shows between two moments, in seconds. False when
/// it could only start a little before.
pub fn cut(from: &Path, to: &Path, start: f64, end: f64, recode: Recode) -> io::Result<bool> {
    let mut source = File::open(from)?;
    let kept = choose(from, &read(&mut source)?, start, end, recode);
    let (kept, exact) = kept.ok_or_else(|| io::Error::other("passage trop court"))?;
    write(source, to, &kept)?;
    Ok(exact)
}

/// Writes a clip, taking the samples that did not change in `source`.
pub fn write(mut source: File, to: &Path, kept: &[Stored]) -> io::Result<()> {
    let mut tracks: Vec<Track> = kept.iter().map(|k| k.track.clone()).collect();
    // Or Windows would play another one: see `for_windows`.
    let highest = kept.iter().map(self::bitrate).max();
    if let (Some(Track { codec: Codec::Aac { bitrate, .. }, .. }), Some(highest)) = (tracks.get_mut(1), highest) {
        *bitrate = highest;
    }
    let layout = mp4::layout(&tracks, (tracks.len() > 2).then_some(1));

    let partial = to.with_extension("part");
    let written = copy(&mut source, &partial, &layout, kept);
    // Windows refuses to replace a file that is still open.
    drop(source);
    if let Err(e) = written.and_then(|_| fs::rename(&partial, to)) {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    Ok(())
}

fn copy(source: &mut File, to: &Path, layout: &mp4::Layout, kept: &[Stored]) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(1 << 20, File::create(to)?);
    out.write_all(&layout.header)?;
    let mut data = Vec::new();
    for chunk in &layout.chunks {
        let k = &kept[chunk.track];
        for i in chunk.first..chunk.first + chunk.count {
            match &k.data[i] {
                Data::New(packet) => out.write_all(packet)?,
                Data::At(at) => {
                    data.resize(k.track.samples[i].size as usize, 0);
                    source.seek(SeekFrom::Start(*at))?;
                    source.read_exact(&mut data)?;
                    out.write_all(&data)?;
                }
            }
        }
    }
    out.into_inner().map_err(|e| e.into_error())?;
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("replik-cut-{}-{name}.mp4", std::process::id()))
    }

    /// Ten seconds, a keyframe every two; each sample holds its own number.
    fn sample_clip(path: &Path) {
        let samples = |n: usize, size, duration, key: usize| {
            (0..n).map(|i| Sample { size, duration, key: i % key == 0 }).collect::<Vec<_>>()
        };
        let video = Codec::H264 { width: 1920, height: 1080, sps: vec![0x67, 100, 0, 42], pps: vec![0x68, 1] };
        let sound = || Codec::Aac { config: vec![0x11, 0x90], channels: 2, rate: 48000, bitrate: 192_000 };
        let track = |name: &str, codec, timescale, start_ms, samples| Track {
            name: name.into(),
            codec,
            timescale,
            start_ms,
            enabled: name != "Jeu",
            samples,
        };
        let tracks = [
            track("Video", video, 90_000, 0, samples(600, 4, 1500, 120)),
            track("Tout", sound(), 48_000, 20, samples(460, 5, 1024, 1)),
            track("Jeu", sound(), 48_000, 20, samples(460, 6, 1024, 1)),
        ];
        let layout = mp4::layout(&tracks, Some(1));
        let mut file = layout.header;
        for c in layout.chunks {
            for i in c.first..c.first + c.count {
                let mut data = vec![c.track as u8; tracks[c.track].samples[i].size as usize];
                data[..4].copy_from_slice(&(i as u32).to_be_bytes());
                file.extend(data);
            }
        }
        fs::write(path, file).unwrap();
    }

    /// Number written in each sample of each track.
    fn numbers(path: &Path) -> Vec<Vec<u32>> {
        let file = fs::read(path).unwrap();
        let number = |d: &Data| match d {
            Data::At(at) => u32::from_be_bytes(file[*at as usize..][..4].try_into().unwrap()),
            Data::New(_) => unreachable!(),
        };
        let tracks = read(&mut File::open(path).unwrap()).unwrap();
        tracks.iter().map(|t| t.data.iter().map(number).collect()).collect()
    }

    fn fake(first: f64, count: usize, pps: u8) -> Redone {
        let start = (first * 60.0).round() as u32 + 10_000;
        let packets = (0..count as u32).map(|i| (i == 0, (start + i).to_be_bytes().to_vec())).collect();
        Redone { packets, sets: ParameterSets { sps: vec![0x67, 100, 0, 42], pps: vec![0x68, pps] } }
    }

    #[test]
    fn a_clip_is_read_back_as_it_was_written() {
        let path = temp("read");
        sample_clip(&path);
        let tracks = read(&mut File::open(&path).unwrap()).unwrap();
        fs::remove_file(&path).unwrap();
        let names: Vec<_> = tracks.iter().map(|t| (&t.track.name[..], t.track.start_ms, t.track.samples.len())).collect();
        assert_eq!(names, [("Video", 0, 600), ("Tout", 20, 460), ("Jeu", 20, 460)]);
        let Codec::H264 { width, height, sps, pps } = &tracks[0].track.codec else { panic!() };
        assert_eq!((*width, *height, &sps[..], &pps[..]), (1920, 1080, &[0x67, 100, 0, 42][..], &[0x68, 1][..]));
        let Codec::Aac { config, bitrate, .. } = &tracks[1].track.codec else { panic!() };
        assert_eq!((&config[..], *bitrate), (&[0x11, 0x90][..], 192_000));
        assert_eq!(tracks[0].track.samples.iter().filter(|s| s.key).count(), 5);
    }

    #[test]
    fn only_the_pictures_before_the_next_keyframe_are_redone() {
        let (from, to) = (temp("from"), temp("to"));
        sample_clip(&from);
        assert!(cut(&from, &to, 3.0, 7.5, |_, p| Ok(fake(p.first, p.count, 1))).unwrap());
        let (video, sound) = (&numbers(&to)[0], &numbers(&to)[2]);
        let expected: Vec<u32> = (180..450).map(|i| if i < 240 { i + 10_000 } else { i }).collect();
        assert_eq!(*video, expected);
        // 1024 samples each, the first one starting 20 ms after the picture.
        assert_eq!((sound[0], *sound.last().unwrap()), (140, 350));
        let tracks = read(&mut File::open(&to).unwrap()).unwrap();
        let keys: Vec<_> = tracks[0].track.samples.iter().enumerate().filter(|(_, s)| s.key).map(|(i, _)| i).collect();
        assert_eq!(keys, [0, 60, 180]);
        assert!((tracks[0].times().last().unwrap() - 4.5).abs() < 0.001);
        assert!(tracks[1..].iter().all(|t| t.track.start_ms < 22));

        // Nothing to redo on a keyframe.
        assert!(cut(&from, &to, 4.0, 5.0, |_, _| panic!()).unwrap());
        assert_eq!(numbers(&to)[0], (240..300).collect::<Vec<_>>());
        [from, to].iter().for_each(|p| fs::remove_file(p).unwrap());
    }

    #[test]
    fn a_different_encoder_redoes_the_whole_cut() {
        let (from, to) = (temp("from2"), temp("to2"));
        sample_clip(&from);
        assert!(cut(&from, &to, 3.0, 7.5, |_, p| Ok(fake(p.first, p.count, 9))).unwrap());
        assert_eq!(numbers(&to)[0], (10_180..10_450).collect::<Vec<_>>());
        let tracks = read(&mut File::open(&to).unwrap()).unwrap();
        let Codec::H264 { pps, .. } = &tracks[0].track.codec else { panic!() };
        assert_eq!(pps[..], [0x68, 9]);
        [from, to].iter().for_each(|p| fs::remove_file(p).unwrap());
    }

    #[test]
    fn without_an_encoder_the_cut_starts_a_little_early() {
        let (from, to) = (temp("from3"), temp("to3"));
        sample_clip(&from);
        assert!(!cut(&from, &to, 3.0, 7.5, |_, _| Err(io::ErrorKind::Other.into())).unwrap());
        assert_eq!(numbers(&to)[0], (120..450).collect::<Vec<_>>());
        [from, to].iter().for_each(|p| fs::remove_file(p).unwrap());
    }

    #[test]
    fn a_damaged_clip_never_breaks_anything() {
        let (path, to) = (temp("damaged"), temp("damaged-cut"));
        sample_clip(&path);
        let good = fs::read(&path).unwrap();
        let end = good.windows(4).position(|w| w == b"mdat").unwrap();
        // Every place was tried once; one in thirteen is enough each time.
        for at in (0..end).step_by(13) {
            for value in [0, 1, 0x7F, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;
                fs::write(&path, bad).unwrap();
                let Ok(tracks) = read(&mut File::open(&path).unwrap()) else { continue };
                let seconds = length(&path).unwrap();
                assert!(seconds.is_finite() && seconds >= 0.0, "{at} {value}");
                if at % 7 == 0 {
                    let _ = write(File::open(&path).unwrap(), &to, &tracks);
                }
            }
        }
        let _ = (fs::remove_file(&path), fs::remove_file(&to));
    }

    #[test]
    fn the_players_of_windows_get_the_whole_sound() {
        let (ours, theirs, copy) = (temp("ours"), temp("theirs"), temp("whole"));
        sample_clip(&ours);
        assert!(!for_windows(&ours, &copy).unwrap() && !copy.exists());
        // As Medal does: the mix is only the first sound.
        let tracks = read(&mut File::open(&ours).unwrap()).unwrap();
        let layout = mp4::layout(&tracks.iter().map(|t| t.track.clone()).collect::<Vec<_>>(), None);
        super::copy(&mut File::open(&ours).unwrap(), &theirs, &layout, &tracks).unwrap();
        assert!(for_windows(&theirs, &copy).unwrap());
        let (before, after) = (numbers(&theirs), numbers(&copy));
        assert_eq!(after, before[..2]);
        assert_eq!(read(&mut File::open(&copy).unwrap()).unwrap()[1].track.name, "Tout");
        // The mix already wins.
        let set = |tracks: &mut [Stored], i: usize, to: u32| {
            if let Codec::Aac { bitrate, .. } = &mut tracks[i].track.codec {
                *bitrate = to;
            }
        };
        let mut tracks = tracks;
        set(&mut tracks, 1, 200_000);
        let layout = mp4::layout(&tracks.iter().map(|t| t.track.clone()).collect::<Vec<_>>(), None);
        super::copy(&mut File::open(&ours).unwrap(), &theirs, &layout, &tracks).unwrap();
        assert!(!for_windows(&theirs, &copy).unwrap());
        // And it still does in what Replik writes.
        set(&mut tracks, 1, 100_000);
        write(File::open(&ours).unwrap(), &theirs, &tracks).unwrap();
        assert!(!for_windows(&theirs, &copy).unwrap());
        [ours, theirs, copy].iter().for_each(|p| fs::remove_file(p).unwrap());
    }

    #[test]
    fn other_files_are_refused() {
        let path = temp("other");
        fs::write(&path, b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x08moov").unwrap();
        assert!(cut(&path, &temp("never"), 0.0, 1.0, |_, _| panic!()).is_err());
        fs::write(&path, [0u8; 64]).unwrap();
        assert!(cut(&path, &temp("never"), 0.0, 1.0, |_, _| panic!()).is_err());
        fs::remove_file(&path).unwrap();
        assert!(!temp("never").exists());
    }
}
