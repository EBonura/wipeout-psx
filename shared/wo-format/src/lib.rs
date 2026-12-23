//! Cooked track layout, written by `host/wo-cook` and read in place by the
//! PS1 guest.
//!
//! Everything is little-endian and 4-byte aligned, so the guest casts the
//! blob's tables straight to these structs with no parsing or byte swapping.
//! The disc stores the same data big-endian with pointers and padding meant
//! for the original engine; the cooker drops what the guest never reads.
//!
//! One `.wot` file per track:
//!
//! ```text
//! Header
//! Section[section_count]   world-space centre, links, face and vertex ranges
//! Vertex[vertex_count]     i16 offsets from the owning section's origin
//! Face[face_count]         corner indices local to the section's vertices
//! Tile[tile_count]         library tile -> texture slots for each LOD
//! Slot[slot_count]         where a 32x32 texture sits in VRAM
//! Object[object_count]     scenery grouped by chunk, then the sky's parts
//! Chunk[chunk_count]       culling groups of sections and nearby objects
//! Vertex[object_vertex_count]  i16 offsets from each object's origin
//! u32[head_count]          polygon headers, see [`head`]
//! u32[word_count]          polygon packet templates
//! Sprite[sprite_count]     billboards
//! VramBlock...             rectangles to upload at load time
//! ```
#![no_std]

pub mod ui;

use core::mem::size_of;

pub const TRACK_MAGIC: [u8; 4] = *b"WOT1";
pub const TRACK_VERSION: u16 = 12;

/// Most vertices one object part may have: the guest projects them all
/// into the 1 KiB scratchpad (4 bytes of screen position and 2 of depth
/// each) next to the pass's stack. The cooker splits larger objects.
pub const MAX_POINTS: usize = 110;

/// Most vertices one track section may have (the track pass keeps its
/// subdivision grid in the scratchpad too).
pub const MAX_SECTION_POINTS: usize = 16;

/// No junction on a [`Section`].
pub const NO_SECTION: u16 = 0xFFFF;

/// Section flags, as the original track data defines them.
pub mod section_flags {
    pub const JUMP: u16 = 1;
    pub const JUNCTION_END: u16 = 8;
    pub const JUNCTION_START: u16 = 16;
    pub const JUNCTION: u16 = 32;
}

/// Face flags, as the original track data defines them.
pub mod face_flags {
    pub const TRACK_BASE: u8 = 1 << 0;
    pub const PICKUP_LEFT: u8 = 1 << 1;
    pub const FLIP_TEXTURE: u8 = 1 << 2;
    pub const PICKUP_RIGHT: u8 = 1 << 3;
    pub const START_GRID: u8 = 1 << 4;
    pub const BOOST: u8 = 1 << 5;
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Header {
    pub magic: [u8; 4],
    pub version: u16,
    pub section_count: u16,
    pub vertex_count: u16,
    pub face_count: u16,
    pub tile_count: u16,
    pub slot_count: u16,
    pub sections_off: u32,
    pub vertices_off: u32,
    pub faces_off: u32,
    pub tiles_off: u32,
    pub slots_off: u32,
    pub vram_off: u32,
    pub vram_count: u32,
    pub total_len: u32,
    pub object_count: u16,
    pub object_vertex_count: u16,
    pub objects_off: u32,
    pub object_vertices_off: u32,
    pub heads_off: u32,
    pub head_count: u32,
    /// The sky is drawn around the camera, raised by this much.
    pub sky_y: i32,
    pub chunks_off: u32,
    pub chunk_count: u32,
    /// Objects from this index on are the sky.
    pub sky_first: u32,
    pub words_off: u32,
    pub word_count: u32,
    pub sprites_off: u32,
    pub sprite_count: u32,
    /// Race settings of the circuit this folder belongs to, from the
    /// original game: the start line's section number, the speed margin
    /// remote ships get when behind, and the start's spacing.
    pub start_line: u16,
    pub behind_speed: u16,
    pub spread_base: u16,
    pub spread_factor: u16,
    /// Faces with a weapon pickup ([`Face::pickup`] counts up to this).
    pub pickup_count: u16,
    /// Entries in the billboard texel span table ([`Sprite::spans`]), which
    /// follows the sprites table (padded to four bytes).
    pub span_count: u16,
    /// The start gantries (scenery objects named "start"): object indices,
    /// `u16::MAX` where there are fewer than four. Their first three polygons
    /// are the lights the countdown colours (EFFECTS.C `ColourStartBoom`).
    pub booms: [u16; 4],
    /// The crowd stands (objects named "lost"), as `[i32; 3]` positions: the
    /// crowd loops play from the nearest two (SOUND.C `AdjustCrowdSound`).
    pub crowd_off: u32,
    pub crowd_count: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Section {
    /// World-space centre, for culling and the race logic. Every vertex of
    /// the section is stored relative to [`section_origin`] of it, so the
    /// GTE only ever sees 16-bit inputs.
    pub center: [i32; 3],
    pub next: u16,
    pub prev: u16,
    /// Section index of the other branch, or [`NO_SECTION`].
    pub junction: u16,
    pub flags: u16,
    pub face_start: u16,
    pub face_count: u16,
    pub vertex_start: u16,
    pub vertex_count: u16,
    /// Largest vertex distance from `center`, for culling.
    pub radius: u16,
    /// Race-progress number: consecutive along the main path, with a
    /// junction's branch numbered on from where it leaves it.
    pub num: u16,
}

/// Where a section's vertices are measured from: its centre rounded to a
/// multiple of 4096 world units. A rotation applied to a multiple of 4096
/// has no fractional Q12 part, so the renderer can give every section a
/// translation that projects a vertex shared by two sections to the same
/// screen point (no cracks between sections).
pub const fn section_origin(center: [i32; 3]) -> [i32; 3] {
    [
        (center[0] + 2048) >> 12 << 12,
        (center[1] + 2048) >> 12 << 12,
        (center[2] + 2048) >> 12 << 12,
    ]
}

/// A vertex relative to its section's origin, laid out as GTE VXY/VZ.
/// Word-aligned, so each half loads with one `lw` rather than an
/// unaligned `lwl`/`lwr` pair (two uncached RAM reads on the R3000).
#[repr(C, align(4))]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vertex {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub _pad: i16,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Face {
    /// Corners in texture order: (0,0), (1,0), (0,1), (1,1). That is the
    /// GPU's quad order. The cooker has applied the flip-texture flag to
    /// the order, which mirrors the screen winding of flipped faces; the
    /// flag stays set so back-face culling can account for it. Indices
    /// are local to the section's vertex range.
    pub corners: [u8; 4],
    /// Library tile ([`Tile`]) index.
    pub tile: u8,
    pub flags: u8,
    /// Index among the track's pickup faces, or [`NO_PICKUP`]; the guest
    /// colours pickups by their state instead of `color`.
    pub pickup: u16,
    /// GP0 colour word (`r | g << 8 | b << 16`), 0x80 is neutral.
    pub color: u32,
    /// Surface normal, 4.12 fixed point.
    pub normal: [i16; 3],
    pub _pad2: i16,
}

/// [`Face::pickup`] of an ordinary face.
pub const NO_PICKUP: u16 = 0xFFFF;

/// A library tile's textures at each level of detail. The near level
/// splits the face into 4x4 cells, the middle level into 2x2 and the far
/// level draws it whole; each cell samples one 32x32 [`Slot`].
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Tile {
    pub near: [u16; 16],
    pub med: [u16; 4],
    pub far: u16,
    pub _pad: u16,
}

/// A 32x32 texture in VRAM, ready for a textured polygon packet.
#[repr(C, align(4))]
#[derive(Copy, Clone, Debug)]
pub struct Slot {
    /// CLUT word (upper half of the first UV word).
    pub clut: u16,
    /// Texture page word (upper half of the second UV word).
    pub tpage: u16,
    /// Texel origin inside the page.
    pub u: u8,
    pub v: u8,
    pub _pad: u16,
}

/// A part of an object. `origin` is the part's centre, which its culling
/// sphere is around. A track's scenery and sky parts store their vertices
/// relative to [`section_origin`] of it (as sections do, so shared corners
/// place exactly); a model's parts relative to `origin` itself.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Object {
    pub origin: [i32; 3],
    pub vertex_start: u16,
    pub vertex_count: u16,
    /// Its polygons: `prim_count` headers from `head_start`, and their
    /// templates, back to back, from word `word_start`.
    pub head_start: u32,
    pub word_start: u32,
    /// Largest vertex distance from `origin`, for culling.
    pub radius: u16,
    pub prim_count: u16,
    pub sprite_start: u16,
    pub sprite_count: u16,
}

