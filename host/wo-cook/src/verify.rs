//! Which disc the cook accepts.
//!
//! The shipping build is the North American release, WipEout (USA),
//! SCUS-94301, and the cook reads the player's own copy of it. The disc is
//! recognised by the SHA-1 of its Track 1 as the Redump database lists it;
//! a different dump, a different release or a re-encoded image is refused
//! before anything is read from it. The PAL comparison profile instead takes
//! the European v1.1 disc (SCES_000.10), which `remote_angle` identifies by
//! its executable.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Redump, WipEout (USA), Track 1 (MODE2/2352, 24671 sectors).
pub const US_TRACK1_SHA1: &str = "a796fb38cc98620e3ce793ce3788e5f186a34f67";

const SECTOR: u64 = 2352;

/// What a refused disc is told.
fn expected(what: &str) -> String {
    format!(
        "{what}\nThe shipping build needs the original WipEout (USA) disc, SCUS-94301, as a Redump dump: \
         a .cue with its Track 1 .bin (and the audio tracks beside it), or the one-file .bin/.cue. \
         Track 1 must hash to SHA-1 {US_TRACK1_SHA1}. \
         (Other releases, re-encoded images and .iso files cannot be verified.)"
    )
}

/// Checks that `disc` is the US retail disc.
pub fn require_us_disc(disc: &Path) -> Result<(), String> {
    let (file, start, len) = track1(disc).map_err(|e| expected(&e))?;
    let got = sha1_range(&file, start, len).map_err(|e| expected(&format!("{}: {e}", file.display())))?;
    if got == US_TRACK1_SHA1 {
        Ok(())
    } else {
        Err(expected(&format!(
            "{}: Track 1 hashes to {got}, which is not the US disc.",
            disc.display()
        )))
    }
}

/// Track 1's file and byte range: the cue's first track, up to the next
/// track's pregap when both share one file, or the whole file otherwise. A
/// bare `.bin` is taken as Track 1 itself.
fn track1(disc: &Path) -> Result<(PathBuf, u64, Option<u64>), String> {
    let ext = disc.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "cue" => {}
        "bin" => return Ok((disc.to_path_buf(), 0, None)),
        _ => return Err(format!("{}: only a Redump .cue/.bin can be verified.", disc.display())),
    }
    let text = std::fs::read_to_string(disc).map_err(|e| format!("{}: {e}", disc.display()))?;
    let dir = disc.parent().unwrap_or(Path::new("."));
    let mut file: Option<PathBuf> = None;
    let mut tracks_in_file = 0;
    let mut track = 0u32;
    let mut first_file: Option<PathBuf> = None;
    let mut next_start: Option<u64> = None;
    let mut pre_index1: Option<u64> = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("FILE") {
            let name = rest.split('"').nth(1).ok_or_else(|| format!("{}: FILE name is not quoted", disc.display()))?;
            file = Some(dir.join(name));
            tracks_in_file = 0;
            if first_file.is_none() {
                first_file = file.clone();
            }
        } else if let Some(rest) = line.strip_prefix("TRACK") {
            track += 1;
            tracks_in_file += 1;
            let mode = rest.split_whitespace().nth(1).unwrap_or("");
            if track == 1 && mode != "MODE2/2352" {
                return Err(format!("{}: Track 1 is {mode}, not MODE2/2352.", disc.display()));
            }
            pre_index1 = None;
        } else if let Some(rest) = line.strip_prefix("INDEX") {
            // Only the second track of the first file ends Track 1 early.
            if track == 2 && tracks_in_file == 2 && file == first_file {
                let mut parts = rest.split_whitespace();
                let (index, msf) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let sectors = msf_sectors(msf).ok_or_else(|| format!("{}: bad INDEX time {msf}", disc.display()))?;
                if index == "00" {
                    pre_index1 = Some(sectors);
                    next_start = Some(sectors);
                } else if index == "01" && pre_index1.is_none() {
                    next_start = Some(sectors);
                }
            }
        }
    }
    let file = first_file.ok_or_else(|| format!("{}: no FILE line", disc.display()))?;
    Ok((file, 0, next_start.map(|s| s * SECTOR)))
}

fn msf_sectors(msf: &str) -> Option<u64> {
    let mut parts = msf.split(':').map(|p| p.parse::<u64>().ok());
    let (m, s, f) = (parts.next()??, parts.next()??, parts.next()??);
    Some((m * 60 + s) * 75 + f)
}

