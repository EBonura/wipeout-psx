//! Native finish-boundary fixtures, not an earned race journey.
use super::*;

fn with_race(first: u8, second: u8, run: impl FnOnce(&mut Race, &World)) {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes =
        std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture"))
            .unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let circuit = Circuit {
        start_line: track.header.start_line,
        behind_speed: 0,
        spread_base: 0,
        spread_factor: 0,
    };
    let mut storage = MaybeUninit::uninit();
    let race = Race::init_split(
        &mut storage,
        &world,
        first,
        second,
        0,
        circuit,
        1,
        &[[[0; 3]; 4]; SHIPS],
    );
    for ship in &mut race.ships {
        ship.max_lap = 0;
        ship.total_section_num = -1000;
    }
    run(race, &world);
}

#[test]
fn same_update_finishers_freeze_by_progress_for_both_seatings() {
    for (first, second) in [(7, 6), (6, 7)] {
        with_race(first, second, |race, world| {
            assert_eq!(race.player, first as usize);
            assert_eq!(race.second.as_ref().unwrap().ship, second as usize);
            race.ships[7].max_lap = LAPS;
            race.ships[6].max_lap = LAPS;
            race.ships[7].total_section_num = 3 * world.main_sections as i32 + 4;
            race.ships[6].total_section_num = 3 * world.main_sections as i32 + 2;
            // The earlier crossing can have a longer sum of lap clocks:
            // each human's clock starts at their own initial line crossing.
            race.finish_time = 900;
            race.second.as_mut().unwrap().finish_time = 700;
            race.rank(world);
            assert_eq!(&race.finish_order[..2], &[7, 6]);
            assert_eq!(
                (race.ships[7].position_rank, race.ships[6].position_rank),
                (1, 2)
            );
        });
    }
}

#[test]
fn previous_finisher_keeps_rank_when_later_pair_crosses_together() {
    with_race(7, 6, |race, world| {
        race.ships[2].max_lap = LAPS;
        race.ships[2].total_section_num = 400;
        race.rank(world);
        assert_eq!(&race.finish_order[..1], &[2]);
        race.ships[2].total_section_num = -2000;
        race.ships[7].max_lap = LAPS;
        race.ships[6].max_lap = LAPS;
        race.ships[7].total_section_num = 404;
        race.ships[6].total_section_num = 402;
        race.rank(world);
        assert_eq!(&race.finish_order[..3], &[2, 7, 6]);
        race.ships[7].total_section_num = -3000;
        race.ships[6].total_section_num = 5000;
        race.rank(world);
        assert_eq!(&race.order[..3], &[2, 7, 6]);
        assert_eq!(race.finishers, 3);
    });
}

#[test]
fn equal_progress_uses_track_projection_for_new_finishers() {
    with_race(7, 6, |race, world| {
        for id in [6, 7] {
            race.ships[id].max_lap = LAPS;
            race.ships[id].total_section_num = 404;
            race.ships[id].section = race.ships[7].section;
            race.ships[id].pos = world.center(race.ships[id].section).map(|c| c << 6);
        }
        let section = race.ships[7].section;
        race.ships[7].pos = world.center(world.next(section)).map(|c| c << 6);
        race.rank(world);
        assert_eq!(&race.finish_order[..2], &[7, 6]);
    });
}

#[test]
fn exact_key_ties_keep_existing_lower_ship_id_order() {
    with_race(7, 6, |race, world| {
        let section = race.ships[7].section;
        for id in [6, 7] {
            race.ships[id].max_lap = LAPS;
            race.ships[id].total_section_num = 404;
            race.ships[id].section = section;
            race.ships[id].pos = world.center(section).map(|c| c << 6);
        }
        race.rank(world);
        assert_eq!(&race.finish_order[..2], &[6, 7]);
    });
}

#[test]
fn equal_relative_offsets_in_different_sections_use_ranked_ship_direction() {
    with_race(7,6,|race,world| {
        let a = race.ships[7].section;
        let da = fx::sub(world.center(world.next(a)),world.center(a));
        // Same local offset, different section lengths/directions: native
        // distances tie because both use i's direction. The old global dot
        // key gives ship7 more progress and therefore wrongly beats ID6.
        let (b,offset) = (0..world.main_sections).find_map(|b| {
            let db = fx::sub(world.center(world.next(b)),world.center(b));
            [[64,0,0],[0,64,0],[0,0,64],[-64,0,0]].into_iter()
                .find(|v| fx::dot64(*v,da) > fx::dot64(*v,db))
                .map(|v|(b,v))
        }).expect("owner track contains distinct section directions");
        for (id,sect) in [(7,a),(6,b)] {
            race.ships[id].section=sect;
            race.ships[id].pos=fx::add(world.center(sect),offset).map(|v|v<<6);
            race.ships[id].total_section_num=404;
            race.ships[id].max_lap=LAPS;
        }
        assert!(race.rank_ahead(world,7,6));
        assert!(!race.rank_ahead(world,6,7));
        race.rank(world);
        assert_eq!(&race.finish_order[..2],&[6,7]);
    });
}

#[test]
fn head_to_head_rank_excludes_six_inactive_rivals() {
    with_race(7,6,|race,world| {
        race.hud_participants=(1<<7)|(1<<6);
        for id in 0..6 {race.ships[id].total_section_num=32000;race.ships[id].position_rank=8;}
        race.ships[7].total_section_num=400;
        race.ships[6].total_section_num=401;
        race.rank(world);
        assert_eq!((race.ships[6].position_rank,race.ships[7].position_rank),(1,2));
        assert_eq!(&race.order[..2],&[6,7]);
        assert!(race.ships[..6].iter().all(|s|s.position_rank==8));
    });
}

#[test]
fn quantized_projection_tie_uses_id_despite_nonzero_dot_progress() {
    with_race(7,6,|race,world| {
        let section=race.ships[7].section;
        let direction=fx::sub(world.center(world.next(section)),world.center(section));
        let offset=[[1,0,0],[-1,0,0],[0,0,1],[0,0,-1]].into_iter().find(|v| {
            fx::dot64(*v,direction).is_positive() &&
            (psx::rcos(psx::get_ang(*v,direction)>>3)*psx::magnitude(*v)>>12)==0
        }).expect("owner section has a sub-unit native distance tie");
        for id in [6,7] {
            race.ships[id].section=section;
            race.ships[id].total_section_num=404;
            race.ships[id].pos=world.center(section).map(|v|v<<6);
            race.ships[id].max_lap=LAPS;
        }
        race.ships[7].pos=fx::add(world.center(section),offset).map(|v|v<<6);
        race.rank(world);
        assert_eq!(&race.finish_order[..2],&[6,7]);
    });
}
