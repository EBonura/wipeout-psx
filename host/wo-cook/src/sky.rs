//! Fit wide skies in the original page, using the mesh's own UV strips.
use crate::{bands, objects, tim::Tim, vram::TexRef};

fn starts(spans: &[(u8, u8)]) -> Vec<usize> {
    // Adjacent faces sometimes disagree by one or two rows at a ring.
    let mut rows: Vec<_> = spans.iter().map(|&(lo, _)| usize::from(lo)).collect();
    rows.sort_unstable();
    let mut starts = vec![0];
    let first = rows.first().copied().unwrap_or(0) + 15;
    for y in rows {
        if y >= first && y >= starts.last().unwrap() + 7 && starts.len() < 8 {
            starts.push(y);
        }
    }
    starts
}

fn rgb(c: u16) -> [u8; 3] {
    [0, 5, 10].map(|s| (((c >> s) & 31) * 255 / 31) as u8)
}

// Keep each original sample. Reconstruct the half-step along the direction
// with the least colour change so diagonal ridges retain sharp edges.
fn expand(t: &Tim) -> Vec<[u8; 3]> {
    let at = |x: usize, y: usize| {
        let word = t.pixels[y * 64 + x / 2];
        rgb(t.clut[((word >> (8 * (x % 2))) & 255) as usize])
    };
    let mut out = Vec::with_capacity(256 * 218);
    for y in 0usize..218 {
        for x in 0..128 {
            let a = at(x, y);
            let next = (x + 1).min(127);
            let up = y.saturating_sub(1);
            let down = (y + 1).min(217);
            let candidates = [
                (a, at(next, y)),
                (at(x, up), at(next, down)),
                (at(x, down), at(next, up)),
            ];
            let (left, right) = candidates
                .into_iter()
                .min_by_key(|(l, r)| (0..3).map(|i| u16::from(l[i].abs_diff(r[i]))).sum::<u16>())
                .unwrap();
            out.push(a);
            out.push(std::array::from_fn(|i| {
                ((u16::from(left[i]) + u16::from(right[i])) / 2) as u8
            }));
        }
    }
    out
}

pub fn prepare(sky: &mut [Tim], prm: &[u8]) -> Result<Option<bands::Banded>, String> {
    let [t] = sky else { return Ok(None) };
    if (t.bpp, t.w, t.h) != (8, 64, 218)
        || t.clut.len() != 256
        || t.pixels
            .iter()
            .any(|w| w.to_le_bytes().iter().any(|&i| t.clut[i as usize] == 0))
    {
        return Ok(None);
    }
    let mut spans = Vec::new();
    for (_, tex, uvs, _) in objects::textured_polys(prm)? {
        if tex != 0 || uvs.is_empty() || uvs.iter().any(|&(u, v)| u >= 128 || v >= 218) {
            return Ok(None);
        }
        let rows = uvs.iter().map(|p| p.1);
        spans.push((rows.clone().min().unwrap(), rows.max().unwrap()));
    }
    let mut image = bands::cook(256, &expand(t), &starts(&spans), &spans, 0.38)?;
    t.bpp = 4;
    t.pixels = std::mem::take(&mut image.words);
    // Keep the original 256-word allocation so other CLUTs and CD offsets stay fixed.
    t.clut = image.palettes.iter().flatten().copied().collect();
    t.clut.resize(256, 0);
    eprintln!("sky: 256x218 4bpp at rows {:?}", image.starts);
    Ok(Some(image))
}

pub fn place(image: bands::Banded, t: TexRef) -> Vec<TexRef> {
    // A CLUT address advances in 16-word units within the same VRAM row.
    image
        .polygon_palettes
        .iter()
        .map(|&i| TexRef {
            clut: t.clut + i as u16,
            ..t
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image() -> Tim {
        let mut clut = vec![0; 256];
        clut[1] = 31;
        clut[2] = 31 << 10;
        Tim {
            w: 64,
            h: 218,
            bpp: 8,
            clut,
            pixels: vec![0x0201; 64 * 218],
            source_xy: (0, 0),
        }
    }

    #[test]
    fn horizontal_expansion_preserves_samples_and_edges() {
        let rgb = expand(&test_image());
        assert_eq!(rgb.len(), 256 * 218);
        for row in rgb.chunks_exact(256) {
            assert_eq!(row[0], [255, 0, 0]);
            assert_eq!(row[1], [127, 0, 127]);
            assert_eq!(row[2], [0, 0, 255]);
            assert_eq!(row[255], [0, 0, 255]);
        }
    }

    #[test]
    fn sampled_transparency_skips_conversion() {
        let mut t = test_image();
        t.pixels[17] = 1;
        assert!(prepare(std::slice::from_mut(&mut t), &[])
            .unwrap()
            .is_none());
        assert_eq!(t.bpp, 8);
        assert_eq!(t.pixels[17], 1);
    }

    #[test]
    fn duplicated_and_offset_ring_rows_share_a_boundary() {
        assert_eq!(
            starts(&[(17, 28), (0, 16), (16, 28), (28, 43), (16, 28)]),
            [0, 16, 28]
        );
        assert_eq!(starts(&[(40, 56), (56, 68), (68, 84)]), [0, 56, 68]);
    }
}
