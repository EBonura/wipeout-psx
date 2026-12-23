//! One active original pilot image over the live race's result page.
//! Local two-player results are sequential full-screen pages, so they share
//! this owner. The next pilot replaces it only between complete GPU frames.
use wo_format::{Texture, Track};
use crate::{hud::Hud, render::Frame, screen::Screen};

/// The original single-race/championship verdict. Time Trial has no portrait.
pub fn outcome(kind: crate::menus::RaceType, position: u8) -> Option<bool> {
    use crate::menus::RaceType;
    match kind {
        RaceType::TimeTrial => None,
        RaceType::Championship => Some(position <= crate::post::QUALIFY as u8),
        _ => Some(position == 1),
    }
}

const IMAGE: Texture = Texture {
    clut: wo_format::clut_word(0, wo_format::RESULT_PORTRAIT_CLUT_Y),
    tpage: wo_format::tpage_word(wo_format::RESULT_PORTRAIT_X, wo_format::RESULT_PORTRAIT_Y, true),
    u: 0, v: 0, w: 127, h: 139,
};

/// No live frame or staging borrow may cross this call. Track tables occupy
/// TRACK_BUF; only immutable scenery packets are staged, then reconstructed.
#[inline(never)]
#[optimize(size)]
pub fn load(screen: &mut Screen, track: &Track, folder: u32, pilot: u8, won: bool) {
    assert!(pilot < 8);
    screen.release_retained();
    {
        let id = wo_format::RESULT_PORTRAIT_CHUNK_BASE + u32::from(pilot) * 2 + u32::from(won);
        let bytes = crate::loader::load_staged(id).expect("original result portrait missing");
        let blocks = wo_format::pixel_blocks(bytes).expect("result portrait pixels invalid");
        crate::upload(blocks);
    }
    // The load overwrote both scenery banks. Re-read the same texture-variant
    // templates before drawing; ship banks are separate and remain intact.
    let bytes = crate::loader::textured(wo_format::TEMPLATES_CHUNK_BASE + folder, |id|
        crate::loader::load_staged_at(id, crate::sizes::RETAINED_WORDS_MAX))
        .expect("result-page scenery templates missing");
    assert!(bytes.len() % 4 == 0);
    let templates = unsafe { core::slice::from_raw_parts(bytes.as_ptr().cast::<u32>(), bytes.len() / 4) };
    screen.prepare(track, templates);
    // All three lights already passed at a finish. Preparing the immutable
    // templates restores grey, so restore the actual race's completed lights.
    for (light, rgb) in crate::play::BOOM_LIGHTS.into_iter().enumerate() {
        screen.colour_booms(track, light, rgb);
    }
}

pub fn draw(frame: &mut Frame, hud: &Hud) {
    hud.sprite(frame, &IMAGE, 180 + crate::hud::ORIGINAL_X, 55, 128, 140, (255, 255, 255));
}
