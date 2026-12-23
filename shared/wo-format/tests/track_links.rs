//! Every link and index the race follows in a cooked track stays inside its
//! table. The guest checks them only as it reads them, and a miss there
//! stops the race. Run after cooking a disc; without one it checks nothing.
use std::{fs, path::Path};
use wo_format::{face_flags, head, section_flags, Track, NO_PICKUP, NO_SECTION};

/// The race's pickup table (`weapons::MAX_PICKUPS`).
const PICKUPS_MAX: usize = 64;

fn check(name: &str, t: &Track) {
    let sections = t.sections.len();
    let on = |s: u16| (s as usize) < sections;
    let mut base = vec![0usize; sections];
    for (i, s) in t.sections.iter().enumerate() {
        assert!(on(s.next) && on(s.prev), "{name} section {i}: next {} prev {}", s.next, s.prev);
        assert!(s.junction == NO_SECTION || on(s.junction), "{name} section {i}: junction {}", s.junction);
        let (first, count) = (s.face_start as usize, s.face_count as usize);
        assert!(count >= 3 && first + count <= t.faces.len(), "{name} section {i}: faces");
        assert!((s.vertex_start + s.vertex_count) as usize <= t.vertices.len(), "{name} section {i}: vertices");
        let faces = &t.faces[first..first + count];
        // A half on each side of the middle: the race reads the two together,
        // and a wall either side of them.
        let b = faces.iter().position(|f| f.flags & face_flags::TRACK_BASE != 0).expect("no base face");
        assert!(b + 1 < count && faces[b + 1].flags & face_flags::TRACK_BASE != 0, "{name} section {i}: one base face");
        base[i] = first + b;
        for f in faces {
            assert!(f.corners.iter().all(|&c| (c as u16) < s.vertex_count), "{name} section {i}: corner");
            assert!((f.tile as usize) < t.tiles.len(), "{name} section {i}: tile {}", f.tile);
            assert!(f.normal != [0; 3], "{name} section {i}: no normal");
        }
    }
    // Where a branch leaves, a section has no wall on that side. The wall
    // tests then read the face beside the road all the same, and a
    // neighbour's first and fourth, which can be another section's.
    for (i, s) in t.sections.iter().enumerate() {
        let first = s.face_start as usize;
        assert!(base[i] > 0, "{name} section {i}: no face before the road");
        for f in [base[i] - 1, base[i], base[i] + 1, base[i] + 2, first, first + 3] {
            let inside = t.faces.get(f).is_some_and(|f| f.corners.iter().all(|&c| s.vertex_start as usize + (c as usize) < t.vertices.len()));
            assert!(inside, "{name} section {i}: face {f}");
        }
    }
    for tile in t.tiles {
        for slot in tile.near.iter().chain(&tile.med).chain([&tile.far]) {
            assert!((*slot as usize) < t.slots.len(), "{name}: slot {slot}");
        }
    }
    for c in t.chunks {
        assert!((c.section_start + c.section_count) as usize <= sections, "{name}: chunk sections");
        assert!((c.object_start + c.object_count) as usize <= t.objects.len(), "{name}: chunk objects");
    }
    for (i, o) in t.objects.iter().enumerate() {
        let heads = o.head_start as usize..o.head_start as usize + o.prim_count as usize;
        let verts = o.vertex_start as usize + o.vertex_count as usize;
        assert!(heads.end <= t.prim_heads.len() && verts <= t.object_vertices.len(), "{name} object {i}");
        assert!(o.sprite_start as usize + o.sprite_count as usize <= t.sprites.len(), "{name} object {i}: sprites");
        // The templates come from their own chunk; loading a race checks them.
        for &h in &t.prim_heads[heads] {
            let corners = if h & head::QUAD != 0 { 4 } else { 3 };
            assert!((0..corners).all(|k| head::corner(h, k) < o.vertex_count as u32), "{name} object {i}: corner");
        }
    }
    // The main path closes on section 0, and each branch reaches a section
    // with a junction, within one pass over the sections.
    let (mut s, mut main, mut pickups) = (0u16, 0, 0);
    loop {
        let mut count = |s: u16| {
            for (face, flag) in [(base[s as usize], face_flags::PICKUP_LEFT), (base[s as usize] + 1, face_flags::PICKUP_RIGHT)] {
                let f = &t.faces[face];
                if f.flags & flag != 0 {
                    assert!(f.pickup != NO_PICKUP && (f.pickup as usize) < PICKUPS_MAX, "{name} section {s}: pickup");
                    pickups += 1;
                }
            }
        };
        count(s);
        let j = t.sections[s as usize].junction;
        if j != NO_SECTION {
            let (mut b, mut left) = (j, sections);
            loop {
                count(b);
                b = t.sections[b as usize].next;
                if t.sections[b as usize].junction != NO_SECTION {
                    break;
                }
                left -= 1;
                assert!(left > 0, "{name}: branch from {s} does not end");
            }
        }
        s = t.sections[s as usize].next;
        main += 1;
        if s == 0 {
            break;
        }
        assert!(main < sections, "{name}: main path does not close");
    }
    assert!(pickups <= PICKUPS_MAX, "{name}: {pickups} pickups");
    let jumps = t.sections.iter().filter(|s| s.flags & section_flags::JUMP != 0).count();
    println!("{name}: {sections} sections, {main} on the main path, {pickups} pickups, {jumps} jumps");
}

#[test]
fn every_cooked_track_links_inside_its_tables() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/tracks");
    let Ok(files) = fs::read_dir(&dir) else { return };
    for file in files.map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wot")) {
        let bytes = fs::read(&file).unwrap();
        let mut words = vec![0u32; bytes.len().div_ceil(4)];
        // SAFETY: the words hold at least the bytes copied.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), words.as_mut_ptr().cast(), bytes.len()) };
        let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), bytes.len()) };
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let track = Track::parse(bytes).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        check(&name, &track);
    }
}
