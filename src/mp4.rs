//! Minimal MP4 writer. The index (`moov`) comes first so clips start playing
//! before they are fully downloaded.

pub const MOVIE_TIMESCALE: u32 = 1000;

#[derive(Clone, Debug)]
pub struct Sample {
    pub size: u32,
    /// Duration in the track's timescale.
    pub duration: u32,
    pub key: bool,
}

#[derive(Clone, Debug)]
pub enum Codec {
    H264 { width: u16, height: u16, sps: Vec<u8>, pps: Vec<u8> },
    Aac { config: Vec<u8>, channels: u16, rate: u32, bitrate: u32 },
}

#[derive(Clone, Debug)]
pub struct Track {
    pub name: String,
    pub codec: Codec,
    pub timescale: u32,
    /// Delay before the first sample, in milliseconds.
    pub start_ms: u64,
    /// Whether players should use this track by default.
    pub enabled: bool,
    pub samples: Vec<Sample>,
}

/// A run of consecutive samples of one track, stored contiguously in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk {
    pub track: usize,
    pub first: usize,
    pub count: usize,
}

pub struct Layout {
    /// Everything that goes before the media data.
    pub header: Vec<u8>,
    /// Order in which the media data must follow the header.
    pub chunks: Vec<Chunk>,
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend(((body.len() + 8) as u32).to_be_bytes());
    out.extend(kind);
    out.extend(body);
    out
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.extend((((version as u32) << 24) | flags).to_be_bytes());
    b.extend(body);
    boxed(kind, &b)
}

