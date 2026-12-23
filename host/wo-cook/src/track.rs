//! The original track files (`TRACK.TRV/TRF/TRS`, `LIBRARY.TTF`), all
//! big-endian, into [`wo_format`] tables.

use wo_format::{face_flags, Face, Section, Tile, Vertex, NO_PICKUP, NO_SECTION};

const TRV_SIZE: usize = 16;
const TRF_SIZE: usize = 20;
const TRS_SIZE: usize = 156;
const TTF_SIZE: usize = 42;
/// The section layout the original loader accepts.
const TRS_VERSION: i16 = 8;

pub struct Cooked {
    pub pickups: u16,
    pub sections: Vec<Section>,
    pub vertices: Vec<Vertex>,
    pub faces: Vec<Face>,
    pub tiles: Vec<Tile>,
}

fn be16(b: &[u8], at: usize) -> i16 {
    i16::from_be_bytes([b[at], b[at + 1]])
}

fn be32(b: &[u8], at: usize) -> i32 {
    i32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn records(bytes: &[u8], size: usize, what: &str) -> Result<usize, String> {
    if bytes.len() % size != 0 {
        return Err(format!("{what}: {} bytes is not a whole number of {size}-byte records", bytes.len()));
    }
    Ok(bytes.len() / size)
}

pub fn tiles(ttf: &[u8], slot_count: usize) -> Result<Vec<Tile>, String> {
    let count = records(ttf, TTF_SIZE, "LIBRARY.TTF")?;
    let mut out = Vec::with_capacity(count);
    for t in 0..count {
        let slot = |i: usize| -> Result<u16, String> {
            let v = be16(ttf, t * TTF_SIZE + i * 2) as u16;
            if v as usize >= slot_count {
                return Err(format!("tile {t} names texture {v} of {slot_count}"));
            }
            Ok(v)
        };
        let mut tile = Tile { near: [0; 16], med: [0; 4], far: 0, _pad: 0 };
        for i in 0..16 {
            tile.near[i] = slot(i)?;
        }
        for i in 0..4 {
            tile.med[i] = slot(16 + i)?;
        }
        tile.far = slot(20)?;
        out.push(tile);
    }
    Ok(out)
}

pub fn cook(trv: &[u8], trf: &[u8], trs: &[u8], tiles: Vec<Tile>) -> Result<Cooked, String> {
    let world: Vec<[i32; 3]> = (0..records(trv, TRV_SIZE, "TRACK.TRV")?)
        .map(|i| [be32(trv, i * 16), be32(trv, i * 16 + 4), be32(trv, i * 16 + 8)])
        .collect();
    let face_count = records(trf, TRF_SIZE, "TRACK.TRF")?;
    let section_count = records(trs, TRS_SIZE, "TRACK.TRS")?;
    if section_count >= NO_SECTION as usize || face_count > u16::MAX as usize {
        return Err("track is larger than the cooked format's 16-bit indices".into());
    }

    let index = |v: i32, what: &str| -> Result<u16, String> {
        if v < 0 || v as usize >= section_count {
            return Err(format!("{what} {v} is not a section"));
        }
        Ok(v as u16)
    };

    let mut sections = Vec::with_capacity(section_count);
    let mut vertices = Vec::new();
    let mut faces = Vec::with_capacity(face_count);
    let mut next_face = 0usize;
    let mut pickups = 0u16;
    for s in 0..section_count {
        let r = &trs[s * TRS_SIZE..(s + 1) * TRS_SIZE];
        let junction = be32(r, 0);
        let center = [be32(r, 12), be32(r, 16), be32(r, 20)];
        let version = be16(r, 24);
        if version != TRS_VERSION {
            return Err(format!("section {s} has layout version {version}, expected {TRS_VERSION}"));
        }
        // Skipped: objects, the view lists and the high/med lists (the
        // original's precomputed visibility), 26..142.
        let face_start = be16(r, 142) as usize;
        let section_faces = be16(r, 144) as usize;
        let flags = be16(r, 150) as u16;
        if face_start != next_face {
            return Err(format!("section {s} faces start at {face_start}, expected {next_face}"));
        }
        next_face += section_faces;
        if next_face > face_count {
            return Err(format!("section {s} faces run past the face table"));
        }

        // The section's own copy of every vertex its faces use, relative
        // to its origin (its centre rounded to 4096, see section_origin).
        let vertex_start = vertices.len();
        let mut local: Vec<usize> = Vec::new();
        let mut radius = 0i64;
        for f in face_start..face_start + section_faces {
            let b = &trf[f * TRF_SIZE..(f + 1) * TRF_SIZE];
            let ids = [be16(b, 0), be16(b, 2), be16(b, 4), be16(b, 6)];
            let flags = b[15];
            // Texture order (0,0), (1,0), (0,1), (1,1); see the rewrite's
            // track_uv table for how the flip bit mirrors it.
            let order = if flags & face_flags::FLIP_TEXTURE != 0 { [0, 1, 3, 2] } else { [1, 0, 2, 3] };
            let mut corners = [0u8; 4];
            for (c, &k) in order.iter().enumerate() {
                let id = ids[k];
                if id < 0 || id as usize >= world.len() {
                    return Err(format!("face {f} names vertex {id}"));
                }
                let slot = match local.iter().position(|&v| v == id as usize) {
                    Some(slot) => slot,
                    None => {
                        let p = world[id as usize];
                        let o = wo_format::section_origin(center);
                        let d = [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
                        if d.iter().any(|&c| c < i16::MIN as i32 || c > i16::MAX as i32) {
                            return Err(format!("section {s}: vertex {id} is {d:?} from its origin"));
                        }
                        let r = [p[0] - center[0], p[1] - center[1], p[2] - center[2]];
                        radius = radius.max(r.iter().map(|&c| (c as i64).pow(2)).sum());
                        vertices.push(Vertex { x: d[0] as i16, y: d[1] as i16, z: d[2] as i16, _pad: 0 });
                        local.push(id as usize);
                        local.len() - 1
                    }
                };
                if slot >= wo_format::MAX_SECTION_POINTS {
                    return Err(format!("section {s} uses more than {} vertices", wo_format::MAX_SECTION_POINTS));
                }
                corners[c] = slot as u8;
            }
            let tile = b[14];
            if tile as usize >= tiles.len() {
                return Err(format!("face {f} names tile {tile} of {}", tiles.len()));
            }
            let color = u32::from(b[16]) | u32::from(b[17]) << 8 | u32::from(b[18]) << 16;
            // Boost pads glow blue, as the original tints them.
            let color = if flags & face_flags::BOOST != 0 { 0xFF << 16 } else { color };
            let pickup = if flags & (face_flags::PICKUP_LEFT | face_flags::PICKUP_RIGHT) != 0 {
                pickups += 1;
                pickups - 1
            } else {
                NO_PICKUP
            };
            faces.push(Face {
                corners,
                tile,
                flags,
                pickup,
                color,
                normal: [be16(b, 8), be16(b, 10), be16(b, 12)],
                _pad2: 0,
            });
        }

        let radius = (radius as f64).sqrt().ceil() as u32;
        sections.push(Section {
            center,
            next: index(be32(r, 8), "next section")?,
            prev: index(be32(r, 4), "previous section")?,
            junction: if junction == -1 { NO_SECTION } else { index(junction, "junction")? },
            flags,
            face_start: face_start as u16,
            face_count: section_faces as u16,
            vertex_start: vertex_start as u16,
            vertex_count: (vertices.len() - vertex_start) as u16,
            radius: radius.min(u16::MAX as u32) as u16,
            num: 0,
        });
        if vertices.len() > u16::MAX as usize {
            return Err("more section vertices than the cooked format's 16-bit indices".into());
        }
    }
    if next_face != face_count {
        return Err(format!("sections cover {next_face} of {face_count} faces"));
    }
    number(&mut sections)?;
    Ok(Cooked { pickups, sections, vertices, faces, tiles })
}

/// Race-progress numbers, as the original assigns them: along the main
/// path from section 0, a junction's branch numbered on from its start,
/// then the main path resuming at the number after the start's own.
fn number(sections: &mut [Section]) -> Result<(), String> {
    let mut num = 0u16;
    let mut s = 0usize;
    for _ in 0..sections.len() {
        sections[s].num = num;
        num += 1;
        if sections[s].junction != NO_SECTION {
            let mut j = sections[s].junction as usize;
            for _ in 0..sections.len() {
                sections[j].num = num;
                num += 1;
                j = sections[j].next as usize;
                if sections[j].junction != NO_SECTION {
                    break;
                }
            }
            num = sections[s].num + 1;
        }
        s = sections[s].next as usize;
        if s == 0 {
            return Ok(());
        }
    }
    Err("the main path does not return to section 0".into())
}
