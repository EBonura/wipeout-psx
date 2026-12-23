//! Tracks come off the disc: the build packs each cooked track into
//! WORLD.PAK as the chunk numbered after its folder, and a race loads the
//! one it needs into the track buffer.

use core::ptr::{addr_of, addr_of_mut};

use psx_pack::cd::{SECTOR_WORDS, WORLD_PACK_DEFAULT_LBA};
use psx_pack::SECTOR_BYTES;

const TRACK_WORDS: usize = crate::sizes::TRACK_BYTES_MAX / 4;

static mut SCRATCH: [u32; SECTOR_WORDS] = [0; SECTOR_WORDS];
static mut TRACK_BUF: [u32; TRACK_WORDS] = [0; TRACK_WORDS];

/// One WORLD.PAK chunk as the pack's table lists it: its id, its first sector from the pack's
/// start and its exact length. The table is read once at boot ([`init`]), so a load is one read of
/// the chunk's own sectors through the scene core: no header sector is read again per load.
#[derive(Clone, Copy)]
struct Chunk {
    id: u16,
    sector: u16,
    bytes: u32,
}

/// Chunks the table may hold (125 on the shipping disc).
const MAX_CHUNKS: usize = 192;
static mut CHUNKS: [Chunk; MAX_CHUNKS] = [Chunk { id: 0, sector: 0, bytes: 0 }; MAX_CHUNKS];
static mut CHUNK_COUNT: usize = 0;

/// `sectors` whole sectors from member-relative `lba` into `dst`, through the scene core (its read
/// ends on an acknowledged Pause; the core proves the stop before its next command). A disc that does
/// not read is tried until it does, and boot_loading.rs says so on the picture. Every load is behind
/// a loading screen or a page that stands still, never during a race.
///
/// # Safety
/// `dst` must hold `sectors * 2048` writable, word-aligned bytes.
unsafe fn read(lba: u32, sectors: u32, dst: *mut u32) {
    // SAFETY: as the caller vouches.
    unsafe { psx_core::link::read_steady(lba, sectors, dst, None) }
}

/// Reads WORLD.PAK's chunk table into RAM. At boot, before the first load, while the track buffer
/// holds nothing (it takes the header sectors on their way).
pub fn init() {
    // SAFETY: single-threaded boot; the track buffer is idle until the menus load into it.
    unsafe {
        let buf = &mut *addr_of_mut!(TRACK_BUF);
        let bytes = |buf: &[u32]| core::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 4);
        // Two sectors hold the shipping table (28 + 125 * 24 bytes); a longer one is read again whole.
        let mut have = 2u32;
        read(WORLD_PACK_DEFAULT_LBA, have, buf.as_mut_ptr());
        let Some(header) = psx_pack::parse_header(bytes(buf)) else { panic!("WORLD.PAK has no pack header") };
        if header.header_sectors > have {
            have = header.header_sectors;
            if have as usize * SECTOR_WORDS > TRACK_WORDS {
                panic!("WORLD.PAK's chunk table does not fit");
            }
            read(WORLD_PACK_DEFAULT_LBA, have, buf.as_mut_ptr());
        }
        let count = header.chunk_count as usize;
        if count > MAX_CHUNKS {
            panic!("WORLD.PAK lists more chunks than loader::MAX_CHUNKS");
        }
        let table = &mut *addr_of_mut!(CHUNKS);
        for (index, slot) in table.iter_mut().enumerate().take(count) {
            let Some(entry) = psx_pack::parse_entry(bytes(buf), index) else { panic!("WORLD.PAK's chunk table is cut short") };
            if entry.chunk_id > u16::MAX as u32 || entry.sector_offset > u16::MAX as u32 {
                panic!("a WORLD.PAK chunk id or sector is past 16 bits");
            }
            *slot = Chunk { id: entry.chunk_id as u16, sector: entry.sector_offset as u16, bytes: entry.byte_size };
        }
        *addr_of_mut!(CHUNK_COUNT) = count;
    }
}

