#[path = "../../game/src/order.rs"]
mod order;

#[cfg(test)]
mod tests {
    use super::order::{Order, LEN};
    use std::collections::BTreeMap;

    // Follow the actual tag words using a host address translation table.
    // This avoids dereferencing truncated 24-bit DMA addresses on the host.
    fn walk(table: &Order, packets: &[[u32; 2]]) -> (Vec<u32>, usize) {
        let entries = unsafe { std::slice::from_raw_parts(table as *const _ as *const u32, LEN) };
        let mut nodes = BTreeMap::new();
        for word in entries {
            assert!(nodes.insert(word as *const _ as u32 & 0xffffff, (*word, 0)).is_none());
        }
        for packet in packets {
            assert!(nodes.insert(packet.as_ptr() as u32 & 0xffffff, (packet[0], packet[1])).is_none());
        }
        let mut at = table.head() as u32 & 0xffffff;
        let mut output = Vec::new();
        let mut hops = 0;
        while at != 0xffffff {
            assert!(hops < LEN + packets.len(), "cycle in DMA chain");
            let &(tag, value) = nodes.get(&at).expect("invalid DMA link");
            if tag >> 24 != 0 {
                assert_eq!(tag >> 24, 1);
                output.push(value);
            }
            at = tag & 0xffffff;
            hops += 1;
        }
        (output, hops)
    }

    /// Every slot links to the one below it; slot 0 ends the chain. The
    /// partial clear after the first frame must restore exactly this.
    fn assert_cleared(table: &Order) {
        let entries = unsafe { std::slice::from_raw_parts(table as *const _ as *const u32, LEN) };
        assert_eq!(entries[0], 0x00ff_ffff);
        for i in 1..LEN {
            assert_eq!(entries[i], &entries[i - 1] as *const u32 as u32 & 0x00ff_ffff, "slot {i}");
        }
    }

    /// A table and a packet list whose 24-bit views are what a console would see. The host address
    /// stands in for a 24-bit console address and the table's links are consecutive addresses, so
    /// both live in one arena aligned to 16 MiB, at fixed disjoint offsets: no link crosses a
    /// 16 MiB boundary and no two words collide when masked to 24 bits, whatever the allocator
    /// does (the console's 2 MiB of RAM has neither problem).
    struct Case {
        base: *mut u8,
        layout: std::alloc::Layout,
        packet_count: usize,
    }

    impl Case {
        /// Past the window's first word, as on the console (RAM starts at a 16 MiB line, the kernel's
        /// area sits there, and clear's group base, the address before the slots, must not wrap).
        const TABLE: usize = 0x1_0000;
        const PACKETS: usize = (Self::TABLE + std::mem::size_of::<Order>() + 7) & !7;

        fn new(packet_count: usize) -> Self {
            let len = Self::PACKETS + packet_count * 8;
            assert!(len <= 1 << 24, "the case must fit one 16 MiB window");
            let layout = std::alloc::Layout::from_size_align(len.max(8), 1 << 24).unwrap();
            // SAFETY: non-zero size; zeroed memory is a valid Order and valid packets.
            let base = unsafe { std::alloc::alloc_zeroed(layout) };
            assert!(!base.is_null());
            Case { base, layout, packet_count }
        }

        fn table(&mut self) -> &mut Order {
            // SAFETY: offset TABLE holds a zeroed Order, aligned (the arena is 16 MiB aligned).
            unsafe { &mut *(self.base.add(Self::TABLE) as *mut Order) }
        }

        fn packets(&mut self) -> &mut [[u32; 2]] {
            // SAFETY: offset PACKETS holds packet_count zeroed packets, 8-byte aligned, disjoint from the table.
            unsafe { std::slice::from_raw_parts_mut(self.base.add(Self::PACKETS) as *mut [u32; 2], self.packet_count) }
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            // SAFETY: allocated in new with this layout.
            unsafe { std::alloc::dealloc(self.base, self.layout) }
        }
    }

    fn check(slots: &[usize]) {
        let mut case = Case::new(slots.len());
        // Repeat to verify clear() resets activity from the preceding frame.
        for count in [slots.len(), 0, slots.len() / 2, slots.len()] {
            let base = case.base;
            let packets = case.packets();
            // SAFETY: the table and the packets are disjoint parts of the arena.
            let table = unsafe { &mut *(base.add(Case::TABLE) as *mut Order) };
            table.clear::<false>();
            assert_cleared(table);
            let mut expected = Vec::new();
            for (i, &slot) in slots[..count].iter().enumerate() {
                packets[i][1] = i as u32 + 1;
                unsafe { table.insert_unchecked(slot, packets[i].as_mut_ptr(), 1); }
                expected.push((slot, i as u32 + 1));
            }
            expected.sort_unstable_by(|a, b| b.cmp(a));
            let expected: Vec<_> = expected.into_iter().map(|(_, id)| id).collect();
            let before = walk(table, packets);
            assert_eq!(before.0, expected);
            table.finish();
            let after = walk(table, packets);
            assert_eq!(after.0, expected);
            assert!(after.1 <= before.1);
            if count == 0 { assert!(after.1 < LEN / 4); }
        }
    }

    #[test]
    fn group_edges_hud_and_farthest_slots() {
        check(&[0, 1, 2, 15, 16, 17, 31, 32, 1023, 1024, LEN - 2, LEN - 1, 0, 16]);
        check(&[]);
        check(&(0..LEN).collect::<Vec<_>>());
    }

    #[test]
    fn sparse_and_dense_randomized_lists_keep_exact_packet_order() {
        let mut seed = 123456789u32;
        for count in [1, 8, 64, 512, 4096] {
            let slots: Vec<_> = (0..count).map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as usize % LEN
            }).collect();
            check(&slots);
        }
    }
}
