//! `WIPEOUT.VB` into a sound bank for SPU RAM.
//!
//! The original splits the bank at its ADPCM flags: a block flagged
//! loop-start (4) opens a sample and a block flagged end (1) closes it.
//! The cooked bank keeps only the flags the SPU should act on: a loop
//! starts and repeats on itself, and a one-shot ends and is followed by a
//! parking block, so a voice that runs past it lands on silence.

use wo_format::{sfx, Sound, SoundHeader, SOUND_MAGIC, SOUND_VERSION};

use crate::bytes_of;
use crate::iso::Disc;

const BLOCK: usize = 16;
const FLAG_END: u8 = 1;
const FLAG_REPEAT: u8 = 2;
const FLAG_LOOP_START: u8 = 4;

/// Self-looping silence (see psx_sfx::PARKING_TAIL).
const PARKING: [u8; BLOCK] = [0x00, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

pub fn cook(disc: &mut Disc) -> Result<Vec<u8>, String> {
    let vb = disc.read("WIPEOUT/SOUND/WIPEOUT.VB")?;
    let mut ranges = Vec::new();
    let mut open = None;
    for (i, block) in vb.chunks_exact(BLOCK).enumerate() {
        let flags = block[1];
        if flags & FLAG_LOOP_START != 0 {
            open = Some(i);
        }
        if flags & FLAG_END != 0 {
            let start = open.take().ok_or_else(|| format!("WIPEOUT.VB: block {i} ends a sample that never started"))?;
            ranges.push(start..i + 1);
        }
    }
    if ranges.len() != sfx::COUNT {
        return Err(format!("WIPEOUT.VB holds {} samples, expected {}", ranges.len(), sfx::COUNT));
    }

    let mut adpcm = Vec::new();
    let mut sounds = Vec::new();
    for (s, range) in ranges.into_iter().enumerate() {
        let looped = sfx::loops(s as u8);
        let first = adpcm.len();
        let blocks = range.len();
        for (n, block) in vb[range.start * BLOCK..range.end * BLOCK].chunks_exact(BLOCK).enumerate() {
            let mut b: [u8; BLOCK] = block.try_into().unwrap();
            // Filters past 4 are not defined; the original clamps them.
            if b[0] >> 4 > 4 {
                b[0] = (4 << 4) | (b[0] & 0x0F);
            }
            b[1] = 0;
            if looped && n == 0 {
                b[1] |= FLAG_LOOP_START;
            }
            if n + 1 == blocks {
                b[1] |= if looped { FLAG_END | FLAG_REPEAT } else { FLAG_END };
            }
            adpcm.extend_from_slice(&b);
        }
        if !looped {
            adpcm.extend_from_slice(&PARKING);
        }
        sounds.push(Sound { offset: first as u32, blocks: blocks as u32 });
    }

    let sounds_off = size_of::<SoundHeader>();
    let adpcm_off = sounds_off + size_of::<Sound>() * sounds.len();
    let total = adpcm_off + adpcm.len();
    let header = SoundHeader {
        magic: SOUND_MAGIC,
        version: SOUND_VERSION,
        sound_count: sounds.len() as u16,
        sounds_off: sounds_off as u32,
        adpcm_off: adpcm_off as u32,
        adpcm_len: adpcm.len() as u32,
        total_len: total as u32,
    };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(bytes_of(std::slice::from_ref(&header)));
    out.extend_from_slice(bytes_of(&sounds));
    out.extend_from_slice(&adpcm);
    Ok(out)
}
