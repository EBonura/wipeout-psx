//! The intro movie, streamed as-is from the user's own disc.
//!
//! The PAL disc boots `PALANIM.EXE`, which plays `WOPAL.AV`, and the US disc
//! `NTSCANIM.EXE`, which plays `WONTSC.AV`; either returns to the game. The
//! PAL file is an STR movie (320x192, 25 frames a second, bitstream version
//! 1), the US one the same format at 320x192 (2336 frames, bitstream version
//! 1; the player paces by sector delivery, so the rate needs no setting).
//! Both interleave XA-ADPCM stereo audio interleaved one sector in eight. The SDK
//! player decodes that bitstream and the drive plays the audio sectors
//! itself, so the cook copies the file's raw sectors (subheader and data,
//! 2336 bytes each) to `data/fmv/INTRO.STR` for `mkisopsx --xa-file` and
//! measures what the guest has to size its buffers for: every frame is
//! decoded here once, so a movie the player cannot decode fails the build,
//! not the console.

use std::path::Path;

use psx_fmv::bitstream as bs;
use psx_fmv::stream::{Chunk, FrameAssembler, CHUNK_PAYLOAD_BYTES, MAX_CHUNKS};

use crate::iso::Disc;

/// Where each release keeps its movie: Europe, then US.
const SOURCES: &[&str] = &["WOPAL.AV", "WONTSC.AV"];
/// Raw XA sector record: 8-byte subheader and 2328 bytes.
const XA_SECTOR: usize = 2336;
const SUBMODE_AUDIO: u8 = 0x04;
const SUBMODE_FORM2: u8 = 0x20;

#[derive(Default)]
struct Movie {
    frames: u32,
    width: u16,
    height: u16,
    max_chunks: u16,
    rle_words: usize,
    xa: Option<(u8, u8)>,
    video_sectors: u32,
    audio_sectors: u32,
    other_sectors: u32,
    versions: [u32; 4],
}

fn measure(raw: &[u8]) -> Result<Movie, String> {
    let mut m = Movie::default();
    let mut asm = FrameAssembler::new();
    let mut frame = vec![0u8; MAX_CHUNKS as usize * CHUNK_PAYLOAD_BYTES];
    let mut rle = vec![0u16; 1 << 17];
    for (i, sector) in raw.chunks_exact(XA_SECTOR).enumerate() {
        let (sub, data) = sector.split_at(8);
        let submode = sub[2];
        if submode & SUBMODE_AUDIO != 0 {
            if submode & SUBMODE_FORM2 == 0 {
                return Err(format!("intro sector {i}: an audio sector outside Form 2"));
            }
            let at = (sub[0], sub[1]);
            match m.xa {
                None => m.xa = Some(at),
                Some(xa) if xa != at => return Err(format!("intro sector {i}: audio from file/channel {at:?}, earlier {xa:?}")),
                Some(_) => {}
            }
            m.audio_sectors += 1;
            continue;
        }
        let user = &data[..2048];
        let Some(chunk) = Chunk::parse(user) else {
            m.other_sectors += 1;
            continue;
        };
        if submode & SUBMODE_FORM2 != 0 {
            return Err(format!("intro sector {i}: a video sector in Form 2"));
        }
        m.video_sectors += 1;
        m.max_chunks = m.max_chunks.max(chunk.count);
        let Some(done) = asm.add(user, &mut frame) else { continue };
        if done.number != m.frames + 1 {
            return Err(format!("intro sector {i}: frame {} follows frame {}", done.number, m.frames));
        }
        if m.frames == 0 {
            (m.width, m.height) = (done.width, done.height);
        } else if (done.width, done.height) != (m.width, m.height) {
            return Err(format!("intro frame {}: {}x{}, earlier frames {}x{}", done.number, done.width, done.height, m.width, m.height));
        }
        m.frames = done.number;
        let bytes = &frame[..(done.size as usize).min(frame.len())];
        let header = bs::Header::parse(bytes).map_err(|e| format!("intro frame {}: {e:?}", done.number))?;
        m.versions[(header.version as usize).min(3)] += 1;
        let macroblocks = (done.width as u32 / 16) * (done.height as u32 / 16);
        let words = bs::decode_frame(bytes, &mut rle, macroblocks, macroblocks, &mut || {})
            .map_err(|e| format!("intro frame {}: {e:?}", done.number))?;
        m.rle_words = m.rle_words.max(words);
    }
    if asm.dropped != 0 {
        return Err(format!("intro: {} frames have sectors missing", asm.dropped));
    }
    if m.frames == 0 || m.width % 16 != 0 || m.height % 16 != 0 || m.width > 320 || m.height > 240 {
        return Err(format!("intro: {} frames of {}x{} is not a movie the player shows", m.frames, m.width, m.height));
    }
    Ok(m)
}

/// Copies the movie to `out/fmv/INTRO.STR` and returns the guest's
/// `data/fmv.rs`. A disc without a known movie cooks a build without an
/// intro (`INTRO_FRAMES` 0).
pub fn cook(disc: &mut Disc, out: &Path) -> Result<String, String> {
    let dir = out.join("fmv");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let target = dir.join("INTRO.STR");
    let mut found = None;
    for name in SOURCES {
        if let Some(raw) = disc.read_xa(name)? {
            found = Some((name, raw));
            break;
        }
    }
    let Some((name, raw)) = found else {
        let _ = std::fs::remove_file(&target);
        eprintln!("wo-cook: no intro movie on this disc (looked for {SOURCES:?})");
        return Ok("// Generated by host/wo-cook: this disc has no known intro movie.\n\
                   pub const INTRO_FRAMES: u32 = 0;\n\
                   pub const INTRO_WIDTH: u16 = 0;\n\
                   pub const INTRO_HEIGHT: u16 = 0;\n\
                   pub const INTRO_MAX_CHUNKS: u16 = 0;\n\
                   pub const INTRO_RLE_WORDS: usize = 0;\n\
                   pub const INTRO_XA: Option<(u8, u8)> = None;\n"
            .to_string());
    };
    let m = measure(&raw)?;
    std::fs::write(&target, &raw).map_err(|e| format!("{}: {e}", target.display()))?;
    eprintln!(
        "wo-cook: intro {name}: {} frames {}x{}, {} video + {} audio + {} other sectors, max {} chunks, max {} RLE words, bitstream versions {:?}, XA {:?}",
        m.frames, m.width, m.height, m.video_sectors, m.audio_sectors, m.other_sectors, m.max_chunks, m.rle_words, m.versions, m.xa
    );
    Ok(format!(
        "// Generated by host/wo-cook from the user's disc ({name}, copied to INTRO.STR).\n\
         /// Frames in the intro movie (0: no intro on this disc).\n\
         pub const INTRO_FRAMES: u32 = {};\n\
         /// Picture size.\n\
         pub const INTRO_WIDTH: u16 = {};\n\
         pub const INTRO_HEIGHT: u16 = {};\n\
         /// Most sectors one frame spans.\n\
         pub const INTRO_MAX_CHUNKS: u16 = {};\n\
         /// Most run-length words one frame decodes to.\n\
         pub const INTRO_RLE_WORDS: usize = {};\n\
         /// XA audio file and channel.\n\
         pub const INTRO_XA: Option<(u8, u8)> = {:?};\n",
        m.frames, m.width, m.height, m.max_chunks, m.rle_words, m.xa
    ))
}
