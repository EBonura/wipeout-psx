//! One race on screen: stepping, drawing, the HUD, pausing and the result.

use psx_gte::scene;
use psx_pad::button;
use psx_rt::interrupts;
use psx_telemetry::{counter, emit as telemetry, stage};
use psx_tick::{FixedClock, TickConfig, TickRate};
use wo_format::{model, texture, Common, Track, NO_PLUME};

use crate::progress;
use crate::fx::V3;
use crate::hud::{self, Hud, Size};
use crate::menus::{RaceType, Setup};
use crate::race::{self, CameraMode, Race};
use crate::render::{self, Clear, TrackRenderer, SCREEN_H, SCREEN_W};
use crate::screen::{Pad, Screen};
use crate::ship::{self, flags, Circuit, Input, Mode, SHIPS};
use crate::world::World;

/// How a race ended.
pub enum Outcome {
    /// The pages after the finish are done: on to the next race or the menus.
    Finished,
    Restart,
    Retry,
    Quit,
}

const CLEAR: Clear = Clear::Color(0, 0, 0);

/// The race region's entry (overlay.rs): a split-screen race's code is
/// linked at this function's address, under the name the linker script
/// finds it by. Resident code enters it through a pointer; it calls the
/// race loop directly, so the profile build sees [`run`] as an ordinary
/// function with a caller, as single player's race loop was before the
/// split screen, and inlines into it as it did then.
#[export_name = "wo_play_run"]
#[inline(never)]
pub fn entry(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, track: &Track, setup: &Setup, champ: Option<&mut crate::post::Championship>) -> Outcome {
    let outcome = run(screen, pad, hud, common, track, setup, champ);
    render::set_port(render::Port::FULL);
    scene::set_projection_plane(render::PROJECTION_H);
    #[cfg(feature = "gatelock")]
    crate::rate::gate::end_race();
    outcome
}

/// The race step's stack: nothing is live in the scratchpad between frames'
/// draw passes, so a step's spilled registers cost one cycle each there
/// instead of a RAM stall. `cargo wo build`'s stack guard bounds the depth.
pub(crate) type StepStack = psx_rt::scratchpad::ScratchpadStack<0, 1024>;

/// [`Race::step_first`] on [`StepStack`].
fn step_first(race: &mut Race, world: &World, input: &Input) {
    // SAFETY: the step uses no scratchpad of its own and runs outside every
    // draw pass; the guard checks its call tree on every linked image.
    unsafe { StepStack::run(|| race.step_first(world, input)) }
}

/// [`Race::step_second`] on [`StepStack`].
fn step_second(race: &mut Race, world: &World) {
    // SAFETY: as for step_first.
    unsafe { StepStack::run(|| race.step_second(world)) }
}

/// What a frame draws of each ship: whether it shows, and for one that does
/// its pose, its shadow's corners and its plume's tips.
struct Placed {
    shown: [bool; SHIPS],
    poses: [render::Instance; SHIPS],
    shadows: [Option<[[i32; 3]; 3]>; SHIPS],
    tips: [[(u8, wo_format::Vertex); 3]; SHIPS],
    tip_counts: [usize; SHIPS],
}

/// Fills `out` for this frame, on [`StepStack`].
fn place_ships(race: &Race, world: &World, common: &Common, view: &render::View, internal: bool, phase: i32, out: &mut Placed) {
    // SAFETY: as for step_first; no draw pass has anything live here.
    unsafe { StepStack::run(|| place_ships_in(race, world, common, view, internal, phase, out)) }
}

#[inline(always)]
fn place_ships_in(race: &Race, world: &World, common: &Common, view: &render::View, internal: bool, phase: i32, out: &mut Placed) {
    out.shown = [false; SHIPS];
    for i in 0..SHIPS {
        let s = &race.ships[i];
        if s.flags & flags::VISIBLE == 0 || (internal && i == race.player) {
            continue;
        }
        // A ship none of whose parts can reach the screen needs no axes.
        let radius = common.parts(model::SHIPS + race::model_of(s.pilot))[0].radius as u32;
        let pos = race.ship_pos(i, phase);
        let casts = s.flags & flags::FLYING == 0;
        if !(render::may_show(view, pos, radius, 0)
            || render::trail_may_show(view, pos, radius)
            || casts && render::may_show(view, race.shadow_centre(world, i, pos), 1024, race::SHADOW_SPAN))
        {
            continue;
        }
        out.shown[i] = true;
        let pose = race.ship_pose(i, phase);
        out.shadows[i] = if casts { Some(race.shadow(world, i, &pose)) } else { None };
        out.poses[i] = pose;
    }
    for i in 0..SHIPS {
        if !out.shown[i] {
            continue;
        }
        let s = &race.ships[i];
        let m = model::SHIPS + race::model_of(s.pilot);
        let plume = common.models[m].plume;
        let base = common.bank.vertices_of(&common.parts(m)[0]);
        let mut count = 0;
        for (k, &p) in plume.iter().enumerate() {
            if p != NO_PLUME && (p as usize) < base.len() {
                let tip = race.exhaust.vertex(i, k, base[p as usize]);
                out.tips[i][count] = (p, tip);
                count += 1;
            }
        }
        out.tip_counts[i] = count;
    }
}

