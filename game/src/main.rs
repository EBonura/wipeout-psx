//! wipeout-psx: WipEout, rewritten in Rust for the PSoXide SDK.
//!
//! The race simulation steps at 30 Hz NTSC or 25 Hz PAL; every frame renders
//! the ships and camera interpolated between the last two steps, so motion
//! follows the selected 60/50 Hz video whenever a frame fits a vblank. Rendering is pipelined
//! one frame behind the CPU (see render.rs).
//!
//! Flow: title and menus (menus.rs), a loading screen while the track
//! streams off the disc (loader.rs), the race (play.rs), then back; a
//! championship runs its circuits in order and keeps the points.

#![no_std]
#![feature(asm_experimental_arch)]
#![feature(optimize_attribute)]
#![no_main]

extern crate psx_rt;

mod extro;
mod exhaust;
mod championship;
mod controls;
mod credits;
mod demo;
mod demo_selection;
mod events;
mod boot_loading;
mod fx;
mod geometry;
mod gpu_state;
mod help;
mod hud;
mod intro;
mod loader;
mod audio;
mod droid;
mod menus;
mod card_menu;
mod music;
mod mine_lights;
mod options;
mod overlay;
mod order;
mod particles;
mod pause;
mod play;
mod progress;
mod psx;
mod saves;
mod shield;
mod race;
mod race_hud;
mod contacts;
mod post;
mod results;
mod result_portrait;
mod rumble;
mod rate;
mod render;
mod scores;
mod screen;
mod ship;
mod split;
mod split_finish;
mod split_records;
mod trails;
mod wall;
mod sizes {
    include!("../../data/sizes.rs");
}
mod weapons;
mod world;

use psx_gpu::{self as gpu, display::Resolution, display::VideoMode};
use psx_gte::scene;
use psx_pad::button;
use psx_rt::interrupts;
use psx_vram::{upload_bytes, VramRect};
use wo_format::{image, Common, Menu, Track};

use hud::{Hud, Size};
use menus::{RaceType, Setup, CIRCUITS};
use play::Outcome;
use render::{Clear, SCREEN_H, SCREEN_W};
use screen::{Pad, Screen};

/// Profiling builds skip the menus and race on autopilot with the step
/// tied to the frame count, so captures from builds of any speed match;
/// with `WO_PROFILE_MANUAL` the race plays like the normal one (the pad
/// and the VBlank clock), to profile a scripted route.
pub const AUTOPILOT: bool = cfg!(feature = "emulator-telemetry") && !cfg!(feature = "ending-fixture") && option_env!("WO_PROFILE_MANUAL").is_none();

#[repr(C, align(4))]
struct Aligned<T: ?Sized>(T);

/// Cooked by host/wo-cook from the user's own disc (data/ is not in git);
/// tracks and the menus' images are loaded from the disc (loader.rs).
static COMMON_BYTES: &Aligned<[u8]> = &Aligned(*include_bytes!("../../data/common.woc"));

/// Lives at the start of a championship: failing to qualify (finishing
/// below third) or restarting a race costs one.
const LIVES: u32 = 3;

