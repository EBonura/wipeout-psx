//! Finding where scenery signs are biggest on screen: a diagnostic pack
//! paints each sign one solid colour; frames of the same route with and
//! without it differ exactly where the signs are drawn.

use std::path::Path;

use crate::img;
use crate::reduce::write_tim;
use crate::tim::{self, Tim};

/// `variant <orig.tim> <out.tim> nearest2x|solid2x:R,G,B`
pub fn variant(args: &[String]) -> Result<(), String> {
    let t = tim::parse(&std::fs::read(&args[0]).map_err(|e| e.to_string())?)?;
    if t.bpp != 4 {
        return Err("4bpp only".into());
    }
    let (w, h) = (t.w as usize * 4, t.h as usize);
    let texel = |x: usize, y: usize| (t.pixels[y * t.w as usize + x / 4] >> ((x % 4) * 4)) & 0xF;
    let k = if args[2].starts_with("solid1x:") { 1 } else { 2 };
    let (nw, nh) = (w * k, h * k);
    let mut pixels = vec![0u16; nw / 4 * nh];
    let mut clut = t.clut.clone();
    let solid = args[2].strip_prefix("solid2x:").or_else(|| args[2].strip_prefix("solid1x:")).map(|c| {
        let v: Vec<f32> = c.split(',').map(|s| s.parse().unwrap()).collect();
        img::rgb_c15([v[0], v[1], v[2]], false)
    });
    if let Some(c) = solid {
        // Every opaque entry becomes the marker colour.
        for e in clut.iter_mut().filter(|e| **e != 0) {
            *e = c;
        }
    }
    for y in 0..nh {
        for x in 0..nw {
            pixels[y * (nw / 4) + x / 4] |= texel(x / k, y / k) << ((x % 4) * 4);
        }
    }
    write_tim(Path::new(&args[1]), &Tim { bpp: 4, w: (nw / 4) as u16, h: nh as u16, pixels, clut, source_xy: t.source_xy })
}

/// `signscan <dirA> <dirD> <out.csv> name=R,G,B...`: per tick, how many
/// pixels of each marker colour the diagnostic frame has where it differs
/// from the plain one.
pub fn scan(args: &[String]) -> Result<(), String> {
    let (a, d) = (Path::new(&args[0]), Path::new(&args[1]));
    let marks: Vec<(String, [f32; 3])> = args[3..]
        .iter()
        .map(|s| {
            let (n, c) = s.split_once('=').unwrap();
            let v: Vec<f32> = c.split(',').map(|x| x.parse().unwrap()).collect();
            (n.to_string(), [v[0], v[1], v[2]])
        })
        .collect();
    let norm = |p: [f32; 3]| {
        let s = p[0] + p[1] + p[2] + 1e-3;
        [p[0] / s, p[1] / s, p[2] / s]
    };
    let mut names: Vec<String> = std::fs::read_dir(d).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".ppm")).collect();
    names.sort();
    let mut out = format!("file,{}\n", marks.iter().map(|m| m.0.clone()).collect::<Vec<_>>().join(","));
    for n in names {
        let (Ok((w, h, pa)), Ok((_, _, pd))) = (img::read_png(&a.join(&n)), img::read_png(&d.join(&n))) else { continue };
        let mut count = vec![0usize; marks.len()];
        for i in 0..w * h {
            let (p, q) = (pa[i], pd[i]);
            let diff = (p[0] as i32 - q[0] as i32).abs() + (p[1] as i32 - q[1] as i32).abs() + (p[2] as i32 - q[2] as i32).abs();
            if diff < 24 {
                continue;
            }
            let c = norm([q[0] as f32, q[1] as f32, q[2] as f32]);
            let best = (0..marks.len())
                .min_by(|&x, &y| {
                    let dx = crate::reduce::d2(c, norm(marks[x].1));
                    let dy = crate::reduce::d2(c, norm(marks[y].1));
                    dx.partial_cmp(&dy).unwrap()
                })
                .unwrap();
            if crate::reduce::d2(c, norm(marks[best].1)) < 0.03 {
                count[best] += 1;
            }
        }
        out.push_str(&format!("{n},{}\n", count.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",")));
    }
    std::fs::write(&args[2], out).map_err(|e| e.to_string())
}

/// `diffscan <dirA> <dirB> <out.csv>`: per frame, how many pixels differ
/// and their bounding box (where the replaced textures are drawn).
pub fn diffscan(args: &[String]) -> Result<(), String> {
    let (a, b) = (Path::new(&args[0]), Path::new(&args[1]));
    let mut names: Vec<String> = std::fs::read_dir(b).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".ppm")).collect();
    names.sort();
    let mut out = String::from("file,pixels,x0,y0,x1,y1\n");
    for n in names {
        let (Ok((w, h, pa)), Ok((_, _, pb))) = (img::read_png(&a.join(&n)), img::read_png(&b.join(&n))) else { continue };
        let (mut c, mut x0, mut y0, mut x1, mut y1) = (0, w, h, 0, 0);
        for y in 0..h {
            for x in 0..w {
                let (p, q) = (pa[y * w + x], pb[y * w + x]);
                if (p[0] as i32 - q[0] as i32).abs() + (p[1] as i32 - q[1] as i32).abs() + (p[2] as i32 - q[2] as i32).abs() >= 24 {
                    c += 1;
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
            }
        }
        out.push_str(&format!("{n},{c},{x0},{y0},{x1},{y1}\n"));
    }
    std::fs::write(&args[2], out).map_err(|e| e.to_string())
}