/// A single-player race. Its code is in the race region with [`entry`].
#[inline(never)]
fn run(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, track: &Track, setup: &Setup, mut champ: Option<&mut crate::post::Championship>) -> Outcome {
    let _music_scope = crate::music::RacePlayback;
    let world = World::new::<false>(track);
    let h = track.header;
    let circuit = Circuit {
        start_line: h.start_line,
        behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32,
        spread_factor: h.spread_factor as i32,
    };
    // Race construction shares the boot-owned BIOS stream; it never reseeds.
    let hulls = hulls(common);
    let mut race = Race::with_rng(&world, setup.pilot, setup.class, circuit, &hulls, setup.grid.map(|g| (g, setup.circuit == 0)), crate::fx::Rng::global());
    race.exhaust.configure(&race.ships, common);
    // Native RaceCtrl selects credits after initShipData has drawn the grid.
    let mut runtime_setup = *setup;
    runtime_setup.credits = setup.demo && crate::demo_selection::credits(&mut race.rng);
    let setup = &runtime_setup;
    race.hud_updates = !setup.demo;
    #[cfg(feature = "ending-fixture")]
    if crate::ending_fixture::take_race(setup) { race.ending_fixture(); }
    if setup.race_type == RaceType::TimeTrial {
        race.contacts = crate::contacts::Mode::None;
        race.armed = false;
        // Alone on the track.
        for (i, s) in race.ships.iter_mut().enumerate() {
            if i != race.player {
                s.flags &= !flags::VISIBLE;
                s.pos[1] -= 1 << 26;
            }
        }
    }
    // The split-culling check (WO_CROP, below) tests scenery as a split view.
    let crop = cfg!(feature = "emulator-telemetry") && option_env!("WO_CROP").is_some();
    let mut renderer = if crop { TrackRenderer::new_split(track) } else { TrackRenderer::new(track) };
    crate::trails::reset::<false>(&race, common);
    crate::shield::reset();
    crate::audio::start_loops::<false>();
    crate::audio::race_start::<false>();
    let mut countdown = i32::MAX;
    // The start gantries' lights lit so far: grey on the grid
    // (ResetStartBoom), then red, amber and green with the count.
    let mut lit = 0usize;
    for light in 0..3 {
        screen.colour_booms(track, light, BOOM_GREY);
    }
    let mut recorded = false;
    let mut beaten = progress::Beaten::default();
    let mode = if setup.race_type == RaceType::TimeTrial { progress::TIME_TRIAL } else { progress::RACE };
    let mut lap_record = progress::lap_record(setup.class, setup.circuit, mode);
    // The player's laps already checked against the lap record.
    let mut laps_checked = 0usize;
    // Each racer's ship keeps retained packets for the whole race.
    for (i, s) in race.ships.iter().enumerate() {
        screen.prepare_ship::<false>(i, &common.bank, &common.parts(model::SHIPS + race::model_of(s.pilot))[0]);
    }
    // Two vblanks per step: 30 Hz NTSC, 25 Hz PAL, split across both frames.
    let mut clock = FixedClock::new(TickConfig::new(TickRate::every_vblanks(2)).with_interleave(if cfg!(feature = "gatelock") { 1 } else { 2 }), crate::rate::race_time!(0)); #[cfg(feature = "gatelock")] crate::rate::gate::begin_race();
    let mut paused = false;
    let mut pause = crate::pause::Pause::new();
    let mut post: Option<crate::post::Post> = None;
    let mut ending: Option<crate::extro::Ending> = None;

    // Profiling builds race with the player on autopilot and step the race
    // every second rendered frame, so every capture renders the same frames
    // whatever its speed.
    if crate::AUTOPILOT || setup.demo {
        race.ships[race.player].flags &= !flags::RACING;
    }
    // The starting view from the options. Profiling
    // races keep the chase camera, the costlier view to draw; a
    // demonstration uses the original's attract cameras from the start.
    let options = progress::get();
    race.camera.start_internal = !options.start_chase && !crate::AUTOPILOT;
    if setup.demo {
        race.camera.mode = CameraMode::Orbit;
    } else {
        race.camera.chase = options.camera.chase();
        // WALL COLLISION (a demonstration keeps the original's, as recorded).
        race.set_wall_2097(options.wall_2097);
    }
    // Frames left to move the paused camera after a setting changed, so
    // the chase camera settles at its new place behind the menu.
    let mut settle = 0u32;
    if setup.demo { race.demo = crate::demo::Owner::new(setup.credits); }
    let mut credits = crate::credits::Scroll::new();
    // Presses wait for the next simulation step: alternate video frames run none.
    let (mut held_view, mut held_fire) = (false, false);
    // What the settings that answer events (events.rs) saw the frame before.
    let mut seen = [crate::events::Seen::new(); 2];
    // The settings a frame looks at (progress::race_flags), read again when
    // the pause menu changes one.
    let race_flags = |demo: bool| if demo { 0 } else { progress::race_flags() };
    let mut rf = race_flags(setup.demo);
    // Keep the original frustum as a conservative bound. Every selectable
    // lens is at least 160 and stays below twice the 96-unit near plane.
    let mut lens = if setup.demo || crop { render::PROJECTION_H } else { options.camera.projection() };
    crate::rumble::reset();
    // Frames presented since the race loop began: seeds the hit shake, so
    // the shake depends on race frames alone, not on how long loading took
    // (screen.frame_id counts every frame since boot).
    let mut race_frame = 0u32;
    // Written every frame before it is read: here, so no frame clears it.
    let mut placed = Placed {
        shown: [false; SHIPS],
        poses: [render::Instance { pos: [0; 3], right: [0; 3], down: [0; 3], fwd: [0; 3] }; SHIPS],
        shadows: [None; SHIPS],
        tips: [[(0u8, wo_format::Vertex::default()); 3]; SHIPS],
        tip_counts: [0; SHIPS],
    };

    loop {
        // The frame's telemetry marker comes first, so every stage below
        // belongs to it.
        screen.begin(CLEAR);
        // Simulation steps due this frame (the paused sound fades by them).
        let mut due = 0u32; #[cfg(feature = "gatelock")] clock.realign(interrupts::vblank_count());
        telemetry::stage_begin(stage::UPDATE);
        pad.poll();
        if rf & progress::RACE_EVENTS != 0 {
            crate::events::feedback(&race, &mut seen, [pad.analog, false], 1);
        }
        let mut input = crate::controls::read(pad);
        if ending.is_some() {
            // PAL8003cd28..cd64 has Select/Start and natural completion;
            // the PC source's global AJSDELAY timeout is absent in retail.
            if pad.pressed(psx_pad::button::CROSS | psx_pad::button::START) {
                crate::audio::stop_all();
                return Outcome::Finished;
            }
            input = Input::default();
        }
        // Retail accepts every new digital press, including direction edges;
        // a button held across loading is not a new interruption. Keep edges
        // until the completed native callback checks them. Credits retain
        // their existing scroll lifetime and share only this input owner.
        if setup.demo {
            race.demo.observe(pad.any_pressed());
            if setup.credits && credits.finished(race.demo.finished()) {
                crate::audio::stop_all();
                return Outcome::Quit;
            }
            input = Input::default();
        }
        // START enters pause only from the race. While paused it belongs
        // to the selected menu/modal, exactly like Cross. PAL retail clears
        // the entry edge before servicing the menu; NTSC confirmation pending.
        let opened_pause = crate::pause::enter_requested(pad, paused, setup.demo, race.finished);
        if opened_pause {
            paused = true;
            crate::music::race_suspend();
            pause.open();
        }
        // Select skips to the next soundtrack track.
        if !setup.demo && pad.pressed(button::SELECT) && !paused {
            crate::music::next();
        }
        if paused {
            let action = if opened_pause { crate::pause::Action::None } else { pause.step(pad, &mut race) };
            match action {
                crate::pause::Action::Resume => { crate::music::race_continue(); paused = false; rf = race_flags(setup.demo); },
                crate::pause::Action::Restart => {
                    crate::audio::stop_all();
                    return Outcome::Restart;
                }
                crate::pause::Action::Quit => {
                    crate::audio::stop_all();
                    return Outcome::Quit;
                }
                crate::pause::Action::Changed => {
                    settle = 45;
                    if !crop && !setup.demo {
                        lens = progress::race_projection();
                    }
                    rf = race_flags(setup.demo);
                }
                crate::pause::Action::None => {}
            }
            if settle > 0 {
                settle -= 1;
                race.refresh_camera(&world);
            }
        }
        // Each lap against the lap record as it is completed (HUD.C): the
        // HUD shows a new record from the next lap on.
        while !setup.demo && laps_checked < race::LAPS as usize && race.lap_times[laps_checked] > 0 {
            let time = race.lap_times[laps_checked] as u32;
            if progress::lap(setup.class, setup.circuit, mode, time, race.player().pilot) {
                beaten.lap = true;
                lap_record = crate::rate::record_steps(time);
            }
            laps_checked += 1;
        }
        if race.finished && !recorded && !setup.demo {
            // The player's race time against the table.
            recorded = true;
            if let Some(c) = champ.as_deref_mut() {
                c.finish(race.ships.each_ref().map(|s| s.position_rank), race.player().pilot);
            }
            beaten.race = progress::places(setup.class, setup.circuit, mode, race.finish_time as u32);
        }
        // The pages after the finish line, a moment after it.
        if post.is_none() && ending.is_none() && !setup.demo && race.results_ready(setup.race_type == RaceType::Championship) {
            let order = race.order.map(|i| race.ships[i as usize].pilot);
            // A placing time is named in the HALL OF FAME: first in a single
            // race, the top three in a championship, any time trial.
            let position = race.player().position_rank as usize;
            let eligible = match setup.race_type {
                RaceType::TimeTrial => true,
                RaceType::Championship => position <= crate::post::QUALIFY,
                _ => position == 1,
            };
            let mode = if setup.race_type == RaceType::TimeTrial { progress::TIME_TRIAL } else { progress::RACE };
            let hall = (beaten.race && eligible).then_some(crate::post::Hall { class: setup.class, circuit: setup.circuit, mode, time: race.finish_time as u32 });
            if let Some(won) = crate::result_portrait::outcome(setup.race_type, race.player().position_rank) {
                crate::result_portrait::load(screen, track, setup.track() as u32, race.player().pilot, won);
                // Disc loading is a presentation boundary, not simulation
                // time to catch up. Completed lap/save clocks stay frozen.
                clock = FixedClock::new(TickConfig::new(TickRate::every_vblanks(2)).with_interleave(2), crate::rate::race_time!(race_frame));
            }
            post = Some(crate::post::Post::new(order, race.player().pilot, hall).with_positions(race.ships.each_ref().map(|s| s.position_rank)));
        }
        if let Some(p) = post.as_mut() {
            if let Some(done) = p.step(pad, champ.as_deref_mut()) {
                if matches!(done, crate::post::Done::Next) && champ.as_ref().is_some_and(|c| c.ending == Some(crate::championship::Advance::RapierComplete)) {
                    // Finish any pending ordinary second half before native
                    // START_EXTRO resets all speeds. Retain this Race/velocity,
                    // current last track and pre-advance HALL ownership.
                    step_second(&mut race, &world);
                    ending = Some(crate::extro::Ending::new(setup.track(), &mut race));
                    post = None;
                } else {
                    crate::audio::stop_all();
                    return match done {
                        crate::post::Done::Next => Outcome::Finished,
                        crate::post::Done::Restart => Outcome::Restart,
                        crate::post::Done::Retry => Outcome::Retry,
                        crate::post::Done::Quit => Outcome::Quit,
                    };
                }
            }
        }

        let mut sim_ticks = 0u32;
        let phase: i32;
        if let Some(extro) = ending.as_mut() {
            while clock.due(crate::rate::race_time!(race_frame)) {
                due += 1;
                crate::audio::race_notes();
                if extro.step(&world, &mut race) {
                    crate::audio::stop_all();
                    return Outcome::Finished;
                }
                sim_ticks += 1; #[cfg(feature = "gatelock")] crate::rate::gate::count();
            }
            phase = clock.phase_q12(crate::rate::race_time!(race_frame)) as i32 * !cfg!(feature = "gatelock") as i32;
        } else if crate::AUTOPILOT {
            // The autopilot fires whatever it picks up, so profiles carry
            // weapons in flight.
            input.fire = screen.frame_id % crate::rate::FR60 as u32 == 0;
            if screen.frame_id % 2 == 0 {
                crate::audio::race_notes();
                step_first(&mut race, &world, &input);
                sim_ticks += 1; #[cfg(feature = "gatelock")] crate::rate::gate::count();
            } else {
                step_second(&mut race, &world);
            }
            while clock.due(interrupts::vblank_count()) {}
            phase = if screen.frame_id % 2 == 0 { 0 } else { 2048 };
        } else {
            // Each simulation step runs half in the frame it falls due and half
            // in the next, before that frame draws it. A press made in a
            // frame without a step is kept for the next one.
            held_view = (held_view || input.view) && !paused;
            held_fire = (held_fire || input.fire) && !paused;
            input.view = held_view;
            input.fire = held_fire;
            let mut stepped = false;
            while clock.due(crate::rate::race_time!(race_frame)) {
                due += 1;
                if !paused {
                    crate::audio::race_notes();
                    step_first(&mut race, &world, &input);
                    input.view = false;
                    input.fire = false;
                    (held_view, held_fire) = (false, false);
                    sim_ticks += 1; #[cfg(feature = "gatelock")] crate::rate::gate::count();
                    if setup.credits { credits.step(); }
                    stepped = !cfg!(feature = "gatelock") || cfg!(feature = "latedraw");
                }
            }
            if !stepped {
                step_second(&mut race, &world);
            }
            phase = if paused { 4096 } else { crate::rate::late_phase(stepped, clock.phase_q12(crate::rate::race_time!(race_frame)) as i32 * !cfg!(feature = "gatelock") as i32) };
        }
        clock.end_frame();
        if setup.demo && race.demo.finished() {
            crate::audio::stop_all();
            return Outcome::Quit;
        }
        telemetry::stage_end(stage::UPDATE);
        telemetry::counter(counter::SIM_TICKS, sim_ticks);
        telemetry::stage_begin(stage::RENDER);

        let fps = screen.fps;
        let shake_seed = race_frame;
        race_frame = race_frame.wrapping_add(1);
        let frame = screen.frame();
        // Split-screen culling check (split.rs), profiling builds only.
        if crop {
            crate::split::crop_begin(frame, option_env!("WO_CROP").unwrap_or(""));
        }
        telemetry::stage_begin(stage::CAMERA);
        let mut view = race.view(phase);
        // Screen shake (the PC rewrite's: up to an eighth of the half-screen
        // per second left, its default strength), fresh each frame.
        let shake = if race.camera.shake > 0 { progress::shaken(race.camera.shake) } else { crate::events::test_shake() };
        if shake > 0 {
            let jitter = |k: u32, half: i32| crate::fx::shake_noise(shake_seed.wrapping_mul(2).wrapping_add(k)) * (shake * half / 240) >> 15;
            view = view.shifted::<false>(jitter(0, SCREEN_W as i32 / 2), jitter(0x9E37, SCREEN_H as i32 / 2));
        }
        if crop {
            render::fit_port(&view);
        }
        if !crop {
            render::set_port(render::Port { proj: lens, ..render::Port::FULL });
        }
        render::load_view(&view);
        scene::set_projection_plane(lens);
        telemetry::stage_end(stage::CAMERA);
        telemetry::stage_begin(stage::SKY);
        renderer.draw_sky(frame, &view);
        telemetry::stage_end(stage::SKY);
        telemetry::stage_begin(stage::IMAGE_PROPS);
        // Read the completed logic callback; paused draws do not advance grids.
        // SAFETY: the race steps again only after the frame is drawn.
        unsafe { renderer.set_pickups(&race.pickups.colors, race.armed) };
        telemetry::stage_end(stage::IMAGE_PROPS);
        telemetry::stage_begin(stage::ROOM);
        // The split-culling check (profiling builds with WO_CROP) draws
        // through a split port.
        if crop { renderer.draw_split(frame, &view) } else { renderer.draw(frame, &view) }
        telemetry::stage_end(stage::ROOM);
        telemetry::stage_begin(stage::MODEL_INSTANCES);
        if crop { renderer.draw_scenery_split(frame, &view) } else { renderer.draw_scenery(frame, &view) }
        telemetry::stage_end(stage::MODEL_INSTANCES);

        telemetry::stage_begin(stage::PLAYER);
        let internal = race.camera.mode == CameraMode::Internal;
        // Every ship's pose, shadow and plume first, then the drawing in
        // the same order (the same packets in the same order), so each
        // part's code stays in the I-cache across the eight ships.
        telemetry::stage_begin(stage::PLAYER_BOUNDS);
        place_ships(&race, &world, common, &view, internal, phase, &mut placed);
        let Placed { shown, poses, shadows, tips, tip_counts } = &placed;
        telemetry::stage_end(stage::PLAYER_BOUNDS);
        telemetry::stage_begin(stage::PLAYER_DRAW);
        for i in 0..SHIPS {
            if !shown[i] {
                continue;
            }
            let s = &race.ships[i];
            let pose = &poses[i];
            if let Some(shadow) = shadows[i] {
                let tex = &common.textures[texture::SHADOWS + s.team as usize];
                // Wing tips at the texture's bottom corners, the nose at the
                // middle of its top edge.
                let (w, h) = (tex.w, tex.h);
                render::draw_shadow(frame, &view, shadow, [(0, h), (w, h), (w / 2 + 1, 0)], tex, 96);
            }
            let m = model::SHIPS + race::model_of(s.pilot);
            render::draw_model_inline(frame, &view, &common.bank, common.parts(m), pose, &tips[i][..tip_counts[i]], Some(i));
        }
        // The rescue droid, upright on its own heading, all race.
        let parts = common.parts(model::RESCUE);
        let radius = parts.iter().map(|p| p.radius as u32).max().unwrap_or(0);
        if render::may_show(&view, race.droid_pos(phase), radius, 0) {
            render::draw_model(frame, &view, &common.bank, parts, &race.droid_pose(phase), &[], None);
        }
        telemetry::stage_end(stage::PLAYER_DRAW);
        // Engine trails (Options), after every ship so the ship pass's
        // code stays in the I-cache across the eight. Profiling builds time
        // them under the SDK's otherwise unused joints stage.
        if progress::trails() {
            telemetry::stage_begin(stage::TEXTURED_MODEL_JOINTS);
            crate::trails::update::<false>(&race);
            for i in 0..SHIPS {
                if shown[i] {
                    crate::trails::draw(frame, &view, &race, i, &poses[i]);
                }
            }
            telemetry::stage_end(stage::TEXTURED_MODEL_JOINTS);
        }
        telemetry::stage_begin(stage::EQUIPMENT);
        draw_weapons::<false>(frame, &view, &race, common, phase);
        telemetry::stage_end(stage::EQUIPMENT);
        telemetry::stage_end(stage::PLAYER);

        telemetry::stage_begin(stage::ENTITY_MARKERS);
        // The lock-on reticle follows the target as it is drawn.
        let target = race.player().weapon_target;
        let reticle = (target != 0xFF).then(|| race.ship_pose(target as usize, phase).pos);
        if !crop {
            if let Some(extro) = ending.as_ref() { extro.draw(frame,hud); }
            else { draw_hud(frame, hud, common, &race, &view, setup, fps, paused.then_some(&pause), post.as_ref().map(|p| (p, champ.as_deref())), lap_record, beaten, reticle, rf, phase); }
            if setup.demo && setup.credits { credits.draw(frame, hud); }
        }
        telemetry::stage_end(stage::ENTITY_MARKERS);
        telemetry::stage_end(stage::RENDER);
        telemetry::counter(counter::ROOM_CELLS_DRAWN, frame.stats.sections as u32);
        telemetry::counter(counter::ROOM_SURFACE_PACKETS, frame.stats.quads as u32);
        telemetry::counter(counter::MODEL_INSTANCE_DRAWS, frame.stats.objects as u32);
        telemetry::counter(counter::TEXTURED_MODEL_FACES, frame.stats.prims_seen as u32);
        telemetry::counter(counter::WORLD_COMMANDS, frame.stats.quads as u32 + frame.stats.prims as u32);
        telemetry::counter(counter::ROOM_SUBMIT_PRIMITIVE_OVERFLOWS, frame.stats.arena_full as u32);
        telemetry::counter(counter::ROOM_SURF_BACKFACE_CULLED, frame.stats.rej_back as u32);
        telemetry::counter(counter::ROOM_SURF_SCREEN_CULLED, frame.stats.rej_screen as u32);
        telemetry::counter(counter::ROOM_SURF_PROJECTED_REJECTS, frame.stats.rej_depth as u32);
        telemetry::counter(counter::PORTAL_VIS_CURRENT_ROOM, race.player().section as u32);
        // Shared SDK names: model parts = weapons in flight, model vertices
        // = particles alive.
        telemetry::counter(counter::TEXTURED_MODEL_PARTS, race.weapons.count as u32);
        telemetry::counter(counter::TEXTURED_MODEL_VERTICES, race.particles.count as u32);
        let biased = |value: i32| value.saturating_add(1_000_000).max(0) as u32;
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_X_BIASED, biased(view.pos[0]));
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_Y_BIASED, biased(view.pos[1]));
        telemetry::counter(counter::ROOM_CAMERA_GLOBAL_Z_BIASED, biased(view.pos[2]));
        // CONTROL2.C: ColourStartBoom(1) from the red light's count, (2)
        // from the amber's, (3) at the go.
        let p = race.player();
        let due_lights = match p.mode {
            Mode::Intro if p.update_timer > ship::TIME_TWO => 0,
            Mode::Intro if p.update_timer > ship::TIME_ONE => 1,
            Mode::Intro if p.update_timer > ship::TIME_GO => 2,
            _ => 3,
        };
        while lit < due_lights {
            screen.colour_booms(track, lit, BOOM_LIGHTS[lit]);
            lit += 1;
        }
        race_audio(&race, &view, race.audio_camera(phase), track.crowd, paused.then_some(due), &mut countdown);
        screen.present();
    }
}

