//! VRAM placement for everything a track uploads.
//!
//! The two 320x240 framebuffers fill x 0..320, y 0..480. Textures are
//! shelf-packed into the 64-halfword columns to their right (11 across, two
//! rows of 256 lines); each column is the start of a texture page, so a
//! texture never straddles a page. CLUTs fill the strip below the
//! framebuffers, lines 480..511, deduplicated. Line 511 is left to the HUD.

use std::collections::HashMap;
use wo_format::{clut_word, tpage_word};

use crate::tim::Tim;

use std::ops::Range;

const COLUMN_X0: u16 = 320;
const COLUMNS_PER_ROW: u16 = 11;
const CLUT_STRIP_W: u16 = 320;

/// Each track's textures: every column of the first row and two of the
/// second (the largest tracks need 12), and the first 20 CLUT lines.
pub const TRACK_COLUMNS: Range<usize> = 0..13;
pub const TRACK_CLUT_LINES: Range<u16> = 480..500;
/// Assets every race shares (ships, weapons, HUD), kept resident across
/// tracks: the rest of the second row and CLUT lines up to the HUD font's.
// Column 960 is reserved for one original 128x140 result portrait.
// Packing fails rather than moving any pixels into the portrait owner.
pub const COMMON_COLUMNS: Range<usize> = 13..21;
pub const COMMON_CLUT_LINES: Range<u16> = 500..510;

pub struct Block {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub pixels: Vec<u16>,
}

/// Where a placed texture ended up, in the terms a polygon packet uses.
#[derive(Copy, Clone, Debug)]
pub struct TexRef {
    pub clut: u16,
    pub tpage: u16,
    /// Texel origin inside the page.
    pub u: u8,
    pub v: u8,
    /// Size in texels.
    pub w: u16,
    pub h: u16,
    /// UV dimensions from the source model when the image has been resized.
    pub source_size: Option<(u16, u16)>,
    /// Billboard mip levels ([`wo_format::Sprite::mips`]): set only on
    /// scenery textures given smaller copies.
    pub mips: [u32; 2],
    /// Billboard textures: [`wo_format::Sprite::spans`].
    pub spans: u16,
}

/// A horizontal band of a column: its top, height and how much is filled.
struct Shelf {
    y: u16,
    h: u16,
    x: u16,
}

/// How a column packs its textures.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Packer {
    /// Shelves, first fit.
    Shelf,
    /// Maximal free rectangles, best short-side fit.
    MaxRects,
}

#[derive(Copy, Clone, Debug)]
struct Rect {
    x: u16,
    y: u16,
    w: u16,
    h: u16,
}

impl Rect {
    fn contains(&self, o: &Rect) -> bool {
        o.x >= self.x && o.y >= self.y && o.x + o.w <= self.x + self.w && o.y + o.h <= self.y + self.h
    }
    fn overlaps(&self, o: &Rect) -> bool {
        o.x < self.x + self.w && self.x < o.x + o.w && o.y < self.y + self.h && self.y < o.y + o.h
    }
}

struct Column {
    x: u16,
    y: u16,
    shelves: Vec<Shelf>,
    /// MaxRects: the free rectangles, and the lowest edge in use.
    free: Vec<Rect>,
    bottom: u16,
    // Rightmost allocated halfword, exclusive. Transparent pixels count.
    row_end: [u16; 256],
    packer: Packer,
    pixels: Vec<u16>,
}

impl Column {
    fn used(&self) -> u16 {
        match self.packer {
            Packer::Shelf => self.shelves.last().map_or(0, |s| s.y + s.h),
            Packer::MaxRects => self.bottom,
        }
    }

    fn fit(&mut self, w: u16, h: u16) -> Option<(u16, u16)> {
        match self.packer {
            Packer::Shelf => self.fit_shelf(w, h),
            Packer::MaxRects => self.fit_maxrects(w, h),
        }
    }