fn sha1_range(file: &Path, start: u64, len: Option<u64>) -> Result<String, String> {
    let mut f = File::open(file).map_err(|e| e.to_string())?;
    let total = f.metadata().map_err(|e| e.to_string())?.len();
    let mut left = len.unwrap_or(total.saturating_sub(start));
    if start + left > total {
        return Err("the file is shorter than the cue says".into());
    }
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    while left > 0 {
        let n = buf.len().min(left as usize);
        f.read_exact(&mut buf[..n]).map_err(|e| e.to_string())?;
        h.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(h.hex())
}

/// SHA-1 (FIPS 180-4), for naming a dump; not a security boundary.
struct Sha1 {
    h: [u32; 5],
    block: [u8; 64],
    filled: usize,
    total: u64,
}

impl Sha1 {
    fn new() -> Self {
        Sha1 { h: [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0], block: [0; 64], filled: 0, total: 0 }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total += data.len() as u64;
        while !data.is_empty() {
            let n = (64 - self.filled).min(data.len());
            self.block[self.filled..self.filled + n].copy_from_slice(&data[..n]);
            self.filled += n;
            data = &data[n..];
            if self.filled == 64 {
                let block = self.block;
                self.compress(&block);
                self.filled = 0;
            }
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 80];
        for (i, c) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = self.h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (h, v) in self.h.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }

    fn hex(mut self) -> String {
        let bits = self.total * 8;
        self.update(&[0x80]);
        while self.filled != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        self.h.iter().map(|v| format!("{v:08x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha1(data: &[u8]) -> String {
        let mut h = Sha1::new();
        h.update(data);
        h.hex()
    }

    #[test]
    fn sha1_known_vectors() {
        assert_eq!(sha1(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(sha1(long), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
        assert_eq!(sha1(&vec![b'a'; 1_000_000]), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wo-verify-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn one_file_image_ends_track1_at_the_next_pregap() {
        let dir = scratch("single");
        let data: Vec<u8> = (0..5 * SECTOR as usize).map(|i| (i * 7) as u8).collect();
        std::fs::write(dir.join("d.bin"), &data).unwrap();
        std::fs::write(
            dir.join("d.cue"),
            "FILE \"d.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 00:00:03\n    INDEX 01 00:02:03\n",
        )
        .unwrap();
        let (file, start, len) = track1(&dir.join("d.cue")).unwrap();
        assert_eq!((file, start, len), (dir.join("d.bin"), 0, Some(3 * SECTOR)));
        let got = sha1_range(&dir.join("d.bin"), 0, Some(3 * SECTOR)).unwrap();
        assert_eq!(got, sha1(&data[..3 * SECTOR as usize]));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn separate_track_files_hash_the_whole_first_file() {
        let dir = scratch("split");
        std::fs::write(dir.join("t1.bin"), vec![1u8; 2 * SECTOR as usize]).unwrap();
        std::fs::write(
            dir.join("d.cue"),
            "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\nFILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
        )
        .unwrap();
        let (file, _, len) = track1(&dir.join("d.cue")).unwrap();
        assert_eq!((file, len), (dir.join("t1.bin"), None));
        assert!(require_us_disc(&dir.join("d.cue")).unwrap_err().contains(US_TRACK1_SHA1));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn iso_and_cooked_modes_are_refused() {
        assert!(require_us_disc(Path::new("x.iso")).unwrap_err().contains("SCUS-94301"));
        let dir = scratch("mode");
        std::fs::write(dir.join("d.cue"), "FILE \"d.bin\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n").unwrap();
        assert!(require_us_disc(&dir.join("d.cue")).unwrap_err().contains("MODE2/2352"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn owner_us_disc_is_accepted_and_owner_pal_disc_is_refused() {
        let us = std::env::var("WO_US_TEST_DISC").expect("set WO_US_TEST_DISC to the owner US disc");
        require_us_disc(Path::new(&us)).unwrap();
        let pal = std::env::var("WO_ANGLE_TEST_DISC").expect("set WO_ANGLE_TEST_DISC to the owner PAL disc");
        let err = require_us_disc(Path::new(&pal)).unwrap_err();
        assert!(err.contains("not the US disc") && err.contains(US_TRACK1_SHA1), "{err}");
    }
}