/// Weapons in flight, and their trails and explosions, from `view` (both
/// halves of a split screen draw them too, split.rs).
pub fn draw_weapons<const SPLIT: bool>(frame: &mut render::Frame, view: &render::View, race: &Race, common: &Common, phase: i32) {
    // Weapons in flight, and their trails and explosions.
    let look = progress::shield_look();
    let now = race.race_time as u32 * 2 + (phase >= 2048) as u32;
    for wp in &race.weapons.list[..race.weapons.count] {
        if let Some(m) = wp.model {
            let (pos, angle, owner, timer) = race.weapons.draw_pose(wp);
            if m == model::SHIELD {
                let pose = crate::shield::pose(race, owner, phase);
                crate::shield::draw(frame, view, common, look, &pose, owner, timer, now);
                continue;
            }
            let (right, down, fwd) = crate::fx::basis(angle);
            let pose = render::Instance { pos, right, down, fwd };
            let parts = common.parts(m);
            match m {
                // Both views read the last native update of this model slot.
                model::MINE => crate::mine_lights::draw(&common.bank, &parts[0], race.weapons.mine_light(wp)),
                _ => {}
            }
            if SPLIT {
                render::draw_model_split(frame, view, &common.bank, parts, &pose, &[], None);
            } else {
                render::draw_model(frame, view, &common.bank, parts, &pose, &[], None);
            }
        }
    }
    let effects = |k: u8| common.textures[texture::EFFECTS + (k as usize).min(5)];
    render::draw_particles::<SPLIT>(frame, view, &race.particles, &effects);
}