    /// Best short-side fit among the free rectangles, then the lowest; the
    /// used one is split and every free rectangle it overlaps is cut.
    fn fit_maxrects(&mut self, w: u16, h: u16) -> Option<(u16, u16)> {
        let r = *self
            .free
            .iter()
            .filter(|f| f.w >= w && f.h >= h)
            .min_by_key(|f| ((f.w - w).min(f.h - h), (f.w - w).max(f.h - h), f.y, f.x))?;
        let placed = Rect { x: r.x, y: r.y, w, h };
        let mut next = Vec::with_capacity(self.free.len() + 4);
        for f in &self.free {
            if !f.overlaps(&placed) {
                next.push(*f);
                continue;
            }
            if placed.x > f.x {
                next.push(Rect { x: f.x, y: f.y, w: placed.x - f.x, h: f.h });
            }
            if placed.x + placed.w < f.x + f.w {
                next.push(Rect { x: placed.x + placed.w, y: f.y, w: f.x + f.w - placed.x - placed.w, h: f.h });
            }
            if placed.y > f.y {
                next.push(Rect { x: f.x, y: f.y, w: f.w, h: placed.y - f.y });
            }
            if placed.y + placed.h < f.y + f.h {
                next.push(Rect { x: f.x, y: placed.y + placed.h, w: f.w, h: f.y + f.h - placed.y - placed.h });
            }
        }
        // Drop rectangles inside others.
        let mut kept: Vec<Rect> = Vec::with_capacity(next.len());
        for (i, a) in next.iter().enumerate() {
            let inside = next.iter().enumerate().any(|(j, b)| i != j && b.contains(a) && (!a.contains(b) || j < i));
            if !inside {
                kept.push(*a);
            }
        }
        self.free = kept;
        self.bottom = self.bottom.max(placed.y + h);
        Some((placed.x, placed.y))
    }

    /// First fit: an open shelf tall enough, else a new shelf at the top.
    fn fit_shelf(&mut self, w: u16, h: u16) -> Option<(u16, u16)> {
        if let Some(s) = self.shelves.iter_mut().find(|s| s.h >= h && s.x + w <= 64) {
            s.x += w;
            return Some((s.x - w, s.y));
        }
        let top = self.used();
        if top + h > 256 {
            return None;
        }
        self.shelves.push(Shelf { y: top, h, x: w });
        Some((0, top))
    }
}

pub struct Vram {
    columns: Vec<Column>,
    placements: Vec<String>,
    /// Columns before this one are full.
    current: usize,
    clut_x: u16,
    clut_y: u16,
    clut_lines: Range<u16>,
    cluts: HashMap<Vec<u16>, u16>,
    clut_strip: Vec<u16>,
}

impl Vram {
    /// An allocator for `columns` (of the 22, first row then second) and
    /// CLUT lines `clut_lines`, packing with shelves.
    pub fn new(columns: Range<usize>, clut_lines: Range<u16>) -> Self {
        Self::with_packer(columns, clut_lines, Packer::Shelf)
    }

    pub fn with_packer(columns: Range<usize>, clut_lines: Range<u16>, packer: Packer) -> Self {
        let columns = columns
            .map(|i| i as u16)
            .map(|i| Column {
                x: COLUMN_X0 + 64 * (i % COLUMNS_PER_ROW),
                y: 256 * (i / COLUMNS_PER_ROW),
                shelves: Vec::new(),
                free: vec![Rect { x: 0, y: 0, w: 64, h: 256 }],
                bottom: 0,
                row_end: [0; 256],
                packer,
                pixels: vec![0; 64 * 256],
            })
            .collect();
        Self {
            columns,
            placements: Vec::new(),
            current: 0,
            clut_x: 0,
            clut_y: clut_lines.start,
            cluts: HashMap::new(),
            clut_strip: vec![0; (CLUT_STRIP_W * (clut_lines.end - clut_lines.start)) as usize],
            clut_lines,
        }
    }

    /// Starts placing in a fresh column, so one group's textures (the
    /// track library) are not interleaved with the next's.
    pub fn next_column(&mut self) {
        while self.columns.get(self.current).is_some_and(|c| c.used() > 0) {
            self.current += 1;
        }
    }

    /// Places a group tallest first, which packs shelves tighter; the
    /// references come back in the group's own order.
    pub fn place_all(&mut self, tims: &[Tim]) -> Result<Vec<TexRef>, String> {
        self.place_grouped(tims, &[])
    }

    fn place_grouped(&mut self, tims: &[Tim], group: &[usize]) -> Result<Vec<TexRef>, String> {
        let mut order: Vec<usize> = (0..tims.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse((group.contains(&i), tims[i].h, tims[i].w)));
        let mut out = vec![None; tims.len()];
        for i in order {
            out[i] = Some(self.place(&tims[i])?);
        }
        Ok(out.into_iter().map(Option::unwrap).collect())
    }