fn upload(blocks: impl Iterator<Item = (wo_format::VramBlock, &'static [u8])>) {
    for (block, pixels) in blocks {
        upload_bytes(VramRect::new(block.x, block.y, block.w, block.h), pixels);
    }
}

/// Runs the menus off the disc's menu images, then puts up the loading
/// screen. The menu data lives in the track buffer, so it is gone once
/// this returns.
///
/// This is the frontend overlay's entry (overlay.rs): it and the menus
/// live in the overlay region, and resident code reaches it only through
/// `overlay::enter`, which has released the retained storage (the menu
/// images stage in it, idle outside a race; the next track load prepares
/// it again).
#[no_mangle]
#[inline(never)]
#[link_section = ".text.wo_front_entry"]
pub fn wo_front_entry(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, last: Setup, title: bool) -> Setup {
    // The menus' VRAM art passes through the staging storage first.
    {
        let Some(bytes) = loader::textured(wo_format::MENU_PIXELS_CHUNK, loader::load_staged) else { panic!("the menu art did not load from the disc") };
        let Ok(blocks) = wo_format::pixel_blocks(bytes) else { panic!("the disc's menu art does not parse; rebuild the disc") };
        upload(blocks);
    }
    let Some(bytes) = loader::textured(wo_format::MENU_CHUNK, loader::load_staged) else { panic!("the menus did not load from the disc") };
    let Ok(menu) = Menu::parse(bytes) else { panic!("the disc's menu data does not parse; rebuild the disc") };
    let Some(bytes) = loader::textured(wo_format::MENU_MODELS_CHUNK, loader::load) else { panic!("the menu models did not load from the disc") };
    let Ok(models) = wo_format::MenuModels::parse(bytes) else { panic!("the disc's menu models do not parse; rebuild the disc") };
    let setup = menus::run(screen, pad, hud, common, &menu, &models, last, title);
    screen.show_image(menu.image(image::LOADING));
    setup
}

/// Boot-only loads, in the frontend overlay (overlay.rs `boot_loads`, while
/// the region still holds the EXE's bytes): the sound bank and the common
/// pixels pass through the retained storage into SPU RAM and VRAM, then
/// the card is read.
#[no_mangle]
#[inline(never)]
pub fn wo_front_boot() {
    {
        let Some(bytes) = loader::load_staged(wo_format::SOUND_CHUNK) else { panic!("the sound bank did not load from the disc") };
        let Ok(bank) = wo_format::SoundBank::parse(bytes) else { panic!("the disc's sound bank does not parse; rebuild the disc") };
        audio::init(&bank);
    }
    music::init();
    {
        let Some(bytes) = loader::load_staged(wo_format::COMMON_PIXELS_CHUNK) else { panic!("the common pixels did not load from the disc") };
        let Ok(blocks) = wo_format::pixel_blocks(bytes) else { panic!("the disc's common pixels do not parse; rebuild the disc") };
        upload(blocks);
    }
    saves::load();
}

fn load_track(screen: &mut Screen, setup: &Setup) -> Track<'static> {
    // The race's ship packets take the menus' overlay region.
    overlay::release();
    let folder = setup.track() as u32;
    // The circuit's own loading screen (the original's), then the pixels
    // through the retained storage, then the resident tables into the
    // track buffer; then the retained banks are rebuilt.
    screen.release_retained();
    if let Some(pixels) = loader::load_staged(wo_format::LOADING_CHUNK_BASE + folder) {
        screen.show_image(pixels);
    }
    let Some(bytes) = loader::textured(wo_format::PIXELS_CHUNK_BASE + folder, loader::load_staged) else { panic!("track {folder} pixels did not load from the disc") };
    let Ok(blocks) = wo_format::pixel_blocks(bytes) else { panic!("the disc's track pixels do not parse; rebuild the disc") };
    upload(blocks);
    let Some(bytes) = loader::textured(folder, loader::load) else { panic!("track {folder} did not load from the disc") };
    let Ok(track) = Track::parse(bytes) else { panic!("the disc's track does not parse; rebuild the disc") };
    // The polygon templates stage in the second frame's bank while the
    // first is built from them.
    let Some(bytes) = loader::textured(wo_format::TEMPLATES_CHUNK_BASE + folder, |id| loader::load_staged_at(id, sizes::RETAINED_WORDS_MAX)) else { panic!("track {folder} templates did not load from the disc") };
    // SAFETY: the chunk is word aligned (it starts at a word index) and
    // whole words long.
    let templates = unsafe { core::slice::from_raw_parts(bytes.as_ptr() as *const u32, bytes.len() / 4) };
    render::reset_grid_cache();
    screen.prepare(&track, templates);
    track
}

/// After a track has loaded: PRESS TO CONTINUE waits for X first, and RANDOM
/// MUSIC picks the race's song. A demonstration does neither.
fn ready(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, setup: &Setup) {
    if setup.demo {
        return;
    }
    if progress::get().press_continue {
        notice(screen, pad, hud, common, &|frame| hud.ink_centered(frame, 110, b"READY", Size::S16, hud::Ink::Red));
    }
    music::race_start();
}

