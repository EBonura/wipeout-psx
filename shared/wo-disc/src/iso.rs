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
    /// Every file as `(path, (lba, size))`, directory order, depth first. A directory cycle, an excessive
    /// depth or a malformed record is an error.
    pub fn files(&mut self) -> Result<Vec<(String, (u32, u32))>, String> {
        let pvd = self.sector(16)?;
        let mut found = Vec::new();
        let mut visited = std::collections::BTreeSet::new();
        self.walk((le32(&pvd[158..]), le32(&pvd[166..])), "", 0, &mut visited, &mut found)?;
        Ok(found)
    }

    fn walk(
        &mut self,
        directory: (u32, u32),
        prefix: &str,
        depth: u32,
        visited: &mut std::collections::BTreeSet<u32>,
        found: &mut Vec<(String, (u32, u32))>,
    ) -> Result<(), String> {
        if depth > 16 {
            return Err("excessive directory depth".into());
        }
        if !visited.insert(directory.0) {
            return Err(format!("directory cycle at {prefix}"));
        }
        let data = self.extent(directory.0, directory.1)?;
        validate_directory(&data)?;
        for e in entries(&data) {
            let path = format!("{prefix}/{}", e.name);
            if e.is_dir {
                self.walk((e.lba, e.size), &path, depth + 1, visited, found)?;
            } else {
                found.push((path, (e.lba, e.size)));
            }
        }
        Ok(())
    }

    /// Every file as `(path without the leading slash, size)`, sorted; an empty disc is an error.
    pub fn inventory(&mut self) -> Result<Vec<(String, u32)>, String> {
        let mut files: Vec<(String, u32)> = self
            .files()?
            .into_iter()
            .map(|(path, (_, size))| (path.trim_start_matches('/').to_string(), size))
            .collect();
        if files.is_empty() {
            return Err("empty retail inventory".into());
        }
        files.sort();
        Ok(files)
    }
    pub fn open(path: &Path) -> Result<Self, String> {
        let data_track = if has_extension(path, "cue") {
            first_track(path)?
        } else {
            path.to_path_buf()
        };
        let mut file =
            File::open(&data_track).map_err(|e| format!("{}: {e}", data_track.display()))?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        // A raw sector starts with the 12-byte sync pattern.
        let mut sync = [0u8; 12];
        file.read_exact(&mut sync).map_err(|e| e.to_string())?;
        let raw = sync
            == [
                0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0,
            ];
        let (sector_size, data_offset) = if raw { (2352, 24) } else { (2048, 0) };
        if len % sector_size != 0 {
            return Err(format!(
                "{}: not a whole number of {sector_size}-byte sectors",
                data_track.display()
            ));
        }
        let mut disc = Self {
            file,
            sector_size,
            data_offset,
        };
        if &disc.sector(16)?[1..6] != b"CD001" {
            return Err(format!(
                "{}: no ISO 9660 volume descriptor",
                data_track.display()
            ));
        }
        Ok(disc)
    }

    /// One sector's 2048 user bytes.
    pub fn sector(&mut self, lba: u32) -> Result<[u8; 2048], String> {
        let mut data = [0u8; 2048];
        self.file
            .seek(SeekFrom::Start(
                lba as u64 * self.sector_size + self.data_offset,
            ))
            .and_then(|_| self.file.read_exact(&mut data))
            .map_err(|e| format!("sector {lba}: {e}"))?;
        Ok(data)
    }

    /// `size` bytes from sector `lba` on.
    pub fn extent(&mut self, lba: u32, size: u32) -> Result<Vec<u8>, String> {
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

    /// A CD-XA file's sectors as 2336-byte records (subheader and the
    /// 2328 bytes after it), the layout an interleaved movie's audio
    /// sectors need. Only a raw image keeps them; `Ok(None)` when the file
    /// is not on the disc.
    pub fn read_xa(&mut self, path: &str) -> Result<Option<Vec<u8>>, String> {
        if self.sector_size != 2352 {
            return Err(format!(
                "{path}: XA sectors need a raw MODE2/2352 image, not a 2048-byte one"
            ));
        }
        let Ok((lba, size)) = self.locate(path) else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(size.div_ceil(2048) as usize * 2336);
        let mut raw = [0u8; 2336];
        for i in 0..size.div_ceil(2048) {
            self.file
                .seek(SeekFrom::Start((lba + i) as u64 * 2352 + 16))
                .and_then(|_| self.file.read_exact(&mut raw))
                .map_err(|e| format!("sector {}: {e}", lba + i))?;
            out.extend_from_slice(&raw);
        }
        Ok(Some(out))
    }

    /// A file's first sector and size.
    fn locate(&mut self, path: &str) -> Result<(u32, u32), String> {
        let pvd = self.sector(16)?;
        let (mut lba, mut size) = (le32(&pvd[158..]), le32(&pvd[166..]));
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for (depth, part) in parts.iter().enumerate() {
            let dir = self.extent(lba, size)?;
            validate_directory(&dir)?;
            let entry = entries(&dir)
                .find(|e| e.name.eq_ignore_ascii_case(part))
                .ok_or_else(|| format!("{path}: no {part} on the disc"))?;
            let last = depth + 1 == parts.len();
            if entry.is_dir == last {
                return Err(format!(
                    "{path}: {part} is {}",
                    if entry.is_dir {
                        "a directory"
                    } else {
                        "a file"
                    }
                ));
            }
            (lba, size) = (entry.lba, entry.size);
        }
        Ok((lba, size))
    }
}

