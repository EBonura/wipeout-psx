//! UpdateMine's first eight GT3 lights, stored by model lifetime, not draw time.
use core::ptr::{addr_of, addr_of_mut};
use wo_format::{head, Bank, Object};

const LIGHTS: usize = 8;
// Captured once from the immutable boot templates, before any model recoloring.
// Native InitWeapons reloads the model; a fresh race's unwritten slots use these.
static mut MODEL_RED: [Option<u8>; crate::weapons::MINE_SHAPES] = [None; crate::weapons::MINE_SHAPES];
static mut ORIGINAL: [[u32; 3]; LIGHTS] = [[0; 3]; LIGHTS];

/// Native initWeapons reloads model PRMs for a new race/track. The port's
/// Race reconstruction on Restart/Retry must NOT call this reset.
pub fn begin_models() {
    // SAFETY: single-threaded fresh model-lifetime boundary in main.
    unsafe { addr_of_mut!(MODEL_RED).write([None; crate::weapons::MINE_SHAPES]); }
}

fn model_index(slot: u8) -> usize {
    let i = slot as usize - crate::weapons::MINE_FIRST;
    assert!(i < crate::weapons::MINE_SHAPES);
    i
}

pub fn update_model(slot: u8, count: i32) {
    // SAFETY: native flight owner, one live game; stable allocated model slot.
    unsafe { addr_of_mut!(MODEL_RED).cast::<Option<u8>>().add(model_index(slot)).write(Some(red(count))); }
}

pub fn model_red(slot: u8) -> Option<u8> {
    // SAFETY: read-only draw/physics access to the same stable model owner.
    unsafe { addr_of!(MODEL_RED).cast::<Option<u8>>().add(model_index(slot)).read() }
}

pub fn capture(bank: &Bank, part: &Object) {
    let heads = bank.heads_of(part);
    let mut at = part.word_start as usize;
    for (i, &h) in heads.iter().take(LIGHTS).enumerate() {
        // Original MINE.PRM's first eight primitives are textured triangles.
        assert_eq!(h & (head::GOURAUD | head::TEXTURED | head::QUAD), head::GOURAUD | head::TEXTURED);
        for c in 0..3 {
            // SAFETY: boot-only, single-threaded, bounded first eight GT3s.
            unsafe { addr_of_mut!(ORIGINAL).cast::<u32>().add(i * 3 + c).write(bank.words[at + c * 2] & 0x00ff_ffff); }
        }
        at += head::template_words(h);
    }
    assert!(heads.len() >= LIGHTS);
}

/// Native signed-short r = (rsin(count * 140) >> 6) + 230, upper cap only.
/// Uses the existing region's actual weapon count; no duration/timing change.
pub fn red(count: i32) -> u8 {
    ((crate::psx::rsin(count.wrapping_mul(140)) >> 6) + 230).min(255) as u8
}

pub fn draw(bank: &Bank, part: &Object, red: Option<u8>) {
    crate::render::recolor(bank, part, LIGHTS, |i, c| {
        Some(match red {
            Some(r) => if c == 0 { 230 } else { r as u32 | 0x40 << 8 },
            // SAFETY: recolor visits the same eight GT3s checked at boot.
            None => unsafe { addr_of!(ORIGINAL).cast::<u32>().add(i * 3 + c).read() },
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mine_template_corners_preserve_commands_uvs_and_initial_pixels() {
        let bytes = std::fs::read(std::env::var("WO_MINE_COMMON").expect("actual common bank fixture")).unwrap();
        let common = wo_format::Common::parse(&bytes).unwrap();
        let part = &common.parts(wo_format::model::MINE)[0];
        let before = common.bank.words.to_vec();
        capture(&common.bank, part);
        draw(&common.bank, part, Some(red(24)));
        let mut color_indices = Vec::new();
        let mut at = part.word_start as usize;
        for &h in common.bank.heads_of(part).iter().take(LIGHTS) {
            for c in 0..3 {
                let index = at + c * 2;
                color_indices.push(index);
                assert_eq!(common.bank.words[index] & 0xff00_0000, before[index] & 0xff00_0000);
                assert_eq!(common.bank.words[index] & 0x00ff_ffff, if c == 0 { 230 } else { red(24) as u32 | 0x40 << 8 });
            }
            at += head::template_words(h);
        }
        for (i, &word) in common.bank.words.iter().enumerate() {
            if !color_indices.contains(&i) { assert_eq!(word, before[i]); }
        }
        draw(&common.bank, part, None);
        assert_eq!(common.bank.words, before.as_slice());
        assert_eq!(red(0), 230);
        assert_eq!(red(4), 255);
        assert!(red(24) < 230);
    }
}