fn chunk(id: u32) -> Option<Chunk> {
    // SAFETY: single-threaded; written once by `init`.
    let table = unsafe { &(&*addr_of!(CHUNKS))[..*addr_of!(CHUNK_COUNT)] };
    table.iter().copied().find(|c| u32::from(c.id) == id)
}

/// Loads WORLD.PAK chunk `id` (a track folder's number, or the menus')
/// into the track buffer and returns its bytes. Anything borrowed from an
/// earlier load must be gone by now.
pub fn load(id: u32) -> Option<&'static [u8]> {
    // SAFETY: single-threaded; the caller drops every borrow of the buffer
    // before loading into it again (see above).
    unsafe { load_into(id, &mut *addr_of_mut!(TRACK_BUF)) }
}

/// Loads chunk `id` into the renderer's retained storage (menu images, a
/// track's pixels, the sound bank).
pub fn load_staged(id: u32) -> Option<&'static [u8]> {
    // SAFETY: the caller has released the retained storage
    // (Screen::release_retained) and prepares the frames again before a
    // track is drawn.
    unsafe { load_into(id, crate::render::staging()) }
}

/// One data sector by LBA, for the ISO directory lookup at boot (the song
/// files' places).
pub fn read_sector(lba: u32) -> &'static [u8; psx_io::iso::BYTES] {
    // SAFETY: single-threaded; the caller is done with the previous sector
    // before reading the next. One sector into a sector's words.
    unsafe {
        let sector = &mut *addr_of_mut!(SCRATCH);
        read(lba, 1, sector.as_mut_ptr());
        psx_io::iso::as_bytes(sector)
    }
}

/// Loads chunk `id` into the retained storage from word `at` on.
pub fn load_staged_at(id: u32, at: usize) -> Option<&'static [u8]> {
    // SAFETY: as for load_staged.
    unsafe { load_into(id, &mut crate::render::staging()[at..]) }
}

/// Loads chunk `id` into `dst` (a code region) and returns its length in bytes.
pub fn load_into_slice(id: u32, dst: &mut [u32]) -> Option<usize> {
    // SAFETY: the borrow ends before this returns.
    unsafe { load_into(id, &mut *(dst as *mut [u32])).map(<[u8]>::len) }
}

unsafe fn load_into(id: u32, buf: &'static mut [u32]) -> Option<&'static [u8]> {
    let chunk = chunk(id)?;
    let bytes = chunk.bytes as usize;
    if bytes > buf.len() * 4 {
        return None;
    }
    // The drive cannot read data while it plays music.
    crate::music::stop_for_load();
    let lba = WORLD_PACK_DEFAULT_LBA + u32::from(chunk.sector);
    let sectors = bytes.div_ceil(SECTOR_BYTES) as u32;
    // SAFETY: every write stays inside `buf`: whole sectors straight into it while they fit, and a
    // last part-sector that would run past its end through the scratch sector, then copied.
    unsafe {
        if sectors as usize * SECTOR_WORDS <= buf.len() {
            read(lba, sectors, buf.as_mut_ptr())
        } else {
            let whole = sectors - 1;
            let scratch = &mut *addr_of_mut!(SCRATCH);
            if whole > 0 {
                read(lba, whole, buf.as_mut_ptr());
            }
            read(lba + whole, 1, scratch.as_mut_ptr());
            let at = whole as usize * SECTOR_WORDS;
            let rest = bytes.div_ceil(4) - at;
            buf[at..at + rest].copy_from_slice(&scratch[..rest]);
        }
    }
    crate::music::resume();
    // SAFETY: the reads above filled these bytes.
    Some(unsafe { core::slice::from_raw_parts(buf.as_ptr() as *const u8, bytes) })
}

/// `load(id)` for a chunk the cooker made in two textures' versions (the
/// texture pack's and the disc's own): the copy TEXTURES picks, or the
/// base copy when the disc has only one (a build without the pack).
pub fn textured<T>(id: u32, load: impl Fn(u32) -> Option<T>) -> Option<T> {
    if crate::progress::original_textures() {
        if let Some(chunk) = load(id + wo_format::ORIGINAL_TEXTURES) {
            return Some(chunk);
        }
    }
    load(id)
}