/// Set in [`Chunk::object_radius`] when the chunk's scenery parts keep their
/// vertices around their own centres' grid points (the chunk spans too far
/// for one): the guest places those parts one by one. Otherwise every part
/// of the chunk is stored around `center`, itself a grid point.
pub const CHUNK_OWN_ANCHORS: u32 = 1 << 31;

/// Consecutive sections, and the objects nearest them, culled together
/// before any of them is tested on its own.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Chunk {
    pub center: [i32; 3],
    /// Spheres around `center` holding every section, and every object.
    pub section_radius: u32,
    pub object_radius: u32,
    pub section_start: u16,
    pub section_count: u16,
    pub object_start: u16,
    pub object_count: u16,
}

/// The distant ships' reduced model: the largest polygons that together
/// cover a share of the hull's surface, in their original order. Shared by
/// the cooker, which sizes the guest's buffers from it, and the guest,
/// which builds it at the start of a race.
pub mod ship_lod {
    use super::{head, Vertex};

    /// Share of the summed polygon area the reduced model keeps.
    pub const COVER_PERCENT: i32 = 80;
    /// Polygons a ship model may have.
    pub const HEADS_MAX: usize = 128;

    /// Marks in `keep` the polygons of a ship the reduced model keeps.
    pub fn keep(heads: &[u32], verts: &[Vertex], keep: &mut [bool; HEADS_MAX]) {
        assert!(heads.len() <= HEADS_MAX);
        let area = |h: u32| -> i32 {
            let v = |i: u32| {
                let v = verts[head::corner(h, i) as usize];
                [v.x as i32, v.y as i32, v.z as i32]
            };
            let tri = |a: [i32; 3], b: [i32; 3], c: [i32; 3]| {
                let (u, w) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
                (u[1] * w[2] - u[2] * w[1]).abs() + (u[2] * w[0] - u[0] * w[2]).abs() + (u[0] * w[1] - u[1] * w[0]).abs()
            };
            let mut a = tri(v(0), v(1), v(2));
            if h & head::QUAD != 0 {
                a += tri(v(1), v(2), v(3));
            }
            a >> 4
        };
        let mut order = [0u8; HEADS_MAX];
        let mut areas = [0i32; HEADS_MAX];
        let mut total = 0i32;
        for (i, &h) in heads.iter().enumerate() {
            order[i] = i as u8;
            areas[i] = area(h);
            total += areas[i];
        }
        // Largest first (insertion sort; once per race).
        let n = heads.len();
        for i in 1..n {
            let mut j = i;
            while j > 0 && areas[order[j] as usize] > areas[order[j - 1] as usize] {
                order.swap(j, j - 1);
                j -= 1;
            }
        }
        keep.fill(false);
        let mut covered = 0i32;
        for &i in &order[..n] {
            if covered * 100 >= total * COVER_PERCENT {
                break;
            }
            keep[i as usize] = true;
            covered += areas[i as usize];
        }
    }
}

