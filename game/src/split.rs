//! Two players on one console: the screen split into two halves, each with
//! its own camera, view and HUD, at 30 fps NTSC or 25 fps PAL.
//!
//! Each half is drawn by one of the two frames (frame 0 the first player's,
//! frame 1 the second's) into the framebuffer half the next displayed frame
//! uses, so each view keeps its own retained packets, ordering table and
//! arena (screen.rs, `begin_view`). The first view is submitted as soon as
//! it is built and draws while the CPU builds the second; the flip waits for
//! both and never lands sooner than two vblanks after the previous one. The
//! race steps once per displayed frame, so every frame shows the newest step.

use psx_gte::scene;
use psx_pad::button;
use psx_telemetry::{counter, emit as telemetry, stage};
use wo_format::{model, texture, Common, Track, NO_PLUME};

use crate::fx::V3;
use crate::hud::{self, Hud, Size};
use crate::menus::{RaceType, Setup, Split};
use crate::play::{Outcome, StepStack};
use crate::race::{self, CameraMode, Race};
use crate::render::{self, Clear, Port, TrackRenderer, SCREEN_H, SCREEN_W};
use crate::screen::{Pad, Screen};
use crate::ship::{self, flags, Circuit, Input, Mode, SHIPS};
use crate::world::World;

const CLEAR: Clear = Clear::Color(0, 0, 0);

const fn parse_u16(s: &str) -> u16 {
    let b = s.as_bytes();
    let mut i = 0;
    let mut n = 0u16;
    while i < b.len() {
        n = n * 10 + (b[i] - b'0') as u16;
        i += 1;
    }
    n
}

/// Each half's screen rectangle (x, y, w, h) and view, at the projection
/// the options give (progress.rs `split_proj`: by default 208 one above
/// the other, 75 x 60 degrees, approved by Manny on 2026-10-02 from frames;
/// single player's 160 side by side, 53 x 74 degrees, the middle of the
/// single-player picture at the same scale). A build-time
/// `WO_SPLIT_H_PROJ` / `WO_SPLIT_V_PROJ` overrides it for experiments.
#[inline(never)]
fn halves(split: Split, options: &crate::progress::Progress) -> [((u16, u16, u16, u16), Port); 2] {
    let mut o = *options;
    o.split_vertical = split == Split::Vertical;
    let proj = crate::progress::split_proj(&o);
    match split {
        Split::Horizontal => {
            let proj = option_env!("WO_SPLIT_H_PROJ").map_or(proj, parse_u16);
            let port = Port::split(SCREEN_W, SCREEN_H / 2, proj);
            [((0, 0, 320, 120), port), ((0, 120, 320, 120), port)]
        }
        Split::Vertical => {
            let proj = option_env!("WO_SPLIT_V_PROJ").map_or(proj, parse_u16);
            let port = Port::split(SCREEN_W / 2, SCREEN_H, proj);
            [((0, 0, 160, 240), port), ((160, 0, 160, 240), port)]
        }
    }
}

fn input_of(pad: &Pad) -> Input {
    crate::controls::read(pad)
}

/// Everything a view draws of the field, worked out once per frame.
struct Field {
    shown: [bool; SHIPS],
    poses: [render::Instance; SHIPS],
    shadows: [Option<[[i32; 3]; 3]>; SHIPS],
    tips: [[(u8, wo_format::Vertex); 3]; SHIPS],
    tip_counts: [usize; SHIPS],
    droids: [render::Instance; 2],
}