fn u16b(v: &mut Vec<u8>, x: u16) {
    v.extend(x.to_be_bytes());
}
fn u32b(v: &mut Vec<u8>, x: u32) {
    v.extend(x.to_be_bytes());
}
fn u64b(v: &mut Vec<u8>, x: u64) {
    v.extend(x.to_be_bytes());
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

impl Track {
    fn media_duration(&self) -> u64 {
        self.samples.iter().map(|s| s.duration as u64).sum()
    }

    fn duration_ms(&self) -> u64 {
        self.media_duration() * MOVIE_TIMESCALE as u64 / self.timescale as u64
    }

    fn sample_entry(&self) -> Vec<u8> {
        let mut e = vec![0u8; 6];
        u16b(&mut e, 1);
        match &self.codec {
            Codec::H264 { width, height, sps, pps } => {
                e.extend([0u8; 16]);
                u16b(&mut e, *width);
                u16b(&mut e, *height);
                u32b(&mut e, 0x0048_0000);
                u32b(&mut e, 0x0048_0000);
                u32b(&mut e, 0);
                u16b(&mut e, 1);
                e.extend([0u8; 32]);
                u16b(&mut e, 0x18);
                u16b(&mut e, 0xffff);
                let profile = |i: usize| sps.get(i).copied().unwrap_or(0);
                let mut c = vec![1, profile(1), profile(2), profile(3), 0xff, 0xe1];
                u16b(&mut c, sps.len() as u16);
                c.extend(sps);
                c.push(1);
                u16b(&mut c, pps.len() as u16);
                c.extend(pps);
                if profile(1) >= 100 {
                    // High profile: 4:2:0, 8 bits, no SPS extension.
                    c.extend([0xfd, 0xf8, 0xf8, 0]);
                }
                e.extend(boxed(b"avcC", &c));
                // BT.709, limited range.
                let mut colr = b"nclx".to_vec();
                for _ in 0..3 {
                    u16b(&mut colr, 1);
                }
                colr.push(0);
                e.extend(boxed(b"colr", &colr));
                boxed(b"avc1", &e)
            }
            Codec::Aac { config, channels, rate, bitrate } => {
                e.extend([0u8; 8]);
                u16b(&mut e, *channels);
                u16b(&mut e, 16);
                u32b(&mut e, 0);
                u32b(&mut e, rate << 16);
                let mut dec = vec![0x40, 0x15, 0, 0, 0];
                u32b(&mut dec, *bitrate);
                u32b(&mut dec, *bitrate);
                dec.push(5);
                dec.push(config.len() as u8);
                dec.extend(config);
                let mut es = vec![0, 0, 0, 4, dec.len() as u8];
                es.extend(dec);
                es.extend([6, 1, 2]);
                let mut esds = vec![3, es.len() as u8];
                esds.extend(es);
                e.extend(full(b"esds", 0, 0, &esds));
                boxed(b"mp4a", &e)
            }
        }
    }

    fn sample_table(&self, chunks: &[(usize, u64)]) -> Vec<u8> {
        let mut stbl = Vec::new();
        let mut stsd = vec![0, 0, 0, 1];
        stsd.extend(self.sample_entry());
        stbl.extend(full(b"stsd", 0, 0, &stsd));

        let mut runs: Vec<(u32, u32)> = Vec::new();
        for s in &self.samples {
            match runs.last_mut() {
                Some((n, d)) if *d == s.duration => *n += 1,
                _ => runs.push((1, s.duration)),
            }
        }
        let mut stts = Vec::new();
        u32b(&mut stts, runs.len() as u32);
        for (n, d) in runs {
            u32b(&mut stts, n);
            u32b(&mut stts, d);
        }
        stbl.extend(full(b"stts", 0, 0, &stts));

        if matches!(self.codec, Codec::H264 { .. }) {
            let keys: Vec<u32> =
                self.samples.iter().enumerate().filter(|(_, s)| s.key).map(|(i, _)| i as u32 + 1).collect();
            let mut stss = Vec::new();
            u32b(&mut stss, keys.len() as u32);
            keys.iter().for_each(|k| u32b(&mut stss, *k));
            stbl.extend(full(b"stss", 0, 0, &stss));
        }

        let mut groups: Vec<(u32, u32)> = Vec::new();
        for (i, (count, _)) in chunks.iter().enumerate() {
            if groups.last().is_none_or(|(_, c)| *c != *count as u32) {
                groups.push((i as u32 + 1, *count as u32));
            }
        }
        let mut stsc = Vec::new();
        u32b(&mut stsc, groups.len() as u32);
        for (first, count) in groups {
            u32b(&mut stsc, first);
            u32b(&mut stsc, count);
            u32b(&mut stsc, 1);
        }
        stbl.extend(full(b"stsc", 0, 0, &stsc));

        let mut stsz = Vec::new();
        u32b(&mut stsz, 0);
        u32b(&mut stsz, self.samples.len() as u32);
        self.samples.iter().for_each(|s| u32b(&mut stsz, s.size));
        stbl.extend(full(b"stsz", 0, 0, &stsz));

        let mut co64 = Vec::new();
        u32b(&mut co64, chunks.len() as u32);
        chunks.iter().for_each(|(_, off)| u64b(&mut co64, *off));
        stbl.extend(full(b"co64", 0, 0, &co64));
        boxed(b"stbl", &stbl)
    }

    fn trak(&self, id: u32, chunks: &[(usize, u64)]) -> Vec<u8> {
        let video = matches!(self.codec, Codec::H264 { .. });
        let mut t = Vec::new();
        u64b(&mut t, 0);
        u64b(&mut t, 0);
        u32b(&mut t, id);
        u32b(&mut t, 0);
        u64b(&mut t, self.start_ms + self.duration_ms());
        u64b(&mut t, 0);
        u16b(&mut t, 0);
        u16b(&mut t, if video { 0 } else { 1 });
        u16b(&mut t, if video { 0 } else { 0x100 });
        u16b(&mut t, 0);
        MATRIX.iter().for_each(|m| u32b(&mut t, *m));
        let (w, h) = match self.codec {
            Codec::H264 { width, height, .. } => (width as u32, height as u32),
            _ => (0, 0),
        };
        u32b(&mut t, w << 16);
        u32b(&mut t, h << 16);
        let mut trak = full(b"tkhd", 1, if self.enabled { 3 } else { 2 }, &t);

        if self.start_ms > 0 {
            let mut elst = Vec::new();
            u32b(&mut elst, 2);
            u64b(&mut elst, self.start_ms);
            u64b(&mut elst, u64::MAX);
            u32b(&mut elst, 0x10000);
            u64b(&mut elst, self.duration_ms());
            u64b(&mut elst, 0);
            u32b(&mut elst, 0x10000);
            trak.extend(boxed(b"edts", &full(b"elst", 1, 0, &elst)));
        }

        let mut md = Vec::new();
        u64b(&mut md, 0);
        u64b(&mut md, 0);
        u32b(&mut md, self.timescale);
        u64b(&mut md, self.media_duration());
        u16b(&mut md, 0x55c4);
        u16b(&mut md, 0);
        let mut mdia = full(b"mdhd", 1, 0, &md);

        let mut hdlr = vec![0u8; 4];
        hdlr.extend(if video { b"vide" } else { b"soun" });
        hdlr.extend([0u8; 12]);
        hdlr.extend(self.name.as_bytes());
        hdlr.push(0);
        mdia.extend(full(b"hdlr", 0, 0, &hdlr));

        let mut minf =
            if video { full(b"vmhd", 0, 1, &[0u8; 8]) } else { full(b"smhd", 0, 0, &[0u8; 4]) };
        let mut dref = vec![0, 0, 0, 1];
        dref.extend(full(b"url ", 0, 1, &[]));
        minf.extend(boxed(b"dinf", &full(b"dref", 0, 0, &dref)));
        minf.extend(self.sample_table(chunks));
        mdia.extend(boxed(b"minf", &minf));
        trak.extend(boxed(b"mdia", &mdia));
        boxed(b"trak", &trak)
    }
}

/// Length of a clip made by Replik, from its first bytes, in milliseconds.
pub fn duration_ms(head: &[u8]) -> Option<u64> {
    let at = head.windows(4).position(|w| w == b"mvhd")? + 4;
    let number = |from: usize| Some(u32::from_be_bytes(head.get(at + from..at + from + 4)?.try_into().ok()?) as u64);
    // Version and flags, two dates, then the timescale, always the same in ours.
    match head.get(at)? {
        1 => Some(number(24)? << 32 | number(28)?),
        _ => (number(16)? * 1000).checked_div(number(12)?),
    }
}

/// Interleaves the tracks in half-second chunks, in playback order.
fn interleave(tracks: &[Track]) -> Vec<Chunk> {
    let mut cursor = vec![0usize; tracks.len()];
    let mut time: Vec<f64> = tracks.iter().map(|t| t.start_ms as f64 / 1000.0).collect();
    let mut chunks = Vec::new();
    loop {
        let next = (0..tracks.len())
            .filter(|&i| cursor[i] < tracks[i].samples.len())
            .min_by(|&a, &b| time[a].total_cmp(&time[b]));
        let Some(i) = next else { return chunks };
        let (track, first, begin) = (&tracks[i], cursor[i], time[i]);
        while cursor[i] < track.samples.len() && time[i] - begin < 0.5 {
            time[i] += track.samples[cursor[i]].duration as f64 / track.timescale as f64;
            cursor[i] += 1;
        }
        chunks.push(Chunk { track: i, first, count: cursor[i] - first });
    }
}

/// Browsers, Discord and VLC play the first sound of a file, but the players of
/// Windows play the last one, whatever its flags. So `again` is listed a second
/// time at the end. It points to the same data and only costs a few kilobytes.
pub fn layout(tracks: &[Track], again: Option<usize>) -> Layout {
    let chunks = interleave(tracks);
    let sizes: Vec<u64> = chunks
        .iter()
        .map(|c| tracks[c.track].samples[c.first..c.first + c.count].iter().map(|s| s.size as u64).sum())
        .collect();
    let media: u64 = sizes.iter().sum();

    let build = |base: u64| {
        let mut per_track: Vec<Vec<(usize, u64)>> = vec![Vec::new(); tracks.len()];
        let mut offset = base;
        for (c, size) in chunks.iter().zip(&sizes) {
            per_track[c.track].push((c.count, offset));
            offset += size;
        }
        let mut ftyp = b"isom".to_vec();
        u32b(&mut ftyp, 0x200);
        ftyp.extend(b"isomiso2avc1mp41");
        let mut out = boxed(b"ftyp", &ftyp);

        let mut mvhd = Vec::new();
        u64b(&mut mvhd, 0);
        u64b(&mut mvhd, 0);
        u32b(&mut mvhd, MOVIE_TIMESCALE);
        u64b(&mut mvhd, tracks.iter().map(|t| t.start_ms + t.duration_ms()).max().unwrap_or(0));
        u32b(&mut mvhd, 0x10000);
        u16b(&mut mvhd, 0x100);
        mvhd.extend([0u8; 10]);
        MATRIX.iter().for_each(|m| u32b(&mut mvhd, *m));
        mvhd.extend([0u8; 24]);
        u32b(&mut mvhd, (tracks.len() + again.iter().len()) as u32 + 1);
        let mut moov = full(b"mvhd", 1, 0, &mvhd);
        for (i, t) in tracks.iter().enumerate() {
            moov.extend(t.trak(i as u32 + 1, &per_track[i]));
        }
        if let Some(i) = again {
            let copy = Track { enabled: false, ..tracks[i].clone() };
            moov.extend(copy.trak(tracks.len() as u32 + 1, &per_track[i]));
        }
        out.extend(boxed(b"moov", &moov));
        u32b(&mut out, 1);
        out.extend(b"mdat");
        u64b(&mut out, media + 16);
        out
    };
    // Offsets are always 64-bit, so the header size does not depend on them.
    let base = build(0).len() as u64;
    Layout { header: build(base), chunks }
}

/// Yields the NAL units of an Annex B stream, without their start codes.
fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (n, &(_, begin)) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |s| s.0);
        while end > begin && data[end - 1] == 0 {
            end -= 1;
        }
        if end > begin {
            out.push(&data[begin..end]);
        }
    }
    out
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct ParameterSets {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

/// Converts an encoder access unit to the MP4 layout, keeping parameter sets aside.
pub fn annexb_to_mp4(data: &[u8], sets: &mut ParameterSets) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for nal in nal_units(data) {
        match nal[0] & 0x1f {
            7 => sets.sps = nal.to_vec(),
            8 => sets.pps = nal.to_vec(),
            9 => {}
            _ => {
                out.extend((nal.len() as u32).to_be_bytes());
                out.extend(nal);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(codec: Codec, timescale: u32, duration: u32, n: usize, start_ms: u64) -> Track {
        let samples = (0..n).map(|i| Sample { size: 10 + i as u32, duration, key: i % 60 == 0 }).collect();
        Track { name: "t".into(), codec, timescale, start_ms, enabled: true, samples }
    }

    fn two_tracks() -> Vec<Track> {
        let v = Codec::H264 { width: 1920, height: 1080, sps: vec![0x67, 100, 0, 42], pps: vec![0x68, 1] };
        let a = Codec::Aac { config: vec![0x11, 0x90], channels: 2, rate: 48000, bitrate: 192000 };
        vec![track(v, 90000, 1500, 180, 0), track(a, 48000, 1024, 140, 20)]
    }

    #[test]
    fn splits_units_and_keeps_parameter_sets_apart() {
        let stream = [0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 5, 0, 0, 1, 0x68, 6, 0, 0, 0, 1, 0x65, 1, 0, 0, 3, 2];
        let mut sets = ParameterSets::default();
        assert_eq!(annexb_to_mp4(&stream, &mut sets), [0, 0, 0, 6, 0x65, 1, 0, 0, 3, 2]);
        assert_eq!(sets, ParameterSets { sps: vec![0x67, 5], pps: vec![0x68, 6] });
    }

    #[test]
    fn every_sample_is_stored_once_and_in_order() {
        let tracks = two_tracks();
        let l = layout(&tracks, None);
        for (i, t) in tracks.iter().enumerate() {
            let mut next = 0;
            for c in l.chunks.iter().filter(|c| c.track == i) {
                assert_eq!(c.first, next);
                next += c.count;
            }
            assert_eq!(next, t.samples.len());
        }
    }

    #[test]
    fn first_chunk_offset_points_right_after_the_header() {
        let l = layout(&two_tracks(), None);
        let at = l.header.windows(4).position(|w| w == b"co64").unwrap();
        let offset = u64::from_be_bytes(l.header[at + 12..at + 20].try_into().unwrap());
        assert_eq!(offset, l.header.len() as u64);
        let media: u64 = two_tracks().iter().flat_map(|t| &t.samples).map(|s| s.size as u64).sum();
        let declared = u64::from_be_bytes(l.header[l.header.len() - 8..].try_into().unwrap());
        assert_eq!(declared, media + 16);
    }

    #[test]
    fn the_length_of_a_clip_is_in_its_first_bytes() {
        let l = layout(&two_tracks(), None);
        assert_eq!(duration_ms(&l.header[..128]), Some(3006));
        assert_eq!(duration_ms(b"not a clip"), None);
    }

    #[test]
    fn a_track_listed_again_points_to_the_same_data() {
        let (once, twice) = (layout(&two_tracks(), None), layout(&two_tracks(), Some(1)));
        assert_eq!(once.chunks, twice.chunks);
        let find = |kind: &[u8]| {
            let at = |w: &(usize, &[u8])| w.1 == kind;
            twice.header.windows(4).enumerate().filter(at).map(|(i, _)| i).collect::<Vec<_>>()
        };
        let table = |at: usize| {
            let size = u32::from_be_bytes(twice.header[at - 4..at].try_into().unwrap()) as usize;
            &twice.header[at..at + size - 4]
        };
        let offsets = find(b"co64");
        assert_eq!((find(b"trak").len(), offsets.len()), (3, 3));
        assert_eq!(table(offsets[1]), table(offsets[2]));
        assert_ne!(table(offsets[0]), table(offsets[1]));
    }
}
