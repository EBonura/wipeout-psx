//! Skip empty groups of ordering-table slots without changing packet order.
use psx_gpu::ot::OrderingTable;
use core::ptr;

pub const LEN: usize = 2048;
const SHIFT: usize = 4;
const GROUP: usize = 1 << SHIFT;

/// One byte per group, read four at a time (a word costs what a byte does).
#[repr(C, align(4))]
struct Active([u8; LEN / GROUP]);

impl Active {
    #[inline(always)]
    fn word(&self, i: usize) -> u32 {
        debug_assert!(i < LEN / GROUP / 4);
        // SAFETY: aligned by the type, and `i` is inside it.
        unsafe { ptr::read((self as *const Active).cast::<u32>().add(i)) }
    }
}

#[repr(C)]
pub struct Order {
    table: OrderingTable<LEN>,
    active: Active,
    /// Whether the table has been cleared once; after that only the slots
    /// the last frame changed are restored.
    primed: bool,
}

/// The chain's end marker (the SDK's OT_END).
const OT_END: u32 = 0x00FF_FFFF;

impl Order {
    pub fn clear<const SPLIT: bool>(&mut self) {
        if !self.primed {
            self.table.clear();
            self.primed = true;
        } else {
            // A cleared slot points at the slot below it. Since the last
            // clear, only slots in groups that received packets changed,
            // plus the last slot of every empty group, which finish()
            // pointed past the group. Restore exactly those.
            let entries = (&mut self.table as *mut OrderingTable<LEN>).cast::<u32>();
            let link = |i: usize| unsafe { entries.add(i - 1) } as u32 & 0x00ff_ffff;
            unsafe {
                let mut flags = 0;
                for group in 0..LEN / GROUP {
                    flags = if group & 3 == 0 { self.active.word(group / 4) } else { flags >> 8 };
                    let first = group * GROUP;
                    let end = first + GROUP - 1;
                    if flags & 0xff != 0 {
                        // Consecutive slots point at consecutive addresses:
                        // each link is the previous one plus a word. The
                        // 2 MiB of RAM sits far below where a 24-bit link
                        // could carry, so the masked base can be added to.
                        let slots = entries.add(first);
                        let base = (slots as u32).wrapping_sub(4) & 0x00ff_ffff;
                        for k in 0..GROUP {
                            ptr::write(slots.add(k), base + 4 * k as u32);
                        }
                        if first == 0 {
                            ptr::write(entries, OT_END);
                        }
                    } else {
                        ptr::write(entries.add(end), link(end));
                    }
                }
            }
        }
        self.table.end_with_draw_done();
        self.active.0.fill(0);
        self.active.0[0] = 1;
    }

    /// Ends the chain without the draw-done node `clear` links: for a list
    /// that is not the last one of its frame (split screen). Call right
    /// after `clear`, before anything is inserted at slot 0.
    pub fn open_end(&mut self) {
        // SAFETY: slot 0 of the table, which `clear` just linked to the
        // node; the next `clear` restores it (group 0 is always active).
        unsafe { ptr::write((&mut self.table as *mut OrderingTable<LEN>).cast::<u32>(), OT_END) };
    }

    #[inline(always)]
    pub unsafe fn insert_unchecked(&mut self, z: usize, packet: *mut u32, words: u8) {
        unsafe { *self.active.0.get_unchecked_mut(z >> SHIFT) = 1; }
        // SAFETY: the caller's contract is `add_raw_unchecked`'s; the table is only ever
        // linked through this wrapper, so resuming the frame never double-clears it.
        unsafe { self.table.resume_frame().add_raw_unchecked(z, packet, words); }
    }

    pub fn finish(&mut self) {
        // The pinned SDK's repr(C) OrderingTable is [u32; LEN]. A completely
        // empty group can jump from its highest slot to the preceding active
        // group's highest slot. No packet can enter an empty group's middle.
        let entries = (&mut self.table as *mut OrderingTable<LEN>).cast::<u32>();
        unsafe {
            // Group 0 is always active, so it sets `previous` before any use.
            let mut previous = OT_END;
            let mut flags = 0;
            for group in 0..LEN / GROUP {
                flags = if group & 3 == 0 { self.active.word(group / 4) } else { flags >> 8 };
                let end = entries.add((group + 1) * GROUP - 1);
                if flags & 0xff == 0 {
                    ptr::write(end, previous);
                } else {
                    previous = end as u32 & 0x00ff_ffff;
                }
            }
        }
    }

    pub fn head(&self) -> *const u32 {
        unsafe { (&self.table as *const OrderingTable<LEN>).cast::<u32>().add(LEN - 1) }
    }
}