/// One word per polygon: four 7-bit corner indices (local to the object
/// part) and the shape. The polygon's template holds its GP0 packet without
/// the vertex words, which the guest writes from the projected corners;
/// the shape bits give the packet's layout, so no byte of the template
/// has to be read to skip a rejected polygon.
pub mod head {
    pub const CORNER_BITS: u32 = 7;
    pub const CORNER_MASK: u32 = (1 << CORNER_BITS) - 1;
    /// Colour per vertex (GP0 bit 0x10).
    pub const GOURAUD: u32 = 1 << 28;
    /// Textured (GP0 bit 0x04): a UV word per vertex.
    pub const TEXTURED: u32 = 1 << 29;
    /// Four corners (GP0 bit 0x08).
    pub const QUAD: u32 = 1 << 30;
    /// Drawn only when facing the camera.
    pub const SINGLE_SIDED: u32 = 1 << 31;

    pub const fn corner(head: u32, i: u32) -> u32 {
        head >> (i * CORNER_BITS) & CORNER_MASK
    }

    pub const fn pack(corners: [u8; 4], gouraud: bool, textured: bool, quad: bool, single_sided: bool) -> u32 {
        (corners[0] as u32)
            | (corners[1] as u32) << CORNER_BITS
            | (corners[2] as u32) << (2 * CORNER_BITS)
            | (corners[3] as u32) << (3 * CORNER_BITS)
            | if gouraud { GOURAUD } else { 0 }
            | if textured { TEXTURED } else { 0 }
            | if quad { QUAD } else { 0 }
            | if single_sided { SINGLE_SIDED } else { 0 }
    }

    /// Words in the whole GP0 packet.
    pub const fn packet_words(head: u32) -> usize {
        // n (2 + t) and 1 + n (1 + t) with shifts and masks: the guest's polygon loop runs
        // this for every polygon it skips, and the R3000's multiplier stalls MFLO.
        let n = 3 + (head >> 30 & 1) as usize;
        let uv = n & ((head >> 29 & 1) as usize).wrapping_neg();
        n + uv + if head & GOURAUD != 0 { n } else { 1 }
    }

    /// Words in the template (the packet less its vertex words).
    pub const fn template_words(head: u32) -> usize {
        packet_words(head) - if head & QUAD != 0 { 4 } else { 3 }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The GP0 layouts: a colour word per vertex when Gouraud (else one), a UV word per
        /// vertex when textured, an XY word per vertex.
        #[test]
        fn packet_words_counts_every_layout() {
            for bits in 0..8u32 {
                let head = bits << 28;
                let n = if head & QUAD != 0 { 4 } else { 3 };
                let t = (head & TEXTURED != 0) as usize;
                let want = if head & GOURAUD != 0 { n * (2 + t) } else { 1 + n * (1 + t) };
                assert_eq!(packet_words(head | SINGLE_SIDED | 0x0fff_ffff), want, "{bits:03b}");
                assert_eq!(packet_words(head), want, "{bits:03b}");
            }
        }
    }
}

/// Texel rows per entry of a billboard's opaque spans ([`Sprite::spans`]):
/// four keep the table small enough that no track file grows a sector.
pub const SPAN_BAND: usize = 4;

/// A flagged span index has a crop table immediately before its bands.
pub const TRIM_FLAG: u16 = 0x8000;
pub const TRIM_FIRST: usize = 32;
pub const TRIM_END: usize = 256;
pub const TRIM_ROWS: usize = 2 * (TRIM_END - TRIM_FIRST);

/// A billboard at vertex `corner`, drawn as a textured quad scaled by depth.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Sprite {
    pub corner: u8,
    /// 0: the point is the bottom edge's centre (BSPR); 1: the top's (TSPR).
    pub anchor_top: u8,
    /// Half width and height in world units.
    pub half_w: u16,
    pub h: u16,
    /// Low 15 bits give one more than the first entry of its texture's opaque spans in the
    /// track's span table: per band of [`SPAN_BAND`] texel rows, the first
    /// and last column holding an opaque texel (first > last for none),
    /// relative to the texture's top left; 0 for none. Lets a billboard too near to draw whole skip
    /// the part it would draw when that part's texels are all transparent.
    /// With TRIM_FLAG, the preceding TRIM_ROWS entries store pairs of
    /// [left, right] cuts in pixels then texels, indexed by half width.
    pub spans: u16,
    /// The GP0 2Ch colour word, then four UV words (CLUT in the first,
    /// texture page in the second).
    pub words: [u32; 5],
    /// Smaller copies of the texture for when the billboard is drawn
    /// smaller than its texels: level 1 (half size, rounded up) and level 2
    /// (quarter size), each its top-left UV in the low 16 bits and its
    /// texture page in the high; 0 for none. Same CLUT as the full size.
    pub mips: [u32; 2],
}

/// Header of a VRAM rectangle; `w * h` halfwords follow, padded to 4 bytes.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct VramBlock {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

const _: () = {
    assert!(size_of::<Header>() == 128);
    assert!(size_of::<Chunk>() == 28);
    assert!(size_of::<Object>() == 32);
    assert!(size_of::<Sprite>() == 36);
    assert!(size_of::<Section>() == 32);
    assert!(size_of::<Vertex>() == 8);
    assert!(size_of::<Face>() == 20);
    assert!(size_of::<Tile>() == 44);
    assert!(size_of::<Slot>() == 8);
    assert!(size_of::<VramBlock>() == 8);
};

/// Packs a texture page word: 4bpp or 8bpp page at halfword `x`, line `y`.
pub const fn tpage_word(x: u16, y: u16, bpp8: bool) -> u16 {
    ((x / 64) & 0xF) | (((y / 256) & 1) << 4) | ((bpp8 as u16) << 7)
}

/// Packs a CLUT word for a palette at halfword `x` (multiple of 16), line `y`.
pub const fn clut_word(x: u16, y: u16) -> u16 {
    (y << 6) | (x / 16)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Short,
    Magic,
    Version,
    Misaligned,
    Range,
}