/// The race's sound: countdown voices, the player's engine layers, the
/// remote ships' engines where they are, and the queued effects, heard
/// from the camera. Loop volumes and pitches follow the original's mix
/// (via the rewrite's per-frame formulas, in Q12).
/// `paused`: simulation steps due this frame while paused.
fn race_audio(race: &Race, view: &render::View, camera: (V3, V3), stands: &[[i32; 3]], paused: Option<u32>, countdown: &mut i32) {
    // SAFETY: as for step_first; no draw pass has anything live here.
    unsafe { StepStack::run(|| race_audio_in(race, view, camera, stands, paused, countdown)) }
}

#[inline(always)]
fn race_audio_in(race: &Race, view: &render::View, camera: (V3, V3), stands: &[[i32; 3]], paused: Option<u32>, countdown: &mut i32) {
    use crate::audio::{self, Listener};
    use wo_format::sfx;
    let p = race.player();
    // Countdown voices as the intro timer passes three, two, one and go.
    let t = if p.mode == Mode::Intro { p.update_timer } else { ship::TIME_GO };
    for (mark, voice) in [(ship::TIME_THREE, sfx::VOICE_COUNT_3), (ship::TIME_TWO, sfx::VOICE_COUNT_2),
                          (ship::TIME_ONE, sfx::VOICE_COUNT_1), (ship::TIME_GO, sfx::VOICE_COUNT_GO)] {
        if *countdown > mark && t <= mark {
            audio::play(voice);
        }
    }
    *countdown = t;
    if let Some(steps) = paused {
        audio::pause_fade::<false>(steps);
        return;
    }
    audio::pause_end::<false>();
    let listener = Listener::from_pose(view.pos, camera.0, camera.1);
    engine_audio::<4096>(p, &audio::FIRST, race.weapons.shield_loop_active(race.player));
    // One listener: these monomorphise for single player as they did
    // before the split screen's two.
    let listener = &[listener];
    audio::remote_engines(listener, |i| (i != race.player).then(|| (race.ships[i].world_pos(), race.ships[i].vel)));
    audio::crowd(listener, stands);
    audio::listen(listener);
}