/// Whether a text screen (READY, GAME OVER) waits for X. The journeys wait
/// on it before they press.
#[export_name = "WO_NOTICE"]
static mut NOTICE: bool = false;

/// A text screen until the player presses X, with the race's CONTINUE
/// prompt.
#[optimize(size)]
fn notice(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, draw: &dyn Fn(&mut render::Frame)) {
    // SAFETY: single-threaded; read only by a debugger or test harness.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(NOTICE), true) };
    loop {
        pad.poll();
        let frame = screen.begin(Clear::Color(0, 0, 0));
        draw(frame);
        let t = &common.textures[wo_format::texture::CONTINUE];
        hud.sprite(frame, t, 122, 225, t.w as u16, t.h as u16 + 1, (230, 230, 230));
        screen.present();
        if pad.pressed(button::CROSS) {
            audio::play(wo_format::sfx::MENU_SELECT);
            // SAFETY: as above.
            unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(NOTICE), false) };
            return;
        }
    }
}

/// The SDK's splash, once per disc: psx_splash returns at once on a core entry (a launcher that
/// switched to WipEout has shown it already), so it plays only when WipEout is the disc's first
/// program. Its code runs from boot-only memory (psoxide-boot.ld) and is gone after boot.
#[inline(never)]
fn splash() {
    // SAFETY: the GPU's DMA token is taken once, here, at boot; the renderer drives the channel
    // itself afterwards and holds no token.
    let mut dma = unsafe { psx_io::periph::GpuDma::steal() };
    let mut buffers = gpu::display::DoubleBuffer::new(Resolution::R320X240);
    psx_splash::show(
        gpu::Gpu::from_dma_mut(&mut dma),
        &mut buffers,
        "Built with PSoXide",
        psx_display::Brightness::DEFAULT,
        screen::port_one_buttons,
    );
}

