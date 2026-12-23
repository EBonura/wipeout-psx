//! Lossless horizontal crops for scaled, axis-aligned scenery billboards.
//! A cut through transparent texels still moves the GPU's interpolation
//! origin. Accept it only if the resulting Q12 walk samples the same
//! opaque columns, including at rounding ties, from either triangle's end.
use wo_format::{TRIM_END, TRIM_FIRST};

fn step(span: usize, width: usize) -> i32 {
    ((span << 12) / width) as i32
}

fn sample(x: usize, width: usize, span: usize, dx: i32) -> [i32; 2] {
    let a = x as i32 * dx + 2048;
    [a >> 12, (span as i32) + ((a - width as i32 * dx) >> 12)]
}

// A pair of entries gives offsets from the left and right in pixels,
// followed by the corresponding offsets in texels. Zero keeps the quad.
fn crop(width: usize, span: usize, lo: i32, hi: i32) -> [[u8; 2]; 2] {
    let dx = step(span, width);
    let at = |x| sample(x, width, span, dx);
    let left = (0..width).take_while(|&x| at(x)[1] < lo).count().min(255);
    let right = (0..width)
        .rev()
        .take_while(|&x| at(x)[0] > hi)
        .count()
        .min(255);
    for cut in (width / 8..=(left + right).min(width - 1)).rev() {
        let w = width - cut;
        for l in cut.saturating_sub(right)..=left.min(cut) {
            let r = cut - l;
            let u = at(l)[0] as usize;
            let end = at(width - r)[1] as usize;
            if end <= u || end > span {
                continue;
            }
            let d = step(end - u, w);
            if (0..w).all(|x| {
                let a = at(l + x);
                let b = sample(x, w, end - u, d);
                (0..2).all(|i| {
                    let c = b[i] + u as i32;
                    a[i] == c || a[i].max(c) < lo || a[i].min(c) > hi
                })
            }) {
                return [[l as u8, r as u8], [u as u8, (span - end) as u8]];
            }
        }
    }
    [[0; 2]; 2]
}

pub fn table(width: usize, bands: &[[u8; 2]]) -> Option<Vec<[u8; 2]>> {
    let mut lo = 255;
    let mut hi = 0;
    for &[a, b] in bands {
        if a <= b {
            lo = lo.min(a);
            hi = hi.max(b);
        }
    }
    if lo > hi || (hi as usize + 1 - lo as usize) * 2 > width {
        return None;
    }
    let rows: Vec<_> = (TRIM_FIRST..TRIM_END)
        .flat_map(|hw| crop(hw * 2, width - 1, lo as i32, hi as i32))
        .collect();
    rows.iter().any(|&row| row != [0, 0]).then_some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_margins_only() {
        let data = table(100, &[[1, 0], [28, 60], [41, 73]]).unwrap();
        let mut trimmed = 0;
        for (i, pair) in data.chunks_exact(2).enumerate() {
            let width = 2 * (i + TRIM_FIRST);
            let [l, r] = pair[0].map(usize::from);
            let [u, v] = pair[1].map(usize::from);
            let w = width - l - r;
            if w < width {
                trimmed += 1;
            }
            for x in 0..width {
                let old = sample(x, width, 99, step(99, width));
                if x < l || x >= width - r {
                    assert!(old.iter().all(|&a| a < 28 || a > 73));
                } else {
                    let visible = |a| (28..=73).contains(&a).then_some(a);
                    let new = sample(x - l, w, 99 - u - v, step(99 - u - v, w));
                    assert_eq!(old.map(visible), new.map(|a| visible(a + u as i32)));
                }
            }
        }
        assert!(trimmed >= 131);
        assert!(table(100, &[[0, 99]]).is_none());
        assert!(table(100, &[[1, 0]]).is_none());
    }
}