fn validate_directory(data: &[u8]) -> Result<(), String> {
    let mut at = 0;
    while at < data.len() {
        let len = data[at] as usize;
        if len == 0 {
            at = (at / 2048 + 1) * 2048;
            continue;
        }
        if len < 34 || at + len > data.len() || at % 2048 + len > 2048 {
            return Err(format!("malformed ISO directory record at {at}"));
        }
        if 33 + data[at + 32] as usize > len {
            return Err(format!("truncated ISO directory name at {at}"));
        }
        at += len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_directory_is_visible_failure() {
        assert!(validate_directory(&[3, 0, 0]).is_err());
        let mut data = vec![0; 34];
        data[0] = 34;
        data[32] = 9;
        assert!(validate_directory(&data).is_err());
    }
    #[test]
    fn padded_directory_is_valid() {
        assert!(validate_directory(&[0; 2048]).is_ok());
    }
    #[test]
    fn malformed_cue_is_visible_failure() {
        let path =
            std::env::temp_dir().join(format!("wo-disc-cue-{}.cue", std::process::id()));
        std::fs::write(&path, "TRACK 01 MODE2/2352\n").unwrap();
        assert!(first_track(&path).unwrap_err().contains("no FILE"));
        std::fs::write(&path, "FILE unquoted.bin BINARY\n").unwrap();
        assert!(first_track(&path).unwrap_err().contains("not quoted"));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn malformed_path_traversal_fails_without_panicking() {
        let path = std::env::temp_dir().join(format!(
            "wo-disc-traversal-{}.iso",
            std::process::id()
        ));
        let mut bytes = vec![0; 21 * 2048];
        let pvd = &mut bytes[16 * 2048..17 * 2048];
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[158..162].copy_from_slice(&20u32.to_le_bytes());
        pvd[166..170].copy_from_slice(&2048u32.to_le_bytes());
        bytes[20 * 2048] = 3;
        std::fs::write(&path, bytes).unwrap();
        let mut disc = Disc::open(&path).unwrap();
        assert!(disc.read("BAD").unwrap_err().contains("malformed"));
        std::fs::remove_file(path).unwrap();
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
pub fn first_track(cue: &Path) -> Result<PathBuf, String> {
    let text = std::fs::read_to_string(cue).map_err(|e| format!("{}: {e}", cue.display()))?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("FILE"))
        .ok_or_else(|| format!("{}: no FILE line", cue.display()))?;
    let name = line
        .split('"')
        .nth(1)
        .ok_or_else(|| format!("{}: FILE name is not quoted", cue.display()))?;
    Ok(cue.parent().unwrap_or(Path::new(".")).join(name))
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