    fn clut(&mut self, clut: &[u16]) -> Result<u16, String> {
        if let Some(&word) = self.cluts.get(clut) {
            return Ok(word);
        }
        let w = clut.len() as u16;
        if self.clut_x + w > CLUT_STRIP_W {
            self.clut_x = 0;
            self.clut_y += 1;
        }
        if self.clut_y >= self.clut_lines.end {
            return Err(format!("CLUTs overflow lines {:?} of the strip below the framebuffers", self.clut_lines));
        }
        let row = (self.clut_y - self.clut_lines.start) as usize * CLUT_STRIP_W as usize;
        let at = row + self.clut_x as usize;
        self.clut_strip[at..at + clut.len()].copy_from_slice(clut);
        let word = clut_word(self.clut_x, self.clut_y);
        self.clut_x += w;
        self.cluts.insert(clut.to_vec(), word);
        Ok(word)
    }

    pub fn place(&mut self, tim: &Tim) -> Result<TexRef, String> {
        if tim.w > 64 || tim.h > 256 {
            return Err(format!("a {}x{} halfword texture does not fit a page column", tim.w, tim.h));
        }
        let clut = self.clut(&tim.clut)?;
        let from = self.current.min(self.columns.len());
        let spot = self.columns[from..]
            .iter_mut()
            .find_map(|c| c.fit(tim.w, tim.h).map(|(x, y)| (c.x, c.y, x, y)));
        let Some((cx, cy, x, y)) = spot else {
            return Err(format!("textures overflow VRAM columns (a {}x{} halfword texture)", tim.w, tim.h));
        };
        let column = self.columns.iter_mut().find(|c| c.x == cx && c.y == cy).unwrap();
        for row in 0..tim.h as usize {
            let end = &mut column.row_end[y as usize + row];
            *end = (*end).max(x + tim.w);
            let dst = (y as usize + row) * 64 + x as usize;
            let src = row * tim.w as usize;
            column.pixels[dst..dst + tim.w as usize].copy_from_slice(&tim.pixels[src..src + tim.w as usize]);
        }
        let per_halfword = if tim.bpp == 4 { 4 } else { 2 };
        Ok(TexRef {
            clut,
            tpage: tpage_word(cx, cy, tim.bpp == 8),
            u: (x * per_halfword) as u8,
            v: y as u8,
            w: tim.w * per_halfword,
            h: tim.h,
            source_size: None,
            mips: [0; 2],
            spans: 0,
        })
    }

    /// Metadata for identifying sampled images in GP0 captures. This does
    /// not change packing, cooked pixel bytes or guest memory.
    pub fn place_named(&mut self,tim: &Tim,source: &str,entry: usize) -> Result<TexRef,String> {
        let t=self.place(tim)?;
        self.placements.push(format!("{source},{entry},{},{},{},{},{},{}",t.clut,t.tpage,t.u,t.v,t.w,t.h));
        Ok(t)
    }
    pub fn write_placements(&self,path: &std::path::Path) -> Result<(),String> {
        let mut text=String::from("source,entry,clut,tpage,u,v,width,height\n");
        for row in &self.placements {text.push_str(row);text.push('\n');}
        std::fs::write(path,text).map_err(|e| e.to_string())
    }

    /// The rectangles to upload: each used column's filled lines, and the
    /// CLUT strip's used lines.
    pub fn blocks(&self) -> Vec<Block> {
        let mut out: Vec<Block> = self
            .columns
            .iter()
            .filter_map(|c| {
                let h = c.used();
                (h > 0).then(|| Block { x: c.x, y: c.y, w: 64, h, pixels: c.pixels[..64 * h as usize].to_vec() })
            })
            .collect();
        self.append_cluts(&mut out);
        out
    }

    fn append_cluts(&self, out: &mut Vec<Block>) {
        let lines = self.clut_y - self.clut_lines.start + (self.clut_x > 0) as u16;
        if lines > 0 {
            out.push(Block {
                x: 0,
                y: self.clut_lines.start,
                w: CLUT_STRIP_W,
                h: lines,
                pixels: self.clut_strip[..(CLUT_STRIP_W * lines) as usize].to_vec(),
            });
        }
    }