/// A cooked track borrowed in place.
pub struct Track<'a> {
    pub header: &'a Header,
    pub sections: &'a [Section],
    pub vertices: &'a [Vertex],
    pub faces: &'a [Face],
    pub tiles: &'a [Tile],
    pub slots: &'a [Slot],
    /// Scenery, then the sky from `header.sky_first`.
    pub objects: &'a [Object],
    pub object_vertices: &'a [Vertex],
    pub prim_heads: &'a [u32],
    pub prim_words: &'a [u32],
    pub sprites: &'a [Sprite],
    /// Billboard texel spans ([`Sprite::spans`]).
    pub spans: &'a [[u8; 2]],
    pub chunks: &'a [Chunk],
    /// The crowd stands' positions.
    pub crowd: &'a [[i32; 3]],
    bytes: &'a [u8],
}

impl<'a> Track<'a> {
    /// Checks the header and every table range, then borrows the tables.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < size_of::<Header>() {
            return Err(Error::Short);
        }
        if bytes.as_ptr() as usize % 4 != 0 {
            return Err(Error::Misaligned);
        }
        // SAFETY: length and alignment checked; Header is plain data.
        let header = unsafe { &*(bytes.as_ptr() as *const Header) };
        if header.magic != TRACK_MAGIC {
            return Err(Error::Magic);
        }
        if header.version != TRACK_VERSION {
            return Err(Error::Version);
        }
        if header.total_len as usize != bytes.len() {
            return Err(Error::Short);
        }
        Ok(Self {
            header,
            sections: table(bytes, header.sections_off, header.section_count as usize)?,
            vertices: table(bytes, header.vertices_off, header.vertex_count as usize)?,
            faces: table(bytes, header.faces_off, header.face_count as usize)?,
            tiles: table(bytes, header.tiles_off, header.tile_count as usize)?,
            slots: table(bytes, header.slots_off, header.slot_count as usize)?,
            objects: table(bytes, header.objects_off, header.object_count as usize)?,
            object_vertices: table(bytes, header.object_vertices_off, header.object_vertex_count as usize)?,
            prim_heads: table(bytes, header.heads_off, header.head_count as usize)?,
            prim_words: table(bytes, header.words_off, header.word_count as usize)?,
            sprites: table(bytes, header.sprites_off, header.sprite_count as usize)?,
            spans: table(bytes, header.sprites_off + (header.sprite_count as usize * size_of::<Sprite>()) as u32, header.span_count as usize)?,
            chunks: table(bytes, header.chunks_off, header.chunk_count as usize)?,
            crowd: table(bytes, header.crowd_off, header.crowd_count as usize)?,
            bytes,
        })
    }

    /// Scenery objects, without the sky.
    pub fn scenery(&self) -> &'a [Object] {
        &self.objects[..(self.header.sky_first as usize).min(self.objects.len())]
    }

    /// The sky's parts.
    pub fn sky(&self) -> &'a [Object] {
        &self.objects[(self.header.sky_first as usize).min(self.objects.len())..]
    }

    /// The scenery and sky objects' tables.
    pub fn bank(&self) -> Bank<'a> {
        Bank {
            objects: self.objects,
            vertices: self.object_vertices,
            heads: self.prim_heads,
            words: self.prim_words,
            sprites: self.sprites,
            spans: self.spans,
        }
    }

    /// The VRAM rectangles to upload, each with its halfwords.
    pub fn vram_blocks(&self) -> VramBlocks<'a> {
        VramBlocks {
            bytes: self.bytes,
            at: self.header.vram_off as usize,
            left: self.header.vram_count,
        }
    }
}

fn table<T>(bytes: &[u8], offset: u32, count: usize) -> Result<&[T], Error> {
    let start = offset as usize;
    let end = start + count * size_of::<T>();
    if start % 4 != 0 {
        return Err(Error::Misaligned);
    }
    if end > bytes.len() {
        return Err(Error::Range);
    }
    // SAFETY: range and alignment checked; T is plain data.
    Ok(unsafe { core::slice::from_raw_parts(bytes.as_ptr().add(start) as *const T, count) })
}

pub struct VramBlocks<'a> {
    bytes: &'a [u8],
    at: usize,
    left: u32,
}

/// WORLD.PAK chunk id of a track folder's texture pixels: this plus the
/// folder number. The track's own chunk (the folder number) holds the
/// resident tables with an empty VRAM table.
pub const PIXELS_CHUNK_BASE: u32 = 32;
/// WORLD.PAK chunk id of a track folder's polygon templates: this plus the
/// folder number. The resident track's `words` table is empty.
pub const TEMPLATES_CHUNK_BASE: u32 = 64;
/// WORLD.PAK chunk id of the common data's pixels, uploaded at boot.
pub const COMMON_PIXELS_CHUNK: u32 = 102;
/// Original pilot loss/win images, two chunks per pilot. Only one is live.
pub const RESULT_PORTRAIT_CHUNK_BASE: u32 = 128;
pub const RESULT_PORTRAIT_X: u16 = 960;
pub const RESULT_PORTRAIT_Y: u16 = 256;
pub const RESULT_PORTRAIT_CLUT_Y: u16 = 510;
/// WORLD.PAK chunk id of a track folder's loading screen, shown while the
/// track loads: this plus the folder number. A full-screen 16bpp image
/// ([`IMAGE_W`] x [`IMAGE_H`] pixels).
pub const LOADING_CHUNK_BASE: u32 = 104;

/// A pixels chunk: a little-endian block count, then the VRAM blocks as a
/// track stores them.
pub fn pixel_blocks(bytes: &[u8]) -> Result<VramBlocks<'_>, Error> {
    if bytes.len() < 4 || bytes.as_ptr() as usize % 4 != 0 {
        return Err(Error::Short);
    }
    let left = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    Ok(VramBlocks { bytes, at: 4, left })
}