/// A human's engine (`AdjustEngineSound`) on its loops, in SPU volumes
/// and pitches, at `LEVEL` (Q12) of the original's.
/// Inline, so single player's voices and level fold to constants as
/// they did before the split screen.
#[inline(always)]
pub(crate) fn engine_audio<const LEVEL: i32>(p: &ship::Ship, e: &crate::audio::Engine, shield_model: bool) {
    use crate::audio::{set_loop_spu, set_volume};
    let max = p.attr.thrust_max.max(1);
    // Single player's level is the original's: no scaling at all.
    let level = |v: i32| if LEVEL == 4096 { v } else { (v * LEVEL) >> 12 };
    let both = |v: i32| (level(v), level(v));
    let (l, r) = both(8192);
    set_volume(e.rumble, l, r, 0x800);
    let (l, r) = both(((4096 * p.speed) >> 15).min(4096));
    set_volume(e.intake, l, r, 0x800 + (p.speed >> 2));
    let (l, r) = both(375 + 500 * p.thrust_mag / max);
    set_volume(e.thrust, l, r, 0x1000 + 0x7FF * p.thrust_mag / max + (p.speed >> 5));
    let (l, r) = both(750 + 125 * p.thrust_mag / max);
    set_volume(e.own, l, r, 0x800 + 0x3FF * p.thrust_mag / max + (p.speed >> 5));
    // The air brakes: the left brake louder on the left.
    let v = p.speed >> 1;
    let (l, r) = ((v >> 2) + ((v * p.brake_left) >> 9), (v >> 2) + ((v * p.brake_right) >> 9));
    set_volume(e.turbulence, level(l), level(r), 0x800);
    // The shield is a `PlayNote`, at `sampleLevel` (no `SetVolume`).
    let shield = if shield_model { level(8190) } else { 0 };
    set_loop_spu(e.shield, shield, shield, 0x800);
}