    /// Skip unused right margins without changing page placement. Allow
    /// one extra transfer per column for a saving of nearly a CD sector.
    pub fn compact_blocks(&self) -> Vec<Block> {
        // At this threshold the US track set recovers the sectors added
        // by the dense textures, keeping the following media at its old LBA.
        const MIN_SAVED_HALFWORDS: usize = 1848 / 2;
        let mut out = Vec::new();
        for c in &self.columns {
            let h = c.used() as usize;
            if h == 0 { continue; }
            let ends = &c.row_end[..h];
            let width = |rows: &[u16]| usize::from(rows.iter().copied().max().unwrap()).next_multiple_of(2);
            let full = width(ends);
            let mut best = full * h;
            let mut cut = h;
            for i in 1..h {
                if ends[i] == ends[i - 1] { continue; }
                let cost = width(&ends[..i]) * i + width(&ends[i..]) * (h - i) + 4;
                if cost < best && cost + MIN_SAVED_HALFWORDS <= full * h {
                    best = cost;
                    cut = i;
                }
            }
            for (a, b) in [(0, cut), (cut, h)] {
                if a == b { continue; }
                let w = width(&ends[a..b]);
                if w == 0 { continue; }
                let pixels = c.pixels[64 * a..64 * b].chunks_exact(64)
                    .flat_map(|row| row[..w].iter().copied()).collect();
                out.push(Block { x: c.x, y: c.y + a as u16, w: w as u16, h: (b - a) as u16, pixels });
            }
        }
        self.append_cluts(&mut out);
        out
    }

    /// The first CLUT line after the ones this allocator filled.
    pub fn clut_end(&self) -> u16 {
        self.clut_y + (self.clut_x > 0) as u16
    }

    /// Lines in use, summed over the columns.
    pub fn lines_used(&self) -> usize {
        self.columns.iter().map(|c| c.used() as usize).sum()
    }

    pub fn columns_used(&self) -> usize {
        self.columns.iter().filter(|c| c.used() > 0).count()
    }
}

/// Lines the library leaves unused in its last column.
fn library_gap(library: &[Tim]) -> usize {
    let lines = library.iter().map(|t| t.w as usize * t.h as usize).sum::<usize>().div_ceil(64);
    (256 - lines % 256) % 256
}

/// A track's textures placed by [`place_track`]: the allocator, the
/// library's references, and the rest's (in the order given).
pub struct TrackPlacement {
    pub vram: Vram,
    pub library: Vec<TexRef>,
    pub rest: Vec<TexRef>,
    /// Which layout won, for the cook log.
    pub layout: &'static str,
}