impl<'a> Iterator for VramBlocks<'a> {
    /// The rectangle and its pixels as little-endian halfword bytes.
    type Item = (VramBlock, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let head: &[VramBlock] = table(self.bytes, self.at as u32, 1).ok()?;
        let block = head[0];
        let start = self.at + size_of::<VramBlock>();
        let len = block.w as usize * block.h as usize * 2;
        let pixels = self.bytes.get(start..start + len)?;
        self.at = start + ((len + 3) & !3);
        Some((block, pixels))
    }
}

/// Object tables: parts, their vertices, polygon headers and templates,
/// and sprites. A track's scenery and the common models both use one.
#[derive(Copy, Clone)]
pub struct Bank<'a> {
    pub objects: &'a [Object],
    pub vertices: &'a [Vertex],
    pub heads: &'a [u32],
    pub words: &'a [u32],
    pub sprites: &'a [Sprite],
    /// Billboard texel spans ([`Sprite::spans`]); empty outside a track.
    pub spans: &'a [[u8; 2]],
}

impl<'a> Bank<'a> {
    pub fn vertices_of(&self, object: &Object) -> &'a [Vertex] {
        let start = object.vertex_start as usize;
        &self.vertices[start..start + object.vertex_count as usize]
    }

    /// The part's polygon headers.
    pub fn heads_of(&self, object: &Object) -> &'a [u32] {
        let start = object.head_start as usize;
        &self.heads[start..start + object.prim_count as usize]
    }

    /// The part's sprites.
    pub fn sprites_of(&self, object: &Object) -> &'a [Sprite] {
        let start = object.sprite_start as usize;
        &self.sprites[start..start + object.sprite_count as usize]
    }
}

pub const COMMON_MAGIC: [u8; 4] = *b"WOC1";
pub const COMMON_VERSION: u16 = 1;

/// `common.woc`: what every race uses whatever the track, uploaded once
/// into VRAM the tracks never touch.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct CommonHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub model_count: u16,
    pub object_count: u16,
    pub vertex_count: u16,
    pub texture_count: u16,
    pub _pad: u16,
    pub models_off: u32,
    pub objects_off: u32,
    pub vertices_off: u32,
    pub heads_off: u32,
    pub head_count: u32,
    pub words_off: u32,
    pub word_count: u32,
    pub sprites_off: u32,
    pub sprite_count: u32,
    pub textures_off: u32,
    pub vram_off: u32,
    pub vram_count: u32,
    pub total_len: u32,
}

/// A model's parts in the common bank.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Model {
    pub first_part: u16,
    pub part_count: u16,
    /// Ship exhaust plume tips (vertex indices in its first part), or
    /// [`NO_PLUME`].
    pub plume: [u8; 3],
    pub _pad: u8,
}

pub const NO_PLUME: u8 = 0xFF;

/// A texture placed in VRAM.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Texture {
    pub clut: u16,
    pub tpage: u16,
    pub u: u8,
    pub v: u8,
    /// Size in texels, minus one.
    pub w: u8,
    pub h: u8,
}

/// Model indices in the common bank.
pub mod model {
    /// Eight ships in `ALLSH.PRM` order.
    pub const SHIPS: usize = 0;
    /// Their collision hulls (`ALCOL.PRM`), four vertices each.
    pub const COLLISION: usize = 8;
    pub const RESCUE: usize = 16;
    pub const ROCKET: usize = 17;
    pub const MINE: usize = 18;
    pub const MISSILE: usize = 19;
    pub const SHIELD: usize = 20;
    pub const EBOLT: usize = 21;
    pub const COUNT: usize = 22;
}

/// Texture indices in the common bank.
pub mod texture {
    /// Ship shadows, one per team.
    pub const SHADOWS: usize = 0;
    pub const SPEEDO: usize = 4;
    pub const TARGET: usize = 5;
    /// Weapon icons (`WICONS.CMP`), 9.
    pub const ICONS: usize = 6;
    /// Particles (`EFFECTS.CMP`), 6.
    pub const EFFECTS: usize = 15;
    /// The UI font sheets (`DRFONTS.CMP`), 10.
    pub const FONTS: usize = 21;
    /// The race's CONTINUE prompt (`RACEBUTT.CMP` entry 0, the pad's).
    pub const CONTINUE: usize = 31;
    /// Prompts the race's own pages share with the menus (`BUTTONS.CMP`
    /// entries 0, 2, 15 and 16): X SELECT, BACK, and the left and right
    /// arrows.
    pub const SELECT: usize = 32;
    pub const BACK: usize = 33;
    pub const ARROW_LEFT: usize = 34;
    pub const ARROW_RIGHT: usize = 35;
    pub const COUNT: usize = 36;
}

const _: () = {
    assert!(size_of::<CommonHeader>() == 68);
    assert!(size_of::<Model>() == 8);
    assert!(size_of::<Texture>() == 8);
};

pub struct Common<'a> {
    pub header: &'a CommonHeader,
    pub models: &'a [Model],
    pub bank: Bank<'a>,
    pub textures: &'a [Texture],
    bytes: &'a [u8],
}