/// The start gantries' lights as the PAL disc colours them (EFFECTS.C
/// `ResetStartBoom`, `ColourStartBoom`), as GP0 colour words.
pub(crate) const BOOM_GREY: u32 = 0x28_2828;
pub(crate) const BOOM_LIGHTS: [u32; 3] = [0x00_00FF, 0x00_80FF, 0x00_FF00];


#[allow(clippy::too_many_arguments)]
fn draw_hud(frame: &mut render::Frame, hud: &Hud, common: &Common, race: &Race, view: &render::View, setup: &Setup, fps: u32, pause: Option<&crate::pause::Pause>, post: Option<(&crate::post::Post, Option<&crate::post::Championship>)>, lap_record: u32, beaten: progress::Beaten, reticle: Option<[i32; 3]>, rf: u8, phase: i32) {
    // The pause menu first: this slot draws in reverse, so it lands on top
    // of the dimmed HUD and race.
    if let Some(p) = pause {
        p.draw(frame, hud, common, None);
        if p.options_open() {
            return;
        }
    }
    // A finished race shows only its pages over the dimmed race.
    if let Some((post, champ)) = post {
        use crate::results::{Page, Verdict};
        let position = race.player().position_rank as u32;
        let verdict = match setup.race_type {
            RaceType::TimeTrial => Verdict::None,
            RaceType::Championship if position <= 3 => Verdict::Congratulations,
            RaceType::Championship => Verdict::FailedToQualify,
            _ if position == 1 => Verdict::Congratulations,
            _ => Verdict::BadLuck,
        };
        let mode = if setup.race_type == RaceType::TimeTrial { progress::TIME_TRIAL } else { progress::RACE };
        let page = Page {
            verdict,
            position: if verdict == Verdict::None { 0 } else { position },
            laps: [race.lap_times[0], race.lap_times[1], race.lap_times[2]],
            race_time: race.finish_time,
            lap_record: progress::lap_record(setup.class, setup.circuit, mode),
            // The original only calls it a record for a winning finish:
            // first in a single race, the top three in a championship.
            new_race_record: beaten.race && verdict != Verdict::BadLuck && verdict != Verdict::FailedToQualify,
            new_lap_record: beaten.lap,
        };
        post.draw(frame, hud, common, &page, champ);
        return;
    }
    // A demonstration shows only its caption, small at the top (the
    // original's attract mode).
    if setup.demo {
        if !setup.credits { hud.text_centered(frame, SCREEN_W / 2, 8, b"DEMO MODE", Size::S8, hud::ACCENT); }
        return;
    }
    let shown = RaceHud { race, setup, view, fps, lap_record, reticle, rf, phase };
    // SAFETY: as for step_first; no draw pass has anything live here.
    unsafe { StepStack::run(|| shown.draw(frame, hud, common)) }
}