/// Places a track's library tiles in the supplied order and then the rest
/// (scenery and sky, tallest first), trying each layout and keeping the
/// one that leaves the most lines free: shelves or maximal rectangles, and
/// the rest starting in a fresh column or filling the library's last one.
/// Only where textures sit changes, never their texels.
pub fn place_track(library: &[Tim], order: &[usize], rest: &[Tim], source: &str, group: &[usize]) -> Result<TrackPlacement, String> {
    let layouts: [(&str, Packer, bool); 4] = [
        ("shelves/fresh column", Packer::Shelf, true),
        ("shelves/shared column", Packer::Shelf, false),
        ("maxrects/fresh column", Packer::MaxRects, true),
        ("maxrects/shared column", Packer::MaxRects, false),
    ];
    let mut best: Option<(usize, TrackPlacement)> = None;
    let mut last_err = String::new();
    for (layout, packer, fresh) in layouts {
        let attempt = (|| -> Result<TrackPlacement, String> {
            let mut vram = Vram::with_packer(TRACK_COLUMNS, TRACK_CLUT_LINES, packer);
            // Keep the original slot IDs in both LIBRARY.TTF and the placement log.
            let mut slots = vec![None; library.len()];
            for &i in order {
                slots[i] = Some(vram.place_named(&library[i], source, i)?);
            }
            let library = slots.into_iter().map(Option::unwrap).collect();
            if fresh {
                vram.next_column();
            }
            let rest = vram.place_grouped(rest, group)?;
            if let Some(&first) = group.first() {
                if group.iter().any(|&i| rest[i].tpage != rest[first].tpage) {
                    return Err("hot textures did not fit together".into());
                }
            }
            Ok(TrackPlacement { vram, library, rest, layout })
        })();
        match attempt {
            Ok(p) => {
                // Lines in use, counting a skipped column remainder as used.
                let mut lines = p.vram.lines_used();
                if fresh {
                    lines += library_gap(library);
                }
                if best.as_ref().is_none_or(|(b, _)| lines < *b) {
                    best = Some((lines, p));
                }
            }
            Err(e) => last_err = e,
        }
    }
    best.map(|(_, p)| p).ok_or(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(w: u16, h: u16, marker: u16) -> Tim {
        Tim {
            w, h, bpp: 4, source_xy: (0, 0),
            pixels: vec![marker; w as usize * h as usize],
            clut: vec![marker; 16],
        }
    }

    #[test]
    fn compact_upload_keeps_transparent_texels_and_odd_widths() {
        for packer in [Packer::Shelf, Packer::MaxRects] {
            let mut vram = Vram::with_packer(TRACK_COLUMNS, TRACK_CLUT_LINES, packer);
            let tiles = [tile(64, 128, 7), tile(17, 128, 0)];
            let refs = vram.place_all(&tiles).unwrap();
            let blocks = vram.compact_blocks();
            assert_eq!(blocks.len(), 3);
            assert_eq!((blocks[1].w, blocks[1].h), (18, 128));
            // Previous VRAM contents must not show through transparent pixels.
            let mut memory = vec![0xffff; 1024 * 512];
            for b in blocks {
                for (y, row) in b.pixels.chunks_exact(b.w as usize).enumerate() {
                    let at = (b.y as usize + y) * 1024 + b.x as usize;
                    memory[at..at + row.len()].copy_from_slice(row);
                }
            }
            for (t, r) in tiles.iter().zip(refs) {
                let x = (r.tpage as usize & 15) * 64 + r.u as usize / 4;
                let y = (r.tpage as usize >> 4 & 1) * 256 + r.v as usize;
                for (i, row) in t.pixels.chunks_exact(t.w as usize).enumerate() {
                    let at = (y + i) * 1024 + x;
                    assert_eq!(&memory[at..at + row.len()], row);
                }
                let clut = r.clut as usize * 16;
                assert_eq!(&memory[clut..clut + 16], t.clut.as_slice());
            }
        }
    }

    #[test]
    fn road_packing_changes_placement_without_renumbering_slots() {
        let road: Vec<_> = (1..=65).map(|i| tile(8, 32, i)).collect();
        let order: Vec<_> = (0..65).rev().collect();
        let p = place_track(&road, &order, &[], "road", &[]).unwrap();
        assert_ne!(p.library[0].tpage, p.library[64].tpage);
        assert_eq!(p.library[1].tpage, p.library[64].tpage);
        for (t, r) in road.iter().zip(&p.library) {
            assert_eq!(p.vram.cluts[&t.clut], r.clut);
            let c = p.vram.columns.iter().find(|c| tpage_word(c.x, c.y, false) == r.tpage).unwrap();
            assert_eq!(c.pixels[r.v as usize * 64 + r.u as usize / 4], t.pixels[0]);
        }
    }

    #[test]
    fn grouped_pages_keep_original_indices_pixels_and_palettes() {
        let scene = [tile(16, 64, 1), tile(64, 256, 2), tile(25, 100, 3), tile(32, 128, 4)];
        let p = place_track(&[], &[], &scene, "test", &[0, 2, 3]).unwrap();
        assert_eq!(p.rest[0].tpage, p.rest[2].tpage);
        assert_eq!(p.rest[0].tpage, p.rest[3].tpage);
        assert_ne!(p.rest[0].tpage, p.rest[1].tpage);
        for (t, r) in scene.iter().zip(&p.rest) {
            assert_eq!(p.vram.cluts[&t.clut], r.clut);
            let c = p.vram.columns.iter().find(|c| tpage_word(c.x, c.y, false) == r.tpage).unwrap();
            for (y, row) in t.pixels.chunks(t.w as usize).enumerate() {
                let start = (r.v as usize + y) * 64 + r.u as usize / 4;
                assert_eq!(&c.pixels[start..start + row.len()], row);
            }
        }
        assert!(place_track(&[], &[], &scene, "test", &[0, 1]).is_err());
        assert!(place_track(&[], &[], &scene, "test", &[]).is_ok());
    }
}