impl Field {
    #[inline(never)]
    #[optimize(size)]
    fn new(race: &Race, world: &World, common: &Common, views: &[render::View; 2]) -> Self {
        let mut f = Field {
            shown: [false; SHIPS],
            poses: [render::Instance { pos: [0; 3], right: [0; 3], down: [0; 3], fwd: [0; 3] }; SHIPS],
            shadows: [None; SHIPS],
            tips: [[(0u8, wo_format::Vertex::default()); 3]; SHIPS],
            tip_counts: [0; SHIPS],
            droids: race.split_droid_poses(4096),
        };
        // As single player's (play.rs): a ship that can reach neither half
        // needs no axes, shadow or trail. A half's frustum is never wider
        // than the whole screen's (progress.rs, SPLIT_PROJ).
        for view in views {
            render::load_view(view);
            for i in 0..SHIPS {
                let s = &race.ships[i];
                if s.flags & flags::VISIBLE == 0 || f.shown[i] {
                    continue;
                }
                let radius = common.parts(model::SHIPS + race::model_of(s.pilot))[0].radius as u32;
                let pos = race.ship_pos(i, 4096);
                f.shown[i] = render::may_show(view, pos, radius, 0)
                    || render::trail_may_show(view, pos, radius)
                    || s.flags & flags::FLYING == 0 && render::may_show(view, race.shadow_centre(world, i, pos), 1024, race::SHADOW_SPAN);
            }
        }
        for i in 0..SHIPS {
            let s = &race.ships[i];
            if !f.shown[i] {
                continue;
            }
            let pose = race.ship_pose_split(i, 4096);
            if s.flags & flags::FLYING == 0 {
                f.shadows[i] = Some(race.shadow_split(world, i, &pose));
            }
            f.poses[i] = pose;
            let m = model::SHIPS + race::model_of(s.pilot);
            let plume = common.models[m].plume;
            let base = common.bank.vertices_of(&common.parts(m)[0]);
            let mut count = 0;
            for (k, &p) in plume.iter().enumerate() {
                if p != NO_PLUME && (p as usize) < base.len() {
                    let tip = race.exhaust.vertex(i, k, base[p as usize]);
                    f.tips[i][count] = (p, tip);
                    count += 1;
                }
            }
            f.tip_counts[i] = count;
        }
        f
    }
}

/// One player's view of the race: sky, track, scenery, ships, weapons.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
#[optimize(size)]
fn draw_world(frame: &mut render::Frame, renderer: &mut TrackRenderer, race: &Race, common: &Common, field: &Field, view: &render::View, me: usize, internal: bool) {
    telemetry::stage_begin(stage::SKY);
    renderer.draw_sky_split(frame, view);
    telemetry::stage_end(stage::SKY);
    telemetry::stage_begin(stage::ROOM);
    renderer.draw_split(frame, view);
    telemetry::stage_end(stage::ROOM);
    telemetry::stage_begin(stage::MODEL_INSTANCES);
    renderer.draw_scenery_split(frame, view);
    telemetry::stage_end(stage::MODEL_INSTANCES);
    telemetry::stage_begin(stage::PLAYER);
    for i in 0..SHIPS {
        if !field.shown[i] || (internal && i == me) {
            continue;
        }
        let s = &race.ships[i];
        let pose = &field.poses[i];
        if let Some(shadow) = field.shadows[i] {
            let tex = &common.textures[texture::SHADOWS + s.team as usize];
            // As single player's (play.rs): wing tips at the texture's
            // bottom corners, the nose at the middle of its top edge.
            let (w, h) = (tex.w, tex.h);
            render::draw_shadow_split(frame, view, shadow, [(0, h), (w, h), (w / 2 + 1, 0)], tex, 96);
        }
        let m = model::SHIPS + race::model_of(s.pilot);
        render::draw_model_split(frame, view, &common.bank, common.parts(m), pose, &field.tips[i][..field.tip_counts[i]], Some(i));
    }
    // Both rescue droids, each upright on its own heading, all race.
    for droid in &field.droids {
        render::draw_model_split(frame, view, &common.bank, common.parts(model::RESCUE), droid, &[], None);
    }
    // Engine trails (Options), after every ship, as single player's.
    if crate::progress::trails() {
        for i in 0..SHIPS {
            if field.shown[i] && !(internal && i == me) {
                crate::trails::draw_split(frame, view, race, i, &field.poses[i]);
            }
        }
    }
    crate::play::draw_weapons::<true>(frame, view, race, common, 4096);
    telemetry::stage_end(stage::PLAYER);
}

/// What a half's HUD shows of its player.
struct Seat {
    ship: usize,
    finished: bool,
    finish_time: i32,
    lap_times: [i32; race::LAPS as usize],
}

fn seat_of(race: &Race, v: usize) -> Seat {
    match (v, &race.second) {
        (1, Some(s)) => Seat { ship: s.ship, finished: s.finished, finish_time: s.finish_time, lap_times: s.lap_times },
        _ => Seat { ship: race.player, finished: race.finished, finish_time: race.finish_time, lap_times: race.lap_times },
    }
}

