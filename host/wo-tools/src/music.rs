//! The soundtrack as XA-ADPCM: the user's CD-DA tracks, encoded into a few
//! interleaved song files that ride inside the ISO (`mkisopsx --xa-file`),
//! so the disc is the data track alone.
//!
//! One XA file holds up to four 37.8 kHz stereo songs at single speed (a
//! song is every fourth sector). Every song in a file takes the file's
//! length, so the tracks are grouped by length: sorted longest first, four
//! to a file. The game finds a track's song through `WO_MUSIC_MAP`
//! (game/src/music/xa.rs): `file.channel` for each track, in track order.
//!
//! The encoder is the pinned SDK's `psx-audio-cook xa-encode`. Its output
//! is kept in build/music and reused while the source tracks and the SDK
//! pin are unchanged; the WAVs it reads are written beside it and removed.

use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::build::{MusicTrack, Paths};
use crate::json::{self, Value};
use crate::util::{self, arg, read_text, run, write, Error, Result};

const SECTOR: u64 = 2352;
/// An XA file's sectors as the encoder writes and `mkisopsx --xa-file` reads them.
const XA_SECTOR: u64 = 2336;
/// The source CUE's two-second pregap, which a CD-DA track's audio follows.
const PREGAP_SECTORS: u64 = 150;
/// Songs per file: 37.8 kHz stereo at single speed (`xa-encode`).
pub const SONGS_PER_FILE: usize = 4;
/// Subheader file number of the first song file (the intro movie's is 1).
pub const FILE_NUMBER_BASE: usize = 2;

/// The encoded soundtrack.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The XA files, in file order (`MUSIC1.XA`, ...).
    pub files: Vec<PathBuf>,
    /// `file.channel` per track in track order, comma separated: the
    /// game's `WO_MUSIC_MAP`.
    pub map: String,
}

/// Which file and channel each track's song goes to: tracks sorted by
/// length, longest first, `SONGS_PER_FILE` to a file, each file's songs in
/// track order. Returns, per track, `(file, channel)`.
pub fn assignment(lengths: &[u64]) -> Vec<(usize, usize)> {
    let mut order: Vec<usize> = (0..lengths.len()).collect();
    order.sort_by(|&a, &b| lengths[b].cmp(&lengths[a]).then(a.cmp(&b)));
    let mut slot = vec![(0, 0); lengths.len()];
    for (file, group) in order.chunks(SONGS_PER_FILE).enumerate() {
        let mut group = group.to_vec();
        group.sort_unstable();
        for (channel, track) in group.into_iter().enumerate() {
            slot[track] = (file, channel);
        }
    }
    slot
}

