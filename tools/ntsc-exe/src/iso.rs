//! Reads files from the data track of a CD image: a `.cue` with its
//! `.bin` tracks, or a raw MODE2/2352 or 2048-byte `.bin`/`.iso`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub struct Disc {
    file: File,
    /// Bytes per sector in the image, and where user data starts in one.
    sector_size: u64,
    data_offset: u64,
}

impl Disc {
    pub fn open(path: &Path) -> Result<Self, String> {
        let data_track = if has_extension(path, "cue") { first_track(path)? } else { path.to_path_buf() };
        let mut file = File::open(&data_track).map_err(|e| format!("{}: {e}", data_track.display()))?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        // A raw sector starts with the 12-byte sync pattern.
        let mut sync = [0u8; 12];
        file.read_exact(&mut sync).map_err(|e| e.to_string())?;
        let raw = sync == [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];
        let (sector_size, data_offset) = if raw { (2352, 24) } else { (2048, 0) };
        if len % sector_size != 0 {
            return Err(format!("{}: not a whole number of {sector_size}-byte sectors", data_track.display()));
        }
        let mut disc = Self { file, sector_size, data_offset };
        if &disc.sector(16)?[1..6] != b"CD001" {
            return Err(format!("{}: no ISO 9660 volume descriptor", data_track.display()));
        }
        Ok(disc)
    }

    fn sector(&mut self, lba: u32) -> Result<[u8; 2048], String> {
        let mut data = [0u8; 2048];
        self.file
            .seek(SeekFrom::Start(lba as u64 * self.sector_size + self.data_offset))
            .and_then(|_| self.file.read_exact(&mut data))
            .map_err(|e| format!("sector {lba}: {e}"))?;
        Ok(data)
    }

    fn extent(&mut self, lba: u32, size: u32) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(size as usize);
        for i in 0..size.div_ceil(2048) {
            out.extend_from_slice(&self.sector(lba + i)?);
        }
        out.truncate(size as usize);
        Ok(out)
    }

    /// Reads a file by its path, case-insensitively (`WIPEOUT/TRACK02/TRACK.TRV`).
    pub fn read(&mut self, path: &str) -> Result<Vec<u8>, String> {
        let (lba, size) = self.locate(path)?;
        self.extent(lba, size)
    }

    /// A file's first sector and size.
    fn locate(&mut self, path: &str) -> Result<(u32, u32), String> {
        let pvd = self.sector(16)?;
        let (mut lba, mut size) = (le32(&pvd[158..]), le32(&pvd[166..]));
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for (depth, part) in parts.iter().enumerate() {
            let dir = self.extent(lba, size)?;
            let entry = entries(&dir)
                .find(|e| e.name.eq_ignore_ascii_case(part))
                .ok_or_else(|| format!("{path}: no {part} on the disc"))?;
            let last = depth + 1 == parts.len();
            if entry.is_dir == last {
                return Err(format!("{path}: {part} is {}", if entry.is_dir { "a directory" } else { "a file" }));
            }
            (lba, size) = (entry.lba, entry.size);
        }
        Ok((lba, size))
    }
}

struct Entry {
    name: String,
    lba: u32,
    size: u32,
    is_dir: bool,
}

fn entries(dir: &[u8]) -> impl Iterator<Item = Entry> + '_ {
    let mut at = 0usize;
    std::iter::from_fn(move || loop {
        if at >= dir.len() {
            return None;
        }
        let len = dir[at] as usize;
        if len == 0 {
            // Records never cross a sector; zero pads to the next one.
            at = (at / 2048 + 1) * 2048;
            continue;
        }
        let record = &dir[at..at + len];
        at += len;
        let name = &record[33..33 + record[32] as usize];
        if name == [0] || name == [1] {
            continue;
        }
        let name = String::from_utf8_lossy(name);
        return Some(Entry {
            name: name.split(';').next().unwrap_or_default().to_string(),
            lba: le32(&record[2..]),
            size: le32(&record[10..]),
            is_dir: record[25] & 2 != 0,
        });
    })
}

/// The file of the cue's first track, which holds the data.
fn first_track(cue: &Path) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(cue).map_err(|e| format!("{}: {e}", cue.display()))?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("FILE"))
        .ok_or_else(|| format!("{}: no FILE line", cue.display()))?;
    let name = line.split('"').nth(1).ok_or_else(|| format!("{}: FILE name is not quoted", cue.display()))?;
    Ok(cue.parent().unwrap_or(Path::new(".")).join(name))
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

impl Disc {
    /// Names, sizes and start sectors of the entries of a directory
    /// (`""` is the root); sub-directories end in `/`.
    pub fn list_dir(&mut self, path: &str) -> Result<Vec<(String, u32, u32)>, String> {
        let pvd = self.sector(16)?;
        let (mut lba, mut size) = (le32(&pvd[158..]), le32(&pvd[166..]));
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let dir = self.extent(lba, size)?;
            let entry = entries(&dir)
                .find(|e| e.name.eq_ignore_ascii_case(part) && e.is_dir)
                .ok_or_else(|| format!("{path}: no directory {part} on the disc"))?;
            (lba, size) = (entry.lba, entry.size);
        }
        let dir = self.extent(lba, size)?;
        Ok(entries(&dir).map(|e| (if e.is_dir { format!("{}/", e.name) } else { e.name }, e.size, e.lba)).collect())
    }
}
