//! Shared boot-owned BIOS random stream. PAL executable randy delegates
//! A(2Fh); the supplied EU5502/US1001 firmware returns high15 bits after
//! x=x*41c64e6d+3039. Boot seed timing and original render draw cadence
//! remain unverified; interpolated drawing must not consume this stream.
//!
//! The game keeps the firmware's one word of state itself: the boot seeds it
//! before the first draw, so the stream is the BIOS's, and the race step's
//! call tree has no jump through the BIOS table whose stack nothing can bound.

/// Exact firmware arithmetic for deterministic host replay/local fixtures.
/// A zero seed is valid; constructing an owner never replaces it.
pub fn advance(seed: &mut u32) -> u32 {
    *seed = psx_fx::LcgRng::step(*seed);
    (*seed >> 16) & 0x7fff
}

#[cfg(target_arch = "mips")]
static mut STREAM: u32 = 0;
#[cfg(target_arch = "mips")]
pub fn seed(seed: u32) {
    // SAFETY: single-threaded, and no interrupt handler draws.
    unsafe { STREAM = seed }
}
#[cfg(target_arch = "mips")]
pub fn next() -> u32 {
    // SAFETY: as for seed.
    advance(unsafe { &mut *core::ptr::addr_of_mut!(STREAM) })
}

// Host-only BIOS IO backend uses the same firmware model. It is shared,
// rather than seeded anew by each Race/Particles construction.
#[cfg(not(target_arch = "mips"))]
static MODEL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);
#[cfg(not(target_arch = "mips"))]
pub fn seed(seed: u32) { MODEL.store(seed, core::sync::atomic::Ordering::Relaxed); }
#[cfg(not(target_arch = "mips"))]
pub fn next() -> u32 {
    use core::sync::atomic::Ordering;
    let mut prior = MODEL.load(Ordering::Relaxed);
    loop {
        let mut after = prior;
        let result = advance(&mut after);
        match MODEL.compare_exchange_weak(prior, after, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return result,
            Err(current) => prior = current,
        }
    }
}
