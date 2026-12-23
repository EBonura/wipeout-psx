//! Ranks a track's scenery textures by how big they get on screen, from a
//! camera driven along the track's centre line (the game's 90-degree,
//! H=160 projection). A texture is worth doubling only when it is drawn
//! larger than its own texel size (magnified); doubling a minified one only
//! adds shimmer, since the PS1 has no mipmaps.

use std::path::Path;

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}
fn area(p: &[(f64, f64)]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i].0 * p[(i + 1) % n].1 - p[(i + 1) % n].0 * p[i].1).sum::<f64>().abs() / 2.0
}

/// `signrank <disc> <track> <out.csv>`
pub fn main(args: &[String]) -> Result<(), String> {
    let mut disc = crate::iso::Disc::open(Path::new(&args[0]))?;
    let track: u8 = args[1].parse().map_err(|_| "track")?;
    let d = format!("WIPEOUT/TRACK{track:02}");
    let lib = crate::textures(&disc.read(&format!("{d}/LIBRARY.CMP"))?, "LIBRARY")?;
    let tiles = crate::track::tiles(&disc.read(&format!("{d}/LIBRARY.TTF"))?, lib.len())?;
    let cooked = crate::track::cook(&disc.read(&format!("{d}/TRACK.TRV"))?, &disc.read(&format!("{d}/TRACK.TRF"))?, &disc.read(&format!("{d}/TRACK.TRS"))?, tiles)?;
    let scene = crate::textures(&disc.read(&format!("{d}/SCENE.CMP"))?, "SCENE")?;
    let polys = crate::objects::textured_polys(&disc.read(&format!("{d}/SCENE.PRM"))?)?;
    // Camera: along the main path, 4 steps per section, a little above
    // the centre line (y is down), looking at the next section.
    let secs = &cooked.sections;
    let mut path = Vec::new();
    let mut s = 0usize;
    for _ in 0..secs.len() {
        path.push(s);
        s = secs[s].next as usize;
        if s == 0 {
            break;
        }
    }
    let c = |i: usize| -> V3 { let k = secs[i].center; [k[0] as f64, k[1] as f64, k[2] as f64] };
    let n = scene.len();
    let mut peak_area = vec![0f64; n];
    let mut peak_mag = vec![0f64; n];
    let mut peak_at = vec![0usize; n];
    let texel_area: Vec<f64> = scene.iter().map(|t| (t.w as f64 * if t.bpp == 4 { 4.0 } else { 2.0 }) * t.h as f64).collect();
    for (k, &si) in path.iter().enumerate() {
        let nx = path[(k + 1) % path.len()];
        for step in 0..4 {
            let f0 = step as f64 / 4.0;
            let p = [c(si)[0] + (c(nx)[0] - c(si)[0]) * f0, c(si)[1] + (c(nx)[1] - c(si)[1]) * f0 - 300.0, c(si)[2] + (c(nx)[2] - c(si)[2]) * f0];
            let fwd = norm(sub(c(nx), c(si)));
            let right = norm(cross([0.0, -1.0, 0.0], fwd));
            let up = cross(fwd, right);
            let mut frame_area = vec![0f64; n];
            let mut frame_mag = vec![0f64; n];
            for (_, tex, uvs, corners) in &polys {
                let t = *tex as usize;
                if t >= n {
                    continue;
                }
                let mut scr = Vec::with_capacity(4);
                let mut ok = true;
                for w in corners {
                    let v = sub([w[0] as f64, w[1] as f64, w[2] as f64], p);
                    let z = dot(v, fwd);
                    if z < 200.0 {
                        ok = false;
                        break;
                    }
                    scr.push((160.0 * dot(v, right) / z, 160.0 * dot(v, up) / z));
                }
                if !ok {
                    continue;
                }
                // On screen: centre inside the 320x240 view.
                let (cx, cy) = (scr.iter().map(|q| q.0).sum::<f64>() / scr.len() as f64, scr.iter().map(|q| q.1).sum::<f64>() / scr.len() as f64);
                if cx.abs() > 160.0 || cy.abs() > 120.0 {
                    continue;
                }
                // Quads are stored in Z order (0,1,3,2).
                let order: Vec<usize> = if scr.len() == 4 { vec![0, 1, 3, 2] } else { vec![0, 1, 2] };
                let sa = area(&order.iter().map(|&i| scr[i]).collect::<Vec<_>>());
                let ua = area(&order.iter().map(|&i| (uvs[i].0 as f64, uvs[i].1 as f64)).collect::<Vec<_>>());
                frame_area[t] += sa;
                if ua > 16.0 {
                    frame_mag[t] = frame_mag[t].max((sa / ua).sqrt());
                }
            }
            for t in 0..n {
                if frame_area[t] > peak_area[t] {
                    peak_area[t] = frame_area[t];
                    peak_at[t] = si;
                }
                peak_mag[t] = peak_mag[t].max(frame_mag[t]);
            }
        }
    }
    let mut rows: Vec<usize> = (0..n).collect();
    rows.sort_by(|&a, &b| peak_mag[b].partial_cmp(&peak_mag[a]).unwrap());
    let mut out = String::from("entry,texels_w,texels_h,texel_area,peak_screen_area,peak_magnification,peak_section\n");
    for t in rows {
        let tw = scene[t].w as usize * if scene[t].bpp == 4 { 4 } else { 2 };
        out.push_str(&format!("{t:03},{tw},{},{},{:.0},{:.2},{}\n", scene[t].h, texel_area[t], peak_area[t], peak_mag[t], peak_at[t]));
    }
    std::fs::write(&args[2], out).map_err(|e| e.to_string())
}