/// Position among the humans only (head to head), or in the field.
fn rank_of(race: &Race, setup: &Setup, ship: usize) -> u32 {
    let field = race.ships[ship].position_rank as u32;
    if setup.race_type != RaceType::HeadToHead {
        return field;
    }
    let other = if ship == race.player { race.second.as_ref().map_or(ship, |s| s.ship) } else { race.player };
    1 + (race.ships[other].position_rank < race.ships[ship].position_rank) as u32
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
#[optimize(size)]
fn draw_hud(frame: &mut render::Frame, hud: &Hud, common: &Common, race: &Race, view: &render::View, setup: &Setup, v: usize, w: i16, h: i16, off: bool) {
    let seat = seat_of(race, v);
    let ship = &race.ships[seat.ship];
    let mut buf = [0u8; 10];
    // A thin dark line between the halves.
    let divider = match (setup.split, v) {
        (Split::Horizontal, 0) => (0, h - 1, w as u16, 1),
        (Split::Horizontal, _) => (0, 0, w as u16, 1),
        (Split::Vertical, 0) => (w - 1, 0, 1, h as u16),
        (Split::Vertical, _) => (0, 0, 1, h as u16),
    };
    frame.ui_rect(divider.0, divider.1, divider.2, divider.3, 0x10_1010);
    let narrow = w < 200;
    // The HUD SIZE option (small by default here): each line one cut
    // smaller of the original's font, and the layout closed up to match.
    let small = crate::progress::hud_small(&crate::progress::get(), true);
    let (big, big_h, clock, clock_h) = if small { (Size::S12, 12, Size::S8, 8) } else { (Size::S16, 16, Size::S12, 12) };
    // Under the lap counter in a narrow half, else at the bottom left.
    let (tx, ty) = if narrow { (6, 13 + big_h + 4) } else { (6, h - 4 - clock_h) };
    // HUD OFF (options.rs, `off`): no gauges, lap, position or clock.
    if !off && !seat.finished && ship.mode != Mode::Intro {
        // Three quarters of single player's dial (106 x 34) fits either
        // half (two thirds with the small HUD).
        let (scale, dial_w, dial_h) = if small { (171, 95, 30) } else { (192, 108, 36) };
        let speed = if ship.flags & flags::RACING != 0 { ship.speed } else { crate::fx::len(ship.vel) };
        hud.speedo_at(frame, common, w - dial_w, h - dial_h, scale, speed, ship.thrust_mag);
        hud.weapon_icon_at(frame, common, ship.weapon, if narrow { w - 38 } else { w / 2 - 16 }, if narrow { ty + clock_h + 6 } else { 6 });
        if ship.flags & flags::DIRECTION_FORWARD == 0 {
            hud.text_centered(frame, w / 2, h / 2 - big_h / 2, b"WRONG WAY", big, hud::ACCENT);
        }
        if ship.weapon_target != 0xFF {
            let t = race.ships[ship.weapon_target as usize].world_pos();
            if let Some((x, y)) = render::screen_point::<true>(view, t) {
                hud.reticle_split(frame, common, x, y);
            }
        }
    }
    if ship.mode == Mode::Intro {
        let t = ship.update_timer;
        let text: &[u8] = if t > ship::TIME_THREE {
            b""
        } else if t > ship::TIME_TWO {
            b"3"
        } else if t > ship::TIME_ONE {
            b"2"
        } else {
            b"1"
        };
        hud.text_centered(frame, w / 2, h / 2 - big_h / 2, text, big, hud::WHITE);
    } else if race.race_time < crate::rate::STEPS_PER_SECOND {
        hud.text_centered(frame, w / 2, h / 2 - big_h / 2, b"GO", big, hud::WHITE);
    }
    if !off && !seat.finished {
        hud.kept_text(frame, 0, 6, 4, b"LAP", Size::S8, hud::ACCENT);
        // The lap is 0 until the ship first crosses the line (play.rs).
        let lap = hud::digits(&mut buf, (ship.max_lap + 1).clamp(0, race::LAPS) as u32);
        let of_x = 6 + hud.text_width(lap, big) + 3;
        hud.kept_text(frame, 1, 6, 13, lap, big, hud::WHITE);
        hud.kept_text(frame, 2, of_x, 13 + big_h - 8, b"OF 3", Size::S8, hud::WHITE);
        // The lap clock, as single player's: none on the grid.
        if let Some(time) = if v == 0 { race.lap_clock() } else { race.second_lap_clock() } {
            hud.kept_time(frame, 3, tx, ty, time, clock, hud::WHITE);
        }
    }
    if !off {
        let record_y = if narrow { ty + clock_h + 6 } else { 13 + big_h + 4 };
        hud.kept_text(frame, 6, 6, record_y, b"LAP RECORD", Size::S8, hud::ACCENT);
        hud.kept_text(frame, 7, 6, record_y + 10, &hud::record_time_text(crate::progress::lap_record(setup.class, setup.circuit, crate::progress::RACE)), Size::S8, hud::WHITE);
        hud.kept_text(frame, 4, w - 80, 4, b"POSITION", Size::S8, hud::ACCENT);
        let rank = hud::digits(&mut buf, rank_of(race, setup, seat.ship));
        hud.kept_text(frame, 5, w - 6 - hud.text_width(rank, big), 13, rank, big, hud::WHITE);
    }
    if seat.finished {
        // The original's two-player end text: who won between the two.
        let other = seat_of(race, 1 - v);
        let (text, size): (&[u8], Size) = match crate::split_finish::outcome(&race.ships, seat.ship, other.ship) {
            crate::split_finish::Outcome::Waiting => (b"WAITING FOR OTHER PLAYER", Size::S8),
            crate::split_finish::Outcome::Winner => (b"WINNER", big),
            crate::split_finish::Outcome::Loser => (b"LOSER", big),
            crate::split_finish::Outcome::Racing => (b"", big),
        };
        hud.text_centered(frame, w / 2, h / 2 - 20, text, size, hud::ACCENT);
        let best = seat.lap_times.iter().copied().filter(|&t| t > 0).min().unwrap_or(0);
        hud.text_centered(frame, w / 2, h / 2 + 2, b"BEST LAP", Size::S8, hud::WHITE);
        hud.time(frame, w / 2 - 24, h / 2 + 12, best, Size::S8, hud::WHITE);
    }
}

/// Engines and effects for two listeners, one per camera (audio.rs
/// `start_split_loops`): each human's engine on its own loops, the two
/// nearest rivals from the nearer camera, each one-shot from the camera it
/// is louder to, and each droid from its own player's camera.
#[inline(never)]
#[optimize(size)]
fn race_audio(race: &Race, views: &[render::View; 2], cameras: [(V3, V3); 2], stands: &[[i32; 3]], paused: Option<u32>, countdown: &mut i32) {
    use crate::audio::{self, Listener};
    use wo_format::sfx;
    let p = &race.ships[race.player];
    let t = if p.mode == Mode::Intro { p.update_timer } else { ship::TIME_GO };
    for (mark, voice) in [(ship::TIME_THREE, sfx::VOICE_COUNT_3), (ship::TIME_TWO, sfx::VOICE_COUNT_2),
                          (ship::TIME_ONE, sfx::VOICE_COUNT_1), (ship::TIME_GO, sfx::VOICE_COUNT_GO)] {
        if *countdown > mark && t <= mark {
            audio::play(voice);
        }
    }
    *countdown = t;
    if let Some(steps) = paused {
        audio::pause_fade::<true>(steps);
        return;
    }
    audio::pause_end::<true>();
    let humans = [race.player, race.second.as_ref().map_or(race.player, |s| s.ship)];
    let listeners = [0, 1].map(|k| {
        let v = &views[k];
        Listener::from_pose(v.pos, cameras[k].0, cameras[k].1)
    });
    // Two engines at once: each at three quarters of single player's.
    crate::play::engine_audio::<3072>(&race.ships[humans[0]], &audio::FIRST, race.weapons.shield_loop_active(humans[0]));
    crate::play::engine_audio::<3072>(&race.ships[humans[1]], &audio::SECOND, race.weapons.shield_loop_active(humans[1]));
    audio::remote_engines(&listeners, |i| (!race.is_human(i)).then(|| (race.ships[i].world_pos(), race.ships[i].vel)));
    audio::crowd(&listeners, stands);
    audio::listen(&listeners);
}

/// The pages after a split-screen race, over both halves: each player's
/// results page (the original's, from results.rs), then the restart
/// question (post.rs).
#[derive(Copy, Clone, PartialEq, Eq)]
enum End {
    First,
    Second,
    Ask,
}

// The restart question has one cursor. Merge edges after each pad's
// held-button check so one player cannot mask the other's new press.
fn restart_input(a: &Pad, b: &Pad) -> Pad {
    let mut menu = Pad::new();
    menu.frame = psx_pad::PadFrame::new(a.frame.pressed() | b.frame.pressed(), 0);
    menu
}

/// Player `v`'s results page: the winner of the two is congratulated.
#[inline(never)]
#[optimize(size)]
fn results_page(race: &Race, setup: &Setup, records: &crate::split_records::Records, v: usize) -> crate::results::Page {
    use crate::results::{Page, Verdict};
    let seat = seat_of(race, v);
    let other = seat_of(race, 1 - v);
    let verdict = match crate::split_finish::outcome(&race.ships, seat.ship, other.ship) {
        crate::split_finish::Outcome::Winner => Verdict::Congratulations,
        crate::split_finish::Outcome::Loser => Verdict::BadLuck,
        crate::split_finish::Outcome::Racing | crate::split_finish::Outcome::Waiting => Verdict::None,
    };
    Page {
        verdict,
        position: rank_of(race, setup, seat.ship),
        laps: seat.lap_times,
        race_time: seat.finish_time,
        // Native linked races share the ordinary race-mode lap table.
        lap_record: crate::progress::lap_record(setup.class, setup.circuit, crate::progress::RACE),
        new_race_record: false,
        new_lap_record: records.is_new(v),
    }
}

/// A two-player race on a split screen.
#[inline(never)]
#[optimize(size)]
pub fn run(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, track: &Track, setup: &Setup) -> Outcome {
    let _music_scope = crate::music::RacePlayback;
    let world = World::new::<true>(track);
    let h = track.header;
    let circuit = Circuit {
        start_line: h.start_line,
        behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32,
        spread_factor: h.spread_factor as i32,
    };
    // Both local humans and rivals share the boot-owned BIOS stream.
    let hulls = crate::play::hulls(common);
    // Built in place: this frame is already the deepest.
    let mut slot = core::mem::MaybeUninit::uninit();
    let race = Race::init_split_with_rng(&mut slot, &world, setup.pilot, setup.pilot2, setup.class, circuit, &hulls, crate::fx::Rng::global());
    race.exhaust.configure(&race.ships, common);
    if crate::AUTOPILOT {
        for i in 0..SHIPS {
            if race.is_human(i) {
                race.ships[i].flags &= !flags::RACING;
            }
        }
    }
    if setup.race_type == RaceType::HeadToHead {
        race.contacts = crate::contacts::Mode::HeadToHead {
            owner: race.player,
            serial: race.second.as_ref().unwrap().ship,
        };
        race.hud_participants = (1 << race.player) | (1 << race.second.as_ref().unwrap().ship);
        // The two alone (hidden like a time trial's rivals).
        for i in 0..SHIPS {
            if !race.is_human(i) {
                let s = &mut race.ships[i];
                s.flags &= !flags::VISIBLE;
                s.pos[1] -= 1 << 26;
            }
        }
    }
    // Both cameras' starting view from the options, as single player's (play.rs).
    let options = crate::progress::get();
    {
        // Profiling races take the chase camera (the costlier view) unless
        // built with WO_PROFILE_COCKPIT.
        let cockpit = !crate::AUTOPILOT || option_env!("WO_PROFILE_COCKPIT").is_some();
        let start_internal = !options.start_chase && cockpit;
        race.camera.chase = options.camera.chase();
        race.camera.start_internal = start_internal;
        if let Some(s) = race.second.as_mut() {
            s.camera.chase = options.camera.chase();
            s.camera.start_internal = start_internal;
        }
    }
    race.set_wall_2097(options.wall_2097);
    let mut renderer = TrackRenderer::new_split(track);
    crate::trails::reset::<true>(&race, common);
    crate::shield::reset();
    crate::audio::start_split_loops();
    crate::audio::race_start::<true>();
    for (i, s) in race.ships.iter().enumerate() {
        screen.prepare_ship::<true>(i, &common.bank, &common.parts(model::SHIPS + race::model_of(s.pilot))[0]);
    }
    let halves = halves(setup.split, &options);
    let mut pad2 = Pad::new();
    // The pause menu (pause.rs), driven by the pad that opened it; its
    // settings apply to both cameras.
    let mut pause = crate::pause::Pause::new();
    let mut paused: Option<usize> = None;
    let mut settle = 0u32;
    let mut records = crate::split_records::Records::new();
    let mut end: Option<End> = None;
    let mut post = crate::post::Post::new([0; 8], 0, None);
    let mut end_frames = 0u32;
    let mut countdown = i32::MAX;
    // What RUMBLE and HIT CONFIRMATION saw the frame before, per player, and
    // the settings a frame looks at (play.rs keeps the same two).
    let mut seen = [crate::events::Seen::new(); 2];
    let mut rf = crate::progress::race_flags();
    crate::rumble::reset();
    // The start gantries' lights, as single player's (play.rs).
    let mut lit = 0usize;
    for light in 0..3 {
        screen.colour_booms(track, light, crate::play::BOOM_GREY);
    }
    screen.start_split();
    // Frames since the race loop began: seeds the hit shake (as play.rs).
    let mut race_frame = 0u32;

    let outcome = loop {
        screen.begin_split_frame();
        let shake_seed = race_frame;
        race_frame = race_frame.wrapping_add(1);
        telemetry::stage_begin(stage::UPDATE);
        pad.poll();
        pad2.poll_port2();
        if rf & crate::progress::RACE_EVENTS != 0 {
            crate::events::feedback(&race, &mut seen, [pad.analog, pad2.analog], 2);
        }
        let pads = [&*pad, &pad2];
        let mut inputs = [input_of(pads[0]), input_of(pads[1])];
        if crate::AUTOPILOT {
            let fire = screen.frame_id % crate::rate::FR60 as u32 == 0;
            inputs = [Input { fire, ..Input::default() }; 2];
        }
        // The later crossing precedes the first results page by one loop.
        // Do not suspend music and leave an invisible pause behind that page.
        if paused.is_none() && end.is_none() {
            let finished = race.all_finished();
            if let Some(owner) = (0..2).find(|&k| crate::pause::enter_requested(pads[k], false, false, finished)) {
                paused = Some(owner);
                crate::music::race_suspend();
                pause.open();
            }
        } else if let Some(owner) = paused {
            match pause.step(pads[owner], race) {
                crate::pause::Action::Resume => {
                    crate::music::race_continue();
                    paused = None;
                    inputs = [Input::default(); 2];
                    rf = crate::progress::race_flags();
                }
                crate::pause::Action::Restart => break Outcome::Restart,
                crate::pause::Action::Quit => break Outcome::Quit,
                crate::pause::Action::Changed => {
                    settle = 45;
                    rf = crate::progress::race_flags();
                }
                crate::pause::Action::None => {}
            }
            if settle > 0 {
                settle -= 1;
                race.refresh_camera(&world);
                race.refresh_second_camera(&world);
            }
        }
        if pad.pressed(button::SELECT) && paused.is_none() {
            crate::music::next();
        }
        // Local two-pad results follow both actual finishes, on the next loop.
        if end.is_none() && race.split_results_ready() {
            let page = results_page(&race, setup, &records, 0);
            crate::result_portrait::load(screen, track, setup.track() as u32, race.ships[race.player].pilot, page.verdict == crate::results::Verdict::Congratulations);
            end = Some(End::First);
            post = crate::post::Post::new(race.order.map(|i| race.ships[i as usize].pilot), race.ships[race.player].pilot, None);
            // Count this presentation but consume no race input on a page
            // neither player has seen yet. Held Cross needs a fresh press.
            end_frames = 1;
        } else if let Some(e) = end {
            end_frames += 1;
            let auto = crate::AUTOPILOT && end_frames > 90;
            let cross = pad.pressed(button::CROSS) || pad2.pressed(button::CROSS) || auto;
            match e {
                End::First if cross => {
                    crate::audio::play(wo_format::sfx::MENU_SELECT);
                    let seat = seat_of(&race, 1);
                    let page = results_page(&race, setup, &records, 1);
                    crate::result_portrait::load(screen, track, setup.track() as u32, race.ships[seat.ship].pilot, page.verdict == crate::results::Verdict::Congratulations);
                    end = Some(End::Second);
                    end_frames = 0;
                }
                // Results to the restart question.
                // Profiling races skip the question (no pad to answer it).
                End::Second if auto => break Outcome::Finished,
                End::Second if cross => {
                    post.step(if pad2.pressed(button::CROSS) { &pad2 } else { &*pad }, None);
                    end = Some(End::Ask);
                    end_frames = 0;
                }
                End::Ask => {
                    let done = if auto { Some(crate::post::Done::Next) } else { post.step(&restart_input(pad, &pad2), None) };
                    if let Some(done) = done {
                        break match done {
                            crate::post::Done::Next => Outcome::Finished,
                            crate::post::Done::Restart | crate::post::Done::Retry => Outcome::Restart,
                            crate::post::Done::Quit => Outcome::Quit,
                        };
                    }
                }
                _ => {}
            }
        }

        // One simulation step per displayed frame: two selected video vblanks.
        // A frame that runs late does not make the next one carry
        // two steps (which would make it late too); the race clock counts
        // steps, so it loses nothing.
        if paused.is_none() {
            if let Some(s) = race.second.as_mut() {
                s.input = inputs[1];
            }
            crate::audio::race_notes();
            // SAFETY: as play.rs's step_first.
            unsafe {
                StepStack::run(|| {
                    race.step_first_split(&world, &inputs[0]);
                    race.step_second_split(&world);
                })
            }
            records.step(&race, setup.class, setup.circuit);
        }
        telemetry::stage_end(stage::UPDATE);

        telemetry::stage_begin(stage::RENDER);
        // SAFETY: the race steps again only after the frame is drawn.
        unsafe { renderer.set_pickups(&race.pickups.colors, race.armed) };
        if crate::progress::trails() {
            crate::trails::update::<true>(&race);
        }
            let mut commands = 0u32;
        // Each player's camera, shaken by hits as single player's (play.rs).
        let shaken = |view: render::View, shake: i32, k: u32| {
            if shake <= 0 {
                return view;
            }
            let id = shake_seed.wrapping_mul(4).wrapping_add(k);
            let jitter = |n: u32, half: i32| crate::fx::shake_noise(id.wrapping_add(n)) * (shake * half / 240) >> 15;
            view.shifted::<true>(jitter(0, SCREEN_W as i32 / 2), jitter(0x9E37, SCREEN_H as i32 / 2))
        };
        let second = race.second.as_ref().map_or(0, |s| s.camera.shake);
        let [first_view, second_view] = race.split_views(4096);
        let views = [shaken(first_view, crate::progress::shaken(race.camera.shake), 0), shaken(second_view, crate::progress::shaken(second), 2)];
        let field = Field::new(&race, &world, common, &views);
        let top = screen.split_top();
        // HUD OFF, read once a frame.
        let hud_off = crate::progress::hud_off();
        for (v, view) in views.iter().enumerate() {
            let (rect, port) = halves[v];
            let build = if v == 0 { stage::FAR_VISTA } else { stage::PORTAL_VISIBILITY };
            telemetry::stage_begin(build);
            let frame = screen.begin_view(v, rect, CLEAR);
            render::set_port(port.fit(view));
            scene::set_screen_offset((port.w as i32 / 2) << 16, (port.h as i32 / 2) << 16);
            scene::set_projection_plane(port.proj);
            render::load_view(view);
            let seat = seat_of(&race, v);
            let internal = if v == 0 { race.camera.mode } else { race.second.as_ref().map_or(CameraMode::External, |s| s.camera.mode) } == CameraMode::Internal;
            draw_world(frame, &mut renderer, &race, common, &field, view, seat.ship, internal);
            telemetry::stage_begin(stage::ENTITY_MARKERS);
            // The pause menu and the end pages cover the whole screen: the
            // second half draws them last (its slot 0 runs in reverse insert
            // order: the halves' HUD, the whole-screen environment, then
            // the page over the dimmed race).
            if v == 1 && (paused.is_some() || end.is_some()) {
                match end {
                    Some(e @ (End::First | End::Second)) => {
                        let who = if e == End::First { 0 } else { 1 };
                        post.draw(frame, hud, common, &results_page(&race, setup, &records, who), None);
                        hud.ink_centered(frame, 8, if who == 0 { b"PLAYER ONE" } else { b"PLAYER TWO" }, Size::S8, hud::Ink::White);
                    }
                    Some(End::Ask) => post.draw(frame, hud, common, &results_page(&race, setup, &records, 0), None),
                    None => pause.draw(frame, hud, common, paused),
                }
                frame.full_screen_env(top);
            }
            // The options page covers the halves' HUDs (as play.rs).
            if end.is_none() && !(paused.is_some() && pause.options_open()) {
                draw_hud(frame, hud, common, &race, view, setup, v, port.w, port.h, hud_off);
                // HIT CONFIRMATION: the marker of whoever's weapon hit, over its own half.
                if rf & crate::progress::RACE_HIT_MARKER != 0 {
                    crate::events::hit_marker::<true>(frame, view, v, |s| race.ship_pose_split(s, 4096).pos);
                }
            }
            telemetry::stage_end(stage::ENTITY_MARKERS);
            telemetry::stage_end(build);
            commands += frame.stats.quads as u32 + frame.stats.prims as u32;
            if v == 0 {
                screen.submit_first_view();
            } else {
                screen.submit_last_view();
            }
        }
        telemetry::stage_end(stage::RENDER);
        telemetry::counter(counter::WORLD_COMMANDS, commands);
        let biased = |value: i32| value.saturating_add(1_000_000).max(0) as u32;
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_X_BIASED, biased(views[0].pos[0]));
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_Y_BIASED, biased(views[0].pos[1]));
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_Z_BIASED, biased(views[1].pos[2]));
        let p = &race.ships[race.player];
        let due_lights = match p.mode {
            Mode::Intro if p.update_timer > ship::TIME_TWO => 0,
            Mode::Intro if p.update_timer > ship::TIME_ONE => 1,
            Mode::Intro if p.update_timer > ship::TIME_GO => 2,
            _ => 3,
        };
        while lit < due_lights {
            screen.colour_booms(track, lit, crate::play::BOOM_LIGHTS[lit]);
            lit += 1;
        }
        // One simulation step falls due each split frame (paused sound fades by it).
        // SAFETY: as play.rs's race_audio.
        unsafe { StepStack::run(|| race_audio(&race, &views, race.split_audio_cameras(4096), track.crowd, paused.is_some().then_some(1), &mut countdown)) };
    };

    crate::audio::stop_all();
    screen.end_split();
    render::set_port(Port::FULL);
    scene::set_screen_offset((SCREEN_W as i32 / 2) << 16, (SCREEN_H as i32 / 2) << 16);
    scene::set_projection_plane(render::PROJECTION_H);
    outcome
}

/// Split-screen culling check (profiling builds made with `WO_CROP`): the
/// frame is drawn as one split view covering the middle band (`h`) or
/// column (`v`) of the screen, with the same projection, so its pixels must
/// equal that part of a full-screen frame (`WO_CROP=full`, no HUD either).
pub fn crop_begin(frame: &mut render::Frame, mode: &str) {
    let top = frame.side as u16 * SCREEN_H as u16;
    let (rect, port) = match mode.as_bytes() {
        b"h" => ((0, 60, 320, 120), Port::split(320, 120, render::PROJECTION_H)),
        b"v" => ((80, 0, 160, 240), Port::split(160, 240, render::PROJECTION_H)),
        b"h2" => ((0, 60, 320, 120), Port { split: None, ..Port::split(320, 120, render::PROJECTION_H) }),
        b"h3" => ((0, 60, 320, 120), Port { bound: crate::geometry::bounds(320, 240), ..Port::split(320, 120, render::PROJECTION_H) }),
        _ => return,
    };
    frame.begin_view(rect.0, top + rect.1, rect.2, rect.3, CLEAR, true);
    render::set_port(port);
    scene::set_screen_offset((port.w as i32 / 2) << 16, (port.h as i32 / 2) << 16);
}