#[no_mangle]
#[optimize(size)]
fn main() {
    // Before anything can write the overlay region (overlay.rs).
    overlay::boot();
    interrupts::install_vblank_counter();
    // The SDK caps presentation at 30 fps unless a game opts out; WipEout races at up to 60.
    psx_rt::present::set_cap(psx_tick::PresentCap::UNCAPPED);
    gpu::init(if rate::PAL { VideoMode::Pal } else { VideoMode::Ntsc }, Resolution::R320X240);
    gpu_state::restore();
    // The disc's splash, when WipEout is its first program. Profiling builds skip it, as they skip the film.
    if !cfg!(feature = "emulator-telemetry") {
        splash();
    }
    // The game clock counts from the film, as it did before the splash existed: the attract demo
    // picks its circuit from it and the smoke journeys press on it. The splash needs psx-rt's
    // VBlank counter, so it was installed above; installing it again zeroes it (psx-rt documents a
    // reinstall as resetting the counter). Workaround until the SDK has a call that rebases the
    // counter; harmless on a core entry, where no splash ran.
    interrupts::install_vblank_counter();
    // The original's intro movie, before anything else touches the drive.
    psx_spu::init();
    // The movie ends by starting the boot's loading indicator (intro::play).
    let _ = intro::play();
    // WORLD.PAK's chunk table, read once: every load after it is one read through the core.
    loader::init();

    let common = match Common::parse(&COMMON_BYTES.0) {
        Ok(common) => common,
        Err(_) => panic!("data/common.woc does not parse; recook it"),
    };
    mine_lights::capture(&common.bank, &common.parts(wo_format::model::MINE)[0]);
    scene::set_screen_offset((SCREEN_W as i32 / 2) << 16, (SCREEN_H as i32 / 2) << 16);
    scene::set_projection_plane(render::PROJECTION_H);

    let mut screen = Screen::new();
    // The sound bank, the common pixels and the card: boot-only code, in
    // the frontend overlay (overlay.rs).
    overlay::boot_loads();
    crate::credits::seed(if cfg!(any(feature = "gatelock", feature = "pollstep")) { 0 } else { interrupts::vblank_count() });
    let mut pad = Pad::new();
    let hud = Hud::new(&common);
    let mut setup = Setup::new();
    let mut title = true;

    // Profiling builds skip the menus and race Altima VII.
    let profiling = cfg!(feature = "emulator-telemetry") && !cfg!(feature = "ending-fixture");
    // Profiling builds may race another circuit/class (`cargo wo build`
    // --profile-circuit N --profile-rapier).
    if profiling {
        if let Some(c) = option_env!("WO_PROFILE_CIRCUIT") {
            setup.circuit = c.parse::<usize>().unwrap_or(0).min(CIRCUITS.len() - 1);
        }
        if option_env!("WO_PROFILE_RAPIER").is_some() {
            setup.class = 1;
        }
        // Two players on autopilot on a split screen (WO_PROFILE_SPLIT=h|v).
        if let Some(split) = option_env!("WO_PROFILE_SPLIT") {
            setup.race_type = menus::RaceType::TwoPlayer;
            setup.split = if split == "v" { menus::Split::Vertical } else { menus::Split::Horizontal };
        }
    }

    loop {
        if !profiling {
            setup = overlay::enter(&mut screen, &mut pad, &hud, &common, setup, title);
            title = false;
        }
        #[cfg(feature = "ending-fixture")]
        ending_fixture::setup(&mut setup);
        setup.grid = None;
        // Fresh initWeapons model lifetime. Restart/Retry inner loops retain it.
        mine_lights::begin_models();
        if setup.race_type != RaceType::Championship {
            loop {
                let track = load_track(&mut screen, &setup);
                ready(&mut screen, &mut pad, &hud, &common, &setup);
                let outcome = if setup.race_type.two_player() {
                    overlay::split(&mut screen, &mut pad, &hud, &common, &track, &setup)
                } else {
                    overlay::play(&mut screen, &mut pad, &hud, &common, &track, &setup, None)
                };
                match outcome {
                    Outcome::Restart => continue,
                    _ => break,
                }
            }
            // After a demonstration, back to the title.
            title = setup.demo;
            continue;
        }

        // A championship: the circuits in order. The finish owns points
        // and failed-qualification lives; the live race's pages offer a retry;
        // restarting from the pause menu costs one too.
        let mut champ = post::Championship::new(setup.class, progress::firestar_open(), LIVES);
        #[cfg(feature = "ending-fixture")]
        ending_fixture::championship(&setup, &mut champ);
        // The season's grid, drawn once (later races reshuffle within it).
        let mut rng = fx::Rng::global();
        setup.grid = Some(race::championship_grid::<false>(setup.pilot, &mut rng));
        let completion = 'circuits: loop {
            mine_lights::begin_models();
            setup.circuit = champ.season.circuit;
            loop {
                setup.lives = champ.lives;
                let track = load_track(&mut screen, &setup);
                ready(&mut screen, &mut pad, &hud, &common, &setup);
                let outcome = overlay::play(&mut screen, &mut pad, &hud, &common, &track, &setup, Some(&mut champ));
                match outcome {
                    Outcome::Finished => break,
                    Outcome::Restart => {
                        if !champ.season.retry(&mut champ.lives) {
                            notice(&mut screen, &mut pad, &hud, &common, &|frame| {
                                hud.ink_centered(frame, 117, b"GAME OVER", Size::S16, hud::Ink::Red);
                            });
                            break 'circuits None;
                        }
                    }
                    Outcome::Retry => continue,
                    Outcome::Quit => {
                        break 'circuits None;
                    }
                }
            }
            match champ.ending.take().unwrap_or(championship::Advance::Lost) {
                championship::Advance::Race => {}
                ending => break 'circuits Some(ending),
            }
        };
        match completion {
            Some(championship::Advance::VenomComplete { .. }) => {
                setup.class = champ.season.class;
                setup.circuit = champ.season.circuit;
                // The original page already ran over the live race in Post.
            }
            Some(championship::Advance::RapierComplete) => {
                // The original current-track extro ran inside the same live
                // race after final HALL. Native defaultMenu=OPTION_MENU;
                // dropping champ resets its points without changing class,
                // circuit or writing the memory card.
                setup.return_options = true;
            }
            Some(championship::Advance::Lost) => {
                // Post showed the original GAME OVER over the race, after HALL.
            }
            _ => {}
        }
    }
}

#[cfg(feature = "ending-fixture")]
mod ending_fixture;
