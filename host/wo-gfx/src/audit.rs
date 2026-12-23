//! `audit <disc> [--pack DIR | --no-pack]`: where each track's texture VRAM
//! goes and what could be won back losslessly, in lines (64 halfwords of a
//! texture column; a track has 13 columns of 256 lines).
//!
//! - texels: the textures' own area;
//! - lib_gap: the library's last column below its tiles, which the old
//!   layout skipped (scenery started in a fresh column);
//! - packing: what shelf packing leaves unused inside the used columns;
//! - old_free / new_free: lines left for more textures with the old layout
//!   (shelves, fresh column) and with the one wo-cook now picks;
//! - dup_same / dup_clut: textures repeating another's texels exactly,
//!   with the same CLUT or a different one;
//! - to4bpp: 8bpp textures that use at most 16 colours;
//! - planes: 4bpp textures that could share a texture with others of the
//!   same size, each in its own bit field (bits summing to at most 4).

use std::collections::HashMap;

use crate::tim::Tim;
use crate::{mip, placement, vram};

/// Halfwords a texture occupies in VRAM.
fn area(t: &Tim) -> usize {
    t.w as usize * t.h as usize
}

/// Distinct colours a texture shows (a transparent 0x0000 counts).
pub fn colours(t: &Tim) -> usize {
    let mut used = vec![false; if t.bpp == 4 { 16 } else { 256 }];
    for &p in &t.pixels {
        if t.bpp == 4 {
            for k in 0..4 {
                used[(p >> (k * 4)) as usize & 0xF] = true;
            }
        } else {
            used[p as usize & 0xFF] = true;
            used[(p >> 8) as usize] = true;
        }
    }
    let mut c: Vec<u16> = used.iter().enumerate().filter(|(_, &u)| u).map(|(i, _)| t.clut.get(i).copied().unwrap_or(0)).collect();
    c.sort();
    c.dedup();
    c.len()
}

/// Bits a texture needs to tell its colours apart.
pub fn bits(colours: usize) -> u32 {
    match colours {
        0 | 1 => 0,
        n => usize::BITS - (n - 1).leading_zeros(),
    }
}

fn lines(halfwords: usize) -> usize {
    halfwords.div_ceil(64)
}

/// Lines saved by bit-plane sharing: same-size 4bpp textures packed
/// first-fit-decreasing into 4-bit bins; each bin is one texture.
fn planes(all: &[&Tim]) -> usize {
    let mut by_size: HashMap<(u16, u16), Vec<u32>> = HashMap::new();
    for t in all.iter().filter(|t| t.bpp == 4) {
        by_size.entry((t.w, t.h)).or_default().push(bits(colours(t)));
    }
    let mut saved = 0;
    for ((w, h), mut bs) in by_size {
        bs.sort_unstable_by(|a, b| b.cmp(a));
        let mut bins: Vec<u32> = Vec::new();
        for b in &bs {
            match bins.iter_mut().find(|s| **s + b <= 4) {
                Some(s) => *s += b,
                None => bins.push(*b),
            }
        }
        saved += (bs.len() - bins.len()) * w as usize * h as usize;
    }
    lines(saved)
}

pub fn main(args: &[String]) -> Result<(), String> {
    let (mut disc, pack, dense) = crate::track_inputs(args)?;
    let total = (vram::TRACK_COLUMNS.end - vram::TRACK_COLUMNS.start) * 256;
    println!("track,capacity,texels,lib_gap,packing,old_free,new_free,new_layout,dup_same,dup_clut,to4bpp,planes,sky_colours");
    for track in 1..=14u8 {
        let new = placement::prepare(&mut disc, track, &pack, dense)?;
        let (lib, mut rest) = (new.library, new.surfaces);
        let sky_colours = match &new.wide {
            Some(image) => image.palettes.iter().flatten().collect::<std::collections::HashSet<_>>().len(),
            None => rest.get(new.scene.len()).map_or(0, colours),
        };
        // Count the same mip payload in the shelf comparison and the cooker.
        for (tim, t) in new.scene.iter().zip(&new.scene_tex) {
            if t.mips != [0; 2] {
                rest.extend([mip::shrink(tim, 1), mip::shrink(tim, 2)]);
            }
        }

        let lib_lines = lines(lib.iter().map(area).sum());
        let lib_gap = (256 - lib_lines % 256) % 256;
        // The old layout: shelves, the rest from a fresh column.
        let old = (|| -> Result<usize, String> {
            let mut v = vram::Vram::new(vram::TRACK_COLUMNS, vram::TRACK_CLUT_LINES);
            for t in &lib {
                v.place(t)?;
            }
            v.next_column();
            v.place_all(&rest)?;
            Ok(v.lines_used())
        })();
        let new_gap = if new.layout.ends_with("fresh column") { lib_gap } else { 0 };
        let new_free = total - new.vram.lines_used() - new_gap;

        let all: Vec<&Tim> = lib.iter().chain(&rest).collect();
        let texels = lines(all.iter().map(|t| area(t)).sum());
        let (mut dup_same, mut dup_clut) = (0, 0);
        let mut seen: HashMap<(u8, u16, u16, &[u16]), Vec<&[u16]>> = HashMap::new();
        for t in &all {
            let cluts = seen.entry((t.bpp, t.w, t.h, &t.pixels[..])).or_default();
            if cluts.is_empty() {
                cluts.push(&t.clut);
            } else if cluts.contains(&&t.clut[..]) {
                dup_same += area(t);
            } else {
                dup_clut += area(t);
                cluts.push(&t.clut);
            }
        }
        let to4: usize = all.iter().filter(|t| t.bpp == 8 && colours(t) <= 16).map(|t| area(t) / 2).sum();
        let (old_free, packing) = match &old {
            Ok(placed) => ((total - placed - lib_gap).to_string(), (placed - texels.min(*placed)).to_string()),
            Err(_) => ("does not fit".into(), "-".into()),
        };
        println!(
            "{track:02},{total},{texels},{lib_gap},{packing},{old_free},{new_free},{},{},{},{},{},{}",
            new.layout,
            lines(dup_same),
            lines(dup_clut),
            lines(to4),
            planes(&all),
            sky_colours,
        );
    }
    Ok(())
}