impl<'a> Common<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < size_of::<CommonHeader>() {
            return Err(Error::Short);
        }
        if bytes.as_ptr() as usize % 4 != 0 {
            return Err(Error::Misaligned);
        }
        // SAFETY: length and alignment checked; the header is plain data.
        let h = unsafe { &*(bytes.as_ptr() as *const CommonHeader) };
        if h.magic != COMMON_MAGIC {
            return Err(Error::Magic);
        }
        if h.version != COMMON_VERSION {
            return Err(Error::Version);
        }
        if h.total_len as usize != bytes.len() || h.model_count as usize != model::COUNT || h.texture_count as usize != texture::COUNT {
            return Err(Error::Short);
        }
        Ok(Self {
            header: h,
            models: table(bytes, h.models_off, h.model_count as usize)?,
            bank: Bank {
                objects: table(bytes, h.objects_off, h.object_count as usize)?,
                vertices: table(bytes, h.vertices_off, h.vertex_count as usize)?,
                heads: table(bytes, h.heads_off, h.head_count as usize)?,
                words: table(bytes, h.words_off, h.word_count as usize)?,
                sprites: table(bytes, h.sprites_off, h.sprite_count as usize)?,
                spans: &[],
            },
            textures: table(bytes, h.textures_off, h.texture_count as usize)?,
            bytes,
        })
    }

    /// A model's parts.
    pub fn parts(&self, index: usize) -> &'a [Object] {
        let m = &self.models[index];
        &self.bank.objects[m.first_part as usize..(m.first_part + m.part_count) as usize]
    }

    pub fn vram_blocks(&self) -> VramBlocks<'a> {
        VramBlocks { bytes: self.bytes, at: self.header.vram_off as usize, left: self.header.vram_count }
    }
}

pub const MENU_MAGIC: [u8; 4] = *b"WOM1";
pub const MENU_VERSION: u16 = 4;

/// `menu.wom` (WORLD.PAK chunk [`MENU_CHUNK`]): full-screen 16bpp images,
/// the circuits' pictures, where the menu art sits in VRAM (uploaded from
/// [`MENU_PIXELS_CHUNK`]) and the light-sourced models' tables, staged in
/// the renderer's retained storage while no race runs. The pictures stay
/// in RAM; the menu uploads the selected one to [`PICTURE_VRAM`] when the
/// selection changes.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct MenuHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub image_count: u16,
    pub picture_count: u16,
    pub texture_count: u16,
    /// Each image: 320x240 halfwords.
    pub images_off: u32,
    pub pictures_off: u32,
    /// [`menu_texture`]: interface art placed in VRAM for the menus.
    pub textures_off: u32,
    pub total_len: u32,
    /// [`LitModel`]s.
    pub lit_off: u32,
    pub lit_count: u32,
}

/// Where a model bank's tables sit in a blob.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct BankHeader {
    pub models_off: u32,
    pub model_count: u32,
    pub objects_off: u32,
    pub object_count: u32,
    pub vertices_off: u32,
    pub vertex_count: u32,
    pub heads_off: u32,
    pub head_count: u32,
    pub words_off: u32,
    pub word_count: u32,
    pub sprites_off: u32,
    pub sprite_count: u32,
}

pub const MENU_CHUNK: u32 = 100;
/// Added to a track's chunk ids (resident, pixels, templates) and to
/// [`MENU_CHUNK`] for the copy cooked with the disc's own textures instead
/// of the texture pack's. The cooker writes them only when a pack was in
/// use; without them the base ids are the only copy.
pub const ORIGINAL_TEXTURES: u32 = 200;
pub const IMAGE_W: usize = 320;
pub const IMAGE_H: usize = 240;

/// A circuit picture: 8bpp, `w` x `h` texels (w even, at most
/// [`PICTURE_MAX`] each way), its pixels and 256-colour CLUT as halfwords
/// at offsets in the menu blob. Drawn 1:1 in page-wide strips of
/// [`PICTURE_STRIP`] texels.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Picture {
    pub w: u16,
    pub h: u16,
    pub pixels_off: u32,
    pub clut_off: u32,
}

pub const PICTURE_MAX: usize = 256;
pub const PICTURE_STRIP: usize = 128;
/// Where the menu uploads the selected picture (two texture-page columns
/// right of the backdrop) and picture `i`'s CLUT at (x, line + i): the GPU
/// keeps an 8bpp CLUT cached until the CLUT address changes, so each
/// picture needs its own.
pub const PICTURE_VRAM: (u16, u16) = (640, 0);
pub const PICTURE_CLUT: (u16, u16) = (0, 480);
pub const PICTURES_MAX: usize = 16;

/// Image indices in the menu blob.
pub mod image {
    pub const TITLE: usize = 0;
    pub const BACKGROUND: usize = 1;
    pub const LOADING: usize = 2;
    pub const COUNT: usize = 3;
}

/// A light-sourced menu model (`CLASS.PRM`, `CHAMP.PRM`): the menus colour
/// its Gouraud corners every frame from its turned normals, as the
/// original's NormalColorCol does with the file's own lights.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct LitModel {
    /// Its [`menu_model`] index.
    pub model: u16,
    pub _pad: u16,
    /// A normal index (u16) per polygon corner, the polygons in their
    /// parts' head order.
    pub corners_off: u32,
    pub corner_count: u32,
    /// Unit normals, Q12, as `[x, y, z, 0]`.
    pub normals_off: u32,
    pub normal_count: u32,
    /// The polygons' colour (every corner has the same), r, g, b, 0.
    pub base: [u8; 4],
    /// The ambient term: the file's point light at half strength.
    pub back: [u8; 4],
    /// The three infinite lights: directions (Q12) and colours.
    pub dirs: [[i16; 4]; 3],
    pub colours: [[u8; 4]; 3],
}

const _: () = assert!(size_of::<LitModel>() == 64);

/// Texture indices in the menu blob's table.
pub mod menu_texture {
    /// The button prompts (`BUTTONS.CMP`), in [`button`] order.
    pub const BUTTONS: usize = 0;
    /// The audio page's balance slider (`SLIDER1.TIM`) and its knob
    /// (`SLIDE1.TIM`).
    pub const SLIDER: usize = BUTTONS + button::COUNT;
    pub const KNOB: usize = SLIDER + 1;
    pub const COUNT: usize = KNOB + 1;

