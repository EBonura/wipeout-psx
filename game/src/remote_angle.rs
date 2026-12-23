//! SDK ratio lookup shared by remote drivers, homing flight and rescue owners.
//! The owner-cooked table is the same 1025 ratios on both discs (SCES_000.10
//! 8007c924, SCUS_943.01 8007ae08); shipping cadence stays NTSC.
const TABLE: &[u8; 2050] = include_bytes!("../../data/remote-atan.bin");

pub fn atan2(y: i32, x: i32) -> i32 {
    // Wrapping abs(MIN) is outside the verified native caller domain. Preserve
    // the existing safe behavior there rather than indexing with a negative ratio.
    if x == i32::MIN || y == i32::MIN {
        return crate::fx::atan2(y, x) >> 8;
    }
    angle(y, x, |index| {
        i16::from_le_bytes([TABLE[index * 2], TABLE[index * 2 + 1]]) as i32
    })
}

fn angle(y: i32, x: i32, lookup: impl FnOnce(usize) -> i32) -> i32 {
    let (negative_x, negative_y) = (x < 0, y < 0);
    let (x, y) = (x.abs(), y.abs());
    if x == 0 && y == 0 {
        return 0;
    }
    let (small, large, steep) = if y < x { (y, x, false) } else { (x, y, true) };
    // Native pre-shift overflow guard. Both branches have a positive divisor
    // and a ratio in 0..=1024 for nonnegative inputs excluding MIN.
    let index = if small & 0x7fe0_0000 != 0 {
        small / (large >> 10)
    } else {
        (small << 10) / large
    };
    let mut value = lookup(index as usize);
    if steep {
        value = 1024 - value;
    }
    if negative_x {
        value = 2048 - value;
    }
    if negative_y {
        value = -value;
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_quadrants_and_zero() {
        for (y, x, expected) in [
            (0, 0, 0),
            (0, 9, 0),
            (9, 0, 1024),
            (0, -9, 2048),
            (-9, 0, -1024),
            (9, 9, 512),
            (9, -9, 1536),
            (-9, -9, -1536),
            (-9, 9, -512),
        ] {
            assert_eq!(atan2(y, x), expected);
        }
    }

    #[test]
    fn ratio_guard_preserves_native_division_order() {
        let index = |y, x| angle(y, x, |i| i as i32);
        assert_eq!(index(1, 1024), 1);
        assert_eq!(index(1023, 1024), 1023);
        assert_eq!(index(0x1f_ffff, 0x20_0001), 1023);
        assert_eq!(index(0x20_0000, 0x20_0001), 1024);
        assert_eq!(index(i32::MAX - 1, i32::MAX), 1024);
    }

    #[test]
    fn minimum_input_keeps_safe_existing_path() {
        assert_eq!(atan2(i32::MIN, 3), crate::fx::atan2(i32::MIN, 3) >> 8);
        assert_eq!(atan2(3, i32::MIN), crate::fx::atan2(3, i32::MIN) >> 8);
    }
}