/// The `WO_MUSIC_MAP` text of an assignment.
pub fn map_text(slots: &[(usize, usize)]) -> String {
    slots
        .iter()
        .map(|(file, channel)| format!("{file}.{channel}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// A 44-byte RIFF header for 16-bit stereo PCM at 44.1 kHz.
pub fn wav_header(data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&2u16.to_le_bytes());
    h[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    h[28..32].copy_from_slice(&(44_100u32 * 4).to_le_bytes());
    h[32..34].copy_from_slice(&4u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

/// A raw CD-DA file (pregap first) as a WAV of its audio.
fn raw_to_wav(raw: &Path, wav: &Path) -> Result<()> {
    let mut source = fs::File::open(raw)?;
    let data = source.metadata()?.len() - PREGAP_SECTORS * SECTOR;
    source.seek(SeekFrom::Start(PREGAP_SECTORS * SECTOR))?;
    let data = u32::try_from(data).map_err(|_| Error::new("a CD-DA track is over 4 GiB"))?;
    let mut out = std::io::BufWriter::new(fs::File::create(wav)?);
    out.write_all(&wav_header(data))?;
    std::io::copy(&mut source.take(data as u64), &mut out)?;
    out.flush()?;
    Ok(())
}

/// What an encoded file depends on: the pin and each source track.
fn key(paths: &Paths, group: &[&MusicTrack]) -> Result<String> {
    let pin = json::parse(&read_text(&paths.root.join("sdk.lock.json"))?)?;
    let mut key = pin.get("revision").and_then(Value::as_str).ok_or("sdk.lock.json has no revision")?.to_string();
    for (source, _) in group {
        let meta = fs::metadata(source)?;
        let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        key += &format!("\n{} {} {modified}", source.display(), meta.len());
    }
    Ok(key)
}

/// Encode the tracks into `build/music` (unless a current encode is
/// there) and describe the result.
pub fn encode(paths: &Paths, tracks: &[MusicTrack]) -> Result<Plan> {
    let dir = paths.build.join("music");
    fs::create_dir_all(&dir)?;
    let lengths = tracks
        .iter()
        .map(|(source, _)| Ok(fs::metadata(source)?.len() / SECTOR - PREGAP_SECTORS))
        .collect::<Result<Vec<u64>>>()?;
    let slots = assignment(&lengths);
    let files = slots.iter().map(|s| s.0 + 1).max().unwrap_or(0);
    let mut plan = Plan { files: Vec::new(), map: map_text(&slots) };
    for file in 0..files {
        let group: Vec<&MusicTrack> = (0..tracks.len())
            .filter(|&t| slots[t].0 == file)
            .map(|t| &tracks[t])
            .collect();
        let xa = dir.join(format!("MUSIC{}.XA", file + 1));
        let stamp = dir.join(format!("MUSIC{}.key", file + 1));
        let key = key(paths, &group)?;
        let current = xa.exists() && read_text(&stamp).is_ok_and(|have| have == key);
        if !current {
            let _ = fs::remove_file(&stamp);
            encode_file(paths, &dir, &xa, file, &group)?;
            write(&stamp, &key)?;
        }
        plan.files.push(xa);
    }
    Ok(plan)
}

fn encode_file(paths: &Paths, dir: &Path, xa: &Path, file: usize, group: &[&MusicTrack]) -> Result<()> {
    let mut wavs = Vec::new();
    for (channel, (source, _)) in group.iter().enumerate() {
        let wav = dir.join(format!("song{file}_{channel}.wav"));
        raw_to_wav(source, &wav)?;
        wavs.push(wav);
    }
    let mut command = vec![
        arg("cargo"),
        arg("run"),
        arg("--release"),
        arg("--manifest-path"),
        arg(paths.sdk.join("crates/psx-audio-cook/Cargo.toml")),
        arg("--"),
        arg("xa-encode"),
        arg(xa),
        arg("--rate"),
        arg("37800"),
        arg("--speed"),
        arg("1"),
        arg("--file"),
        arg((FILE_NUMBER_BASE + file).to_string()),
        arg("--manifest"),
        arg(dir.join(format!("MUSIC{}.json", file + 1))),
    ];
    command.extend(wavs.iter().map(arg));
    let result = run(&command, None, None);
    for wav in &wavs {
        let _ = fs::remove_file(wav);
    }
    result?;
    // mkisopsx takes raw 2336-byte sectors.
    let bytes = fs::metadata(xa)?.len();
    util::ensure(bytes % XA_SECTOR == 0, || format!("{} is not whole 2336-byte sectors", xa.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_first_four_to_a_file() {
        let lengths = [30, 50, 10, 40, 20, 60, 5, 45, 35, 25, 15];
        let slots = assignment(&lengths);
        // Longest four (60, 50, 45, 40) are tracks 5, 1, 7, 3: file 0 in
        // track order.
        assert_eq!(slots[1], (0, 0));
        assert_eq!(slots[3], (0, 1));
        assert_eq!(slots[5], (0, 2));
        assert_eq!(slots[7], (0, 3));
        // The three shortest share the last file.
        assert_eq!(slots[2], (2, 0));
        assert_eq!(slots[6], (2, 1));
        assert_eq!(slots[10], (2, 2));
        assert_eq!(map_text(&slots[..3]), "1.0,0.0,2.0");
    }

    #[test]
    fn wav_header_sizes() {
        let h = wav_header(2352 * 10);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 23520);
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 23556);
    }
}