    /// `BUTTONS.CMP` entries: a pad button's icon with its caption.
    pub mod button {
        pub const SELECT: usize = 0;
        pub const START: usize = 1;
        pub const BACK: usize = 2;
        pub const CHANGE_CARD: usize = 3;
        pub const FORMAT_CARD: usize = 4;
        /// The same five for a neGcon.
        pub const NEGCON: usize = 5;
        pub const THRUST: usize = 10;
        pub const FIRE: usize = 11;
        pub const VIEW: usize = 12;
        pub const LEFT_BRAKE: usize = 13;
        pub const RIGHT_BRAKE: usize = 14;
        pub const ARROW_LEFT: usize = 15;
        pub const ARROW_RIGHT: usize = 16;
        pub const DOT: usize = 17;
        pub const CONTINUE: usize = 18;
        pub const COUNT: usize = 20;
    }
}

const _: () = assert!(size_of::<MenuHeader>() == 36);

/// Model indices in the menu blob's bank (`TEAMS.PRM`, `PILOT.PRM`,
/// `CLASS.PRM`, `CHAMP.PRM`, `ALOPT.PRM`, `CDOBJ.PRM`, `PAD1.PRM`, in their
/// files' order, without the light-only objects).
pub mod menu_model {
    pub const TEAMS: usize = 0;
    pub const PILOTS: usize = 4;
    pub const CLASSES: usize = 12;
    pub const RACE_TYPES: usize = 14;
    pub const OPTIONS: usize = 17;
    pub const CD: usize = 22;
    pub const PAD: usize = 23;
    pub const COUNT: usize = 24;
}

pub struct Menu<'a> {
    pub header: &'a MenuHeader,
    /// Circuit pictures, in circuit order: the original's 128x74, or the
    /// texture pack's remaster at that size. See [`Menu::circuit_picture`].
    pub pictures: &'a [Picture],
    /// Interface art in VRAM, in [`menu_texture`] order.
    pub textures: &'a [Texture],
    pub lit: &'a [LitModel],
    bytes: &'a [u8],
}

impl<'a> Menu<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < size_of::<MenuHeader>() || bytes.as_ptr() as usize % 4 != 0 {
            return Err(Error::Short);
        }
        // SAFETY: length and alignment checked; the header is plain data.
        let h = unsafe { &*(bytes.as_ptr() as *const MenuHeader) };
        if h.magic != MENU_MAGIC || h.version != MENU_VERSION {
            return Err(Error::Magic);
        }
        if h.total_len as usize != bytes.len() || h.image_count as usize != image::COUNT {
            return Err(Error::Short);
        }
        let images: &[u16] = table(bytes, h.images_off, image::COUNT * IMAGE_W * IMAGE_H)?;
        let _ = images;
        if h.picture_count as usize > PICTURES_MAX {
            return Err(Error::Range);
        }
        let pictures: &[Picture] = table(bytes, h.pictures_off, h.picture_count as usize)?;
        for p in pictures {
            if p.w as usize > PICTURE_MAX || p.h as usize > PICTURE_MAX || p.w % 2 != 0 {
                return Err(Error::Range);
            }
            let _: &[u16] = table(bytes, p.pixels_off, p.w as usize / 2 * p.h as usize)?;
            let _: &[u16] = table(bytes, p.clut_off, 256)?;
        }
        if h.texture_count as usize != menu_texture::COUNT {
            return Err(Error::Range);
        }
        let textures = table(bytes, h.textures_off, h.texture_count as usize)?;
        let lit: &[LitModel] = table(bytes, h.lit_off, h.lit_count as usize)?;
        for l in lit {
            if l.model as usize >= menu_model::COUNT {
                return Err(Error::Range);
            }
            let _: &[u16] = table(bytes, l.corners_off, l.corner_count as usize)?;
            let _: &[[i16; 4]] = table(bytes, l.normals_off, l.normal_count as usize)?;
        }
        Ok(Self { header: h, pictures, textures, lit, bytes })
    }

    /// A lit model's corner normal indices and normals.
    pub fn lit_tables(&self, l: &LitModel) -> (&'a [u16], &'a [[i16; 4]]) {
        (
            table(self.bytes, l.corners_off, l.corner_count as usize).unwrap_or(&[]),
            table(self.bytes, l.normals_off, l.normal_count as usize).unwrap_or(&[]),
        )
    }

    /// Image `i`'s pixels as little-endian halfword bytes.
    pub fn image(&self, i: usize) -> &'a [u8] {
        let len = IMAGE_W * IMAGE_H * 2;
        let start = self.header.images_off as usize + i * len;
        &self.bytes[start..start + len]
    }

    /// Circuit `i`'s picture and its index in [`Menu::pictures`] (which
    /// picks its CLUT line).
    pub fn circuit_picture(&self, i: usize) -> Option<(usize, &'a Picture)> {
        self.pictures.get(i).map(|p| (i, p))
    }

    /// A picture's pixels and CLUT as little-endian halfword bytes.
    pub fn picture(&self, p: &Picture) -> (&'a [u8], &'a [u8]) {
        let len = p.w as usize * p.h as usize;
        let px = &self.bytes[p.pixels_off as usize..p.pixels_off as usize + len];
        (px, &self.bytes[p.clut_off as usize..p.clut_off as usize + 512])
    }
}

pub const SOUND_MAGIC: [u8; 4] = *b"WOS1";
pub const SOUND_VERSION: u16 = 1;
/// WORLD.PAK chunk holding the sound bank, uploaded to SPU RAM at boot.
pub const SOUND_CHUNK: u32 = 101;

/// `sound.wos`: `WIPEOUT.VB` split into its samples, flags rewritten so
/// one-shots end on a parking block and loops repeat on themselves.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct SoundHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub sound_count: u16,
    pub sounds_off: u32,
    /// SPU ADPCM, uploaded whole; sample offsets are relative to it.
    pub adpcm_off: u32,
    pub adpcm_len: u32,
    pub total_len: u32,
}

