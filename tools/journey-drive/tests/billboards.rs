//! Check cooked billboard cuts on the emulator's rasterizer with the real
//! track palettes. Run after cooking the US disc, from journey-drive.
use emulator_core::gpu::Gpu;
use std::{collections::BTreeSet, fs, path::Path};
use wo_format::{
    pixel_blocks, Track, ORIGINAL_TEXTURES, PIXELS_CHUNK_BASE, TRIM_END, TRIM_FIRST, TRIM_FLAG,
};

fn draw(
    gpu: &mut Gpu,
    words: [u32; 5],
    x: i32,
    width: i32,
    height: i32,
    crop: [[u8; 2]; 2],
) -> Vec<u16> {
    let [[l, r], [u, v]] = crop;
    let left = (x + l as i32) as u16 as u32;
    let right = (x + width - r as i32) as u16 as u32;
    let [code, a, b, c, d] = words;
    let bottom = (height as u32) << 16;
    for w in [
        0xe3000000,
        0xe4000000 | (239 << 10) | 319,
        0xe5000000,
        0x02406080,
        0,
        (240 << 16) | 320,
        code,
        left,
        a + u as u32,
        right,
        b - v as u32,
        bottom | left,
        c + u as u32,
        bottom | right,
        d - v as u32,
    ] {
        gpu.write32(0x1f801810, w);
    }
    (0..240)
        .flat_map(|y| (0..320).map(move |x| (x, y)))
        .map(|(x, y)| gpu.vram.get_pixel(x, y))
        .collect()
}

#[test]
#[ignore = "needs data/tracks cooked from the owner disc"]
fn compare_billboard_pixels() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/tracks");
    let mut checked = 0;
    for id in (1..=14).chain((1..=14).map(|i| i + ORIGINAL_TEXTURES)) {
        let bytes = fs::read(root.join(format!("chunk_{id}.wot"))).unwrap();
        let track = Track::parse(&bytes).unwrap();
        let mut gpu = Gpu::new();
        let pixels = fs::read(root.join(format!("chunk_{}.wop", id + PIXELS_CHUNK_BASE))).unwrap();
        for (b, data) in pixel_blocks(&pixels).unwrap() {
            for (i, p) in data.chunks_exact(2).enumerate() {
                gpu.vram.set_pixel(
                    b.x + (i % b.w as usize) as u16,
                    b.y + (i / b.w as usize) as u16,
                    u16::from_le_bytes([p[0], p[1]]),
                );
            }
        }
        let mut seen = BTreeSet::new();
        for s in track.sprites {
            if s.spans & TRIM_FLAG == 0 || !seen.insert(s.spans) {
                continue;
            }
            let bands = (s.spans & !TRIM_FLAG) as usize - 1;
            for hw in TRIM_FIRST..TRIM_END {
                let i = bands - 2 * (TRIM_END - hw);
                let cut = [track.spans[i], track.spans[i + 1]];
                if cut[0] == [0; 2] {
                    continue;
                }
                let width = 2 * hw as i32;
                for (x, height) in [160 - hw as i32, -(hw as i32), 307 - hw as i32]
                    .into_iter()
                    .flat_map(|x| [width / 2, width, (width + 9).min(510)].map(|h| (x, h)))
                {
                    let before = draw(&mut gpu, s.words, x, width, height, [[0; 2]; 2]);
                    let after = draw(&mut gpu, s.words, x, width, height, cut);
                    assert!(before == after, "track {id} hw={hw} x={x} cut={cut:?}");
                    if x == 160 - hw as i32 {
                        assert!(before.iter().any(|v| *v != before[0]), "blank comparison");
                    }
                    checked += 1;
                }
            }
        }
    }
    println!("{checked} matching images");
    assert!(checked > 0);
}
