//! Keeps the last minutes of encoded packets in a fixed-size file, so that a
//! long replay costs disk space and not RAM. Only the index stays in memory.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Packets are grouped before touching the disk.
const FLUSH_AT: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packet {
    pub stream: u8,
    pub key: bool,
    /// 100 ns units since the program started.
    pub time: i64,
    pub size: u32,
    /// Position in the endless stream; the file wraps around.
    pub offset: u64,
}

pub struct Ring {
    path: PathBuf,
    file: File,
    capacity: u64,
    keep: i64,
    written: u64,
    pending: Vec<u8>,
    index: VecDeque<Packet>,
}

fn write_wrapped(file: &mut File, capacity: u64, offset: u64, data: &[u8]) -> io::Result<()> {
    let at = offset % capacity;
    let first = data.len().min((capacity - at) as usize);
    file.seek(SeekFrom::Start(at))?;
    file.write_all(&data[..first])?;
    if first < data.len() {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&data[first..])?;
    }
    Ok(())
}

fn read_at(file: &File, mut at: u64, mut out: &mut [u8]) -> io::Result<()> {
    while !out.is_empty() {
        #[cfg(windows)]
        let count = std::os::windows::fs::FileExt::seek_read(file, out, at)?;
        #[cfg(not(windows))]
        let count = std::os::unix::fs::FileExt::read_at(file, out, at)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        at += count as u64;
        out = &mut out[count..];
    }
    Ok(())
}

impl Ring {
    /// `keep` is the history to retain, in 100 ns units.
    pub fn create(path: &Path, capacity: u64, keep: i64) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).truncate(true).read(true).write(true).open(path)?;
        Ok(Self {
            path: path.into(),
            file,
            capacity,
            keep,
            written: 0,
            pending: Vec::with_capacity(FLUSH_AT * 2),
            index: VecDeque::new(),
        })
    }

    pub fn push(&mut self, stream: u8, key: bool, time: i64, data: &[u8]) -> io::Result<()> {
        let offset = self.written + self.pending.len() as u64;
        self.pending.extend_from_slice(data);
        self.index.push_back(Packet { stream, key, time, size: data.len() as u32, offset });
        let end = offset + data.len() as u64;
        while let Some(p) = self.index.front() {
            if p.time < time - self.keep || p.offset + self.capacity < end {
                self.index.pop_front();
            } else {
                break;
            }
        }
        if self.pending.len() >= FLUSH_AT { self.flush() } else { Ok(()) }
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = write_wrapped(&mut self.file, self.capacity, self.written, &self.pending);
        self.written += self.pending.len() as u64;
        self.pending.clear();
        if result.is_err() {
            // The disk is full, for instance. Better to lose these minutes than
            // to keep everything in memory, or to believe that they are there.
            self.index.clear();
        }
        result
    }

    /// Freezes the current index. The packets stay readable until the file
    /// wraps over them, which the spare capacity delays well past a save.
    pub fn snapshot(&mut self) -> io::Result<Snapshot> {
        self.flush()?;
        Ok(Snapshot {
            file: File::open(&self.path)?,
            capacity: self.capacity,
            packets: self.index.iter().copied().collect(),
        })
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub struct Snapshot {
    file: File,
    capacity: u64,
    pub packets: Vec<Packet>,
}

impl Snapshot {
    /// Several threads may read at once.
    pub fn read(&self, p: &Packet, out: &mut Vec<u8>) -> io::Result<()> {
        let start = out.len();
        out.resize(start + p.size as usize, 0);
        let at = p.offset % self.capacity;
        let first = (p.size as usize).min((self.capacity - at) as usize);
        read_at(&self.file, at, &mut out[start..start + first])?;
        read_at(&self.file, 0, &mut out[start + first..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("replik-{}-{name}", std::process::id()))
    }

    #[test]
    fn packets_survive_wrapping() {
        let path = temp("wrap");
        let mut ring = Ring::create(&path, 3 * 1024 * 1024, i64::MAX / 2).unwrap();
        for i in 0..2000u32 {
            ring.push(0, i % 10 == 0, i as i64, &vec![(i % 251) as u8; 5000 + i as usize]).unwrap();
        }
        let snap = ring.snapshot().unwrap();
        assert!(snap.packets.len() > 300);
        assert_eq!(snap.packets.last().unwrap().time, 1999);
        for p in snap.packets.clone() {
            let mut data = Vec::new();
            snap.read(&p, &mut data).unwrap();
            assert_eq!(data.len(), 5000 + p.time as usize);
            assert!(data.iter().all(|b| *b == (p.time % 251) as u8), "packet {}", p.time);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_full_disk_does_not_fill_the_memory() {
        let mut ring = Ring::create(&temp("full"), 1 << 24, i64::MAX / 2).unwrap();
        let good = std::mem::replace(&mut ring.file, OpenOptions::new().write(true).open("/dev/full").unwrap());
        let failures = (0..1000).filter(|i| ring.push(0, true, *i, &[7; 10_000]).is_err()).count();
        assert!(failures > 10 && ring.pending.capacity() <= FLUSH_AT * 2 && ring.index.len() < 100);
        // There is room again.
        ring.file = good;
        ring.flush().unwrap();
        ring.push(0, true, 2000, &[1, 2, 3]).unwrap();
        let snap = ring.snapshot().unwrap();
        let mut data = Vec::new();
        snap.read(snap.packets.last().unwrap(), &mut data).unwrap();
        assert_eq!(data, [1, 2, 3]);
    }

    #[test]
    fn old_packets_are_forgotten() {
        let path = temp("age");
        let mut ring = Ring::create(&path, 1 << 20, 100).unwrap();
        (0..500).for_each(|i| ring.push(0, true, i, &[1, 2, 3]).unwrap());
        let snap = ring.snapshot().unwrap();
        assert_eq!(snap.packets.first().unwrap().time, 399);
        drop(ring);
        assert!(!path.exists());
    }
}