const _: () = assert!(size_of::<SoundHeader>() == 24);

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct Sound {
    /// Bytes into the ADPCM.
    pub offset: u32,
    /// 16-byte blocks, not counting a one-shot's parking block.
    pub blocks: u32,
}

/// Sample indices, in `WIPEOUT.VB` order.
pub mod sfx {
    pub const CRUNCH: u8 = 0;
    pub const EBOLT: u8 = 1;
    pub const ENGINE_INTAKE: u8 = 2;
    pub const ENGINE_RUMBLE: u8 = 3;
    pub const ENGINE_THRUST: u8 = 4;
    pub const EXPLOSION_1: u8 = 5;
    pub const EXPLOSION_2: u8 = 6;
    pub const IMPACT: u8 = 7;
    pub const MENU_MOVE: u8 = 8;
    pub const MENU_SELECT: u8 = 9;
    pub const MENU_TRANSITION: u8 = 10;
    pub const MINE_DROP: u8 = 11;
    pub const MISSILE_FIRE: u8 = 12;
    pub const ENGINE_REMOTE: u8 = 13;
    pub const POWERUP: u8 = 14;
    pub const SHIELD: u8 = 15;
    pub const SIREN: u8 = 16;
    pub const TRACTOR: u8 = 17;
    pub const TURBULENCE: u8 = 18;
    pub const CROWD: u8 = 19;
    pub const VOICE_MINES: u8 = 20;
    pub const VOICE_MISSILE: u8 = 21;
    pub const VOICE_ROCKETS: u8 = 22;
    pub const VOICE_REVCON: u8 = 23;
    pub const VOICE_SHOCKWAVE: u8 = 24;
    pub const VOICE_SPECIAL: u8 = 25;
    pub const VOICE_COUNT_3: u8 = 26;
    pub const VOICE_COUNT_2: u8 = 27;
    pub const VOICE_COUNT_1: u8 = 28;
    pub const VOICE_COUNT_GO: u8 = 29;
    pub const COUNT: usize = 30;

    /// Samples that loop (engines, ambience); the rest are one-shots.
    pub const fn loops(s: u8) -> bool {
        matches!(s, ENGINE_INTAKE | ENGINE_RUMBLE | ENGINE_THRUST | ENGINE_REMOTE | SHIELD | SIREN | TRACTOR | TURBULENCE | CROWD)
    }

    /// Voices were recorded at 44.1 kHz, the effects at half that.
    pub const fn rate_hz(s: u8) -> u32 {
        if s >= VOICE_MINES { 44100 } else { 22050 }
    }
}

pub struct SoundBank<'a> {
    pub sounds: &'a [Sound],
    pub adpcm: &'a [u8],
}

impl<'a> SoundBank<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < size_of::<SoundHeader>() || bytes.as_ptr() as usize % 4 != 0 {
            return Err(Error::Short);
        }
        // SAFETY: length and alignment checked; the header is plain data.
        let h = unsafe { &*(bytes.as_ptr() as *const SoundHeader) };
        if h.magic != SOUND_MAGIC || h.version != SOUND_VERSION {
            return Err(Error::Magic);
        }
        if h.total_len as usize != bytes.len() || h.sound_count as usize != sfx::COUNT {
            return Err(Error::Short);
        }
        let adpcm: &[u8] = table(bytes, h.adpcm_off, h.adpcm_len as usize)?;
        Ok(Self { sounds: table(bytes, h.sounds_off, sfx::COUNT)?, adpcm })
    }
}

/// WORLD.PAK chunk of the menus' VRAM rectangles (interface art and the
/// models' textures), in [`pixel_blocks`] form: staged and uploaded once
/// as the menus open, before [`MENU_CHUNK`] takes the staging storage.
pub const MENU_PIXELS_CHUNK: u32 = 103;
/// WORLD.PAK chunk of the menus' 3D models ([`MenuModels`]), loaded into
/// the track buffer while no track is.
pub const MENU_MODELS_CHUNK: u32 = 120;

pub const MENU_MODELS_MAGIC: [u8; 4] = *b"WMM1";
pub const MENU_MODELS_VERSION: u16 = 1;

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct MenuModelsHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub _pad: u16,
    pub bank: BankHeader,
    pub total_len: u32,
}

const _: () = assert!(size_of::<MenuModelsHeader>() == 8 + 48 + 4);

/// The menus' 3D models: each page's turning object ([`menu_model`]).
pub struct MenuModels<'a> {
    pub models: &'a [Model],
    pub bank: Bank<'a>,
}

impl<'a> MenuModels<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < size_of::<MenuModelsHeader>() || bytes.as_ptr() as usize % 4 != 0 {
            return Err(Error::Short);
        }
        // SAFETY: length and alignment checked; the header is plain data.
        let h = unsafe { &*(bytes.as_ptr() as *const MenuModelsHeader) };
        if h.magic != MENU_MODELS_MAGIC || h.version != MENU_MODELS_VERSION {
            return Err(Error::Magic);
        }
        let m = &h.bank;
        if h.total_len as usize != bytes.len() || m.model_count as usize != menu_model::COUNT {
            return Err(Error::Range);
        }
        Ok(Self {
            models: table(bytes, m.models_off, m.model_count as usize)?,
            bank: Bank {
                objects: table(bytes, m.objects_off, m.object_count as usize)?,
                vertices: table(bytes, m.vertices_off, m.vertex_count as usize)?,
                heads: table(bytes, m.heads_off, m.head_count as usize)?,
                words: table(bytes, m.words_off, m.word_count as usize)?,
                sprites: table(bytes, m.sprites_off, m.sprite_count as usize)?,
                spans: &[],
            },
        })
    }

    /// A model's parts.
    pub fn parts(&self, index: usize) -> &'a [Object] {
        let m = &self.models[index];
        &self.bank.objects[m.first_part as usize..(m.first_part + m.part_count) as usize]
    }
}