/// The HUD of a running race: what [`draw_hud`] shows when no page or
/// caption replaces it.
struct RaceHud<'a> {
    race: &'a Race,
    setup: &'a Setup,
    view: &'a render::View,
    fps: u32,
    lap_record: u32,
    reticle: Option<[i32; 3]>,
    rf: u8,
    phase: i32,
}

impl RaceHud<'_> {
    #[inline(always)]
    fn draw(&self, frame: &mut render::Frame, hud: &Hud, common: &Common) {
        let &RaceHud { race, setup, view, fps, lap_record, reticle, rf, phase } = self;
        let player = race.player();
        let mut buf = [0u8; 10];
        // The HUD SIZE option: the small HUD takes each line one cut smaller
        // of the original's font (16 to 12, 12 to 8) and closes up the layout.
        // One HUD with the sizes chosen at run time, so single player calls
        // each HUD function from one place, as it did before the option.
        let small = progress::hud_small(&progress::get(), false);
        let (big, big_h) = if small { (Size::S12, 12) } else { (Size::S16, 16) };
        // HUD OFF: no gauges, lap, position or clock; the countdown, the pages
        // and the hit marker stay.
        let off = rf & progress::RACE_HUD_OFF != 0;
        if rf & progress::RACE_HIT_MARKER != 0 {
            crate::events::hit_marker::<false>(frame, view, 0, |s| race.ship_pose(s, phase).pos);
        }
        if !off && !race.finished && player.mode != Mode::Intro {
            // On autopilot (profiling builds) the dial shows the ship's speed.
            let speed = if player.flags & flags::RACING != 0 { player.speed } else { crate::fx::len(player.vel) };
            hud.speedo(frame, common, speed, player.thrust_mag);
            if setup.race_type == RaceType::Championship {
                hud.lives(frame, common, setup.lives);
            }
            hud.weapon_icon(frame, common, player.weapon);
            if player.flags & flags::DIRECTION_FORWARD == 0 {
                hud.text_centered(frame, SCREEN_W / 2, SCREEN_H / 2 - 8, b"WRONG WAY", big, hud::ACCENT);
            }
            if let Some(t) = reticle {
                if let Some((x, y)) = render::screen_point::<false>(view, t) {
                    hud.reticle(frame, common, x, y);
                }
            }
        }
        if player.mode == Mode::Intro {
            let t = player.update_timer;
            let text: &[u8] = if t > ship::TIME_THREE {
                b""
            } else if t > ship::TIME_TWO {
                b"3"
            } else if t > ship::TIME_ONE {
                b"2"
            } else {
                b"1"
            };
            hud.text_centered(frame, SCREEN_W / 2, 90, text, big, hud::WHITE);
            // The view the race will start in, small where the speedometer will
            // be; Triangle changes it until the swing ends.
            if race.camera.mode == CameraMode::Intro {
                let label: &[u8] = if race.camera.start_internal { b"COCKPIT VIEW" } else { b"CHASE VIEW" };
                hud.text(frame, SCREEN_W - 8 - hud.text_width(label, Size::S8), SCREEN_H - 20, label, Size::S8, hud::WHITE);
            }
        } else if race.race_time < crate::rate::STEPS_PER_SECOND {
            hud.text_centered(frame, SCREEN_W / 2, 90, b"GO", big, hud::WHITE);
        }
        // The retail layout (PAL frames of the original, the bottom line raised
        // by the 16 lines NTSC drops). Labels and slow-changing values keep
        // their glyph packets from frame to frame (Hud::kept_text).
        if !off && !race.finished {
            hud.kept_text(frame, 0, 16, 16, b"LAP", Size::S8, hud::ACCENT);
            // "1of3": the lap, a small "OF" right after it, then the laps. The
            // lap is 0 until the ship first crosses the line, as on the PAL disc.
            let lap = (player.max_lap + 1).clamp(0, race::LAPS) as u32;
            let digits = hud::digits(&mut buf, lap);
            let of_x = 16 + hud.text_width(digits, big);
            hud.kept_text(frame, 1, 16, 25, digits, big, hud::WHITE);
            hud.kept_text(frame, 2, of_x, 25 + big_h - 9, b"OF", Size::S8, hud::ACCENT);
            let laps_x = of_x + hud.text_width(b"OF", Size::S8);
            hud.kept_text(frame, 3, laps_x, 25, hud::digits(&mut buf, race::LAPS as u32), big, hud::WHITE);
            // The circuit's lap record (this class and mode).
            hud.kept_text(frame, 4, 16, 30 + big_h, b"LAP RECORD", Size::S8, hud::ACCENT);
            hud.kept_text(frame, 5, 16, 42 + big_h, &hud::record_time_text(lap_record), Size::S8, hud::WHITE);
        }
        if !off && setup.race_type != RaceType::TimeTrial {
            hud.kept_text(frame, 6, 231, 16, b"POSITION", Size::S8, hud::ACCENT);
            hud.kept_text(frame, 7, 264, 25, hud::digits(&mut buf, player.position_rank as u32), big, hud::WHITE);
        }
        if !off && !race.finished {
            // The lap clock (HUD.C `DrawHud`): the lap in progress, from the
            // line crossing, so none on the grid; minutes and seconds large,
            // tenths small after.
            if let Some(time) = race.lap_clock() {
                let clock = hud::time_text(time);
                let clock_y = 234 - big_h;
                hud.kept_text(frame, 8, 16, clock_y, &clock[..5], big, hud::WHITE);
                hud.kept_text(frame, 9, 16 + hud.text_width(&clock[..5], big), clock_y + big_h - 7, &clock[5..], Size::S8, hud::WHITE);
            }
            // Each finished lap's time above the clock.
            for (i, &lap) in race.lap_times.iter().enumerate().take(player.max_lap.clamp(0, race::LAPS) as usize) {
                hud.time(frame, 16, 206 - i as i16 * 10, lap, Size::S8, hud::ACCENT);
            }
        }
        // The frame-rate readout is a profiling aid, not part of the game.
        if cfg!(feature = "emulator-telemetry") {
            hud.text(frame, 16, 70, hud::digits(&mut buf, fps), Size::S8, hud::ACCENT);
        }
    }
}

/// The ships' collision hulls, by model (split.rs races with them too):
/// inline, so each race has its own copy as single player did before.
#[inline(always)]
pub(crate) fn hulls(common: &Common) -> [[crate::fx::V3; 4]; SHIPS] {
    core::array::from_fn(|m| {
        let part = &common.parts(model::COLLISION + m)[0];
        let v = common.bank.vertices_of(part);
        core::array::from_fn(|k| [v[k].x as i32, v[k].y as i32, v[k].z as i32])
    })
}
