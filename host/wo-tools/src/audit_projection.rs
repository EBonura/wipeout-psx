//! `wo-tools audit-projection`: measure affine texel magnification from
//! PSoXide GP0 packet captures.
//!
//! Join --dump-draws against the cooker's textures.csv. Results describe
//! only sampled packets whose bounding boxes intersect the draw area, not
//! every camera pose or a guarantee that a particular replacement fits
//! VRAM.

use std::fs;
use std::path::{Path, PathBuf};

use crate::args::Parser;
use crate::csv::{read_dicts, records};
use crate::json::Value;
use crate::util::{read_text, true_div, write, Error, Result};

/// A screen or texture point.
pub type Point = (i64, i64);

/// The low `bits` of `value` as a two's complement number.
pub fn signed(value: i64, bits: u32) -> i64 {
    let value = value & ((1 << bits) - 1);
    if value & (1 << (bits - 1)) != 0 {
        value - (1 << bits)
    } else {
        value
    }
}

/// Largest singular value of the affine UV-to-screen Jacobian; `None` for a
/// degenerate triangle.
pub fn magnification(xy: &[Point], uv: &[Point]) -> Option<f64> {
    let (u, v) = (uv[1].0 - uv[0].0, uv[1].1 - uv[0].1);
    let (s, t) = (uv[2].0 - uv[0].0, uv[2].1 - uv[0].1);
    let determinant = u * t - s * v;
    if determinant == 0 {
        return None;
    }
    let (x, y) = (xy[1].0 - xy[0].0, xy[1].1 - xy[0].1);
    let (a, b) = (xy[2].0 - xy[0].0, xy[2].1 - xy[0].1);
    if x * b - a * y == 0 {
        return None;
    }
    let det = i128::from(determinant);
    let (j00, j01) = (
        true_div(i128::from(x * t - a * v), det),
        true_div(i128::from(a * u - x * s), det),
    );
    let (j10, j11) = (
        true_div(i128::from(y * t - b * v), det),
        true_div(i128::from(b * u - y * s), det),
    );
    let trace = j00 * j00 + j01 * j01 + j10 * j10 + j11 * j11;
    let cross = j00 * j11 - j01 * j10;
    let product = cross * cross;
    let discriminant = trace * trace - 4.0 * product;
    let root = if discriminant > 0.0 {
        discriminant.sqrt()
    } else {
        0.0
    };
    Some(((trace + root) / 2.0).sqrt())
}

/// One textured primitive: vertices, texture coordinates, CLUT and page.
pub type Polygon = (Vec<Point>, Vec<Point>, i64, i64);

/// Decode FT3/FT4/GT3/GT4 and textured rectangles (none for anything else).
pub fn polygons(op: i64, words: &[i64], mode: i64) -> Result<Option<Polygon>> {
    if (0x20..=0x3f).contains(&op) && op & 4 != 0 {
        let count = if op & 8 != 0 { 4 } else { 3 };
        let stride = if op & 16 != 0 { 3 } else { 2 };
        if words.len() != count * stride + if op & 16 != 0 { 0 } else { 1 } {
            return Err(Error::new("Malformed textured polygon packet"));
        }
        let xy = (0..count)
            .map(|i| {
                (
                    signed(words[1 + i * stride], 16),
                    signed(words[1 + i * stride] >> 16, 16),
                )
            })
            .collect();
        let uv_words: Vec<i64> = (0..count).map(|i| words[2 + i * stride]).collect();
        let uv = uv_words.iter().map(|w| (w & 255, (w >> 8) & 255)).collect();
        return Ok(Some((xy, uv, uv_words[0] >> 16, uv_words[1] >> 16)));
    }
    if (0x60..=0x7f).contains(&op) && op & 4 != 0 {
        let size = (op >> 3) & 3;
        if words.len() != if size == 0 { 4 } else { 3 } {
            return Err(Error::new("Malformed textured rectangle packet"));
        }
        let (width, height) = if size == 0 {
            (words[3] & 0xffff, words[3] >> 16)
        } else {
            let n = [1, 8, 16][size as usize - 1];
            (n, n)
        };
        if width <= 1 || height <= 1 {
            return Ok(None);
        }
        let (x, y) = (signed(words[1], 16), signed(words[1] >> 16, 16));
        let (u, v) = (words[2] & 255, (words[2] >> 8) & 255);
        let du = if mode & 0x1000 != 0 {
            -(width - 1)
        } else {
            width - 1
        };
        let dv = if mode & 0x2000 != 0 {
            -(height - 1)
        } else {
            height - 1
        };
        return Ok(Some((
            vec![
                (x, y),
                (x + width - 1, y),
                (x, y + height - 1),
                (x + width - 1, y + height - 1),
            ],
            vec![(u, v), (u + du, v), (u, v + dv), (u + du, v + dv)],
            words[2] >> 16,
            mode & 0x1ff,
        )));
    }
    Ok(None)
}

/// One cooked image placement (a textures.csv row): `source`, then integer
/// columns including `clut`, `tpage`, `u`, `v`, `width` and `height`.
#[derive(Clone, Debug)]
pub struct Placement {
    /// The disc file it came from.
    pub source: String,
    /// The integer columns, in file order.
    pub fields: Vec<(String, i64)>,
}

impl Placement {
    fn get(&self, key: &str) -> i64 {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| *v)
            .unwrap_or_else(|| panic!("missing column {key:?}"))
    }
}

#[derive(Clone)]
struct Stats {
    placement: Placement,
    triangles: i64,
    magnified: i64,
    over_2x: i64,
    maximum_scale: f64,
}

/// Python's `int(text, 16)`.
fn hex(text: &str) -> Result<i64> {
    let trimmed = text.trim();
    let (negative, body) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let body = body
        .strip_prefix("0x")
        .or_else(|| body.strip_prefix("0X"))
        .unwrap_or(body)
        .replace('_', "");
    let value = i64::from_str_radix(&body, 16)
        .map_err(|_| Error::new(format!("invalid literal for int() with base 16: '{text}'")))?;
    Ok(if negative { -value } else { value })
}

/// Join sampled GP0 packets (`index, op, words...` records) with the
/// image placements.
pub fn audit(packets: &[Vec<String>], placements: &[Placement]) -> Result<Value> {
    let mut stats: Vec<Stats> = placements
        .iter()
        .map(|p| Stats {
            placement: p.clone(),
            triangles: 0,
            magnified: 0,
            over_2x: 0,
            maximum_scale: 0.0,
        })
        .collect();
    let mut banks: Vec<((i64, i64), Vec<usize>)> = Vec::new();
    for (i, s) in stats.iter().enumerate() {
        let key = (s.placement.get("clut"), s.placement.get("tpage") & !0x60);
        match banks.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(i),
            None => banks.push((key, vec![i])),
        }
    }
    let (mut mode, mut offset, mut area) = (0i64, (0i64, 0i64), (0i64, 0i64, 1023i64, 511i64));
    let (mut unmatched, mut textured, mut degenerate, mut outside) = (0i64, 0i64, 0i64, 0i64);
    for record in packets {
        if record.is_empty() {
            continue;
        }
        let op = hex(record.get(1).ok_or("list index out of range")?)?;
        let words = record[2..]
            .iter()
            .map(|w| hex(w))
            .collect::<Result<Vec<_>>>()?;
        let first = || {
            words
                .first()
                .copied()
                .ok_or_else(|| Error::new("list index out of range"))
        };
        match op {
            0xe1 => mode = first()? & 0xffffff,
            0xe2 if first()? & 0xfffff != 0 => {
                return Err(Error::new(
                    "Nonzero texture windows require a separate sampling analysis",
                ));
            }
            0xe3 => area = (first()? & 1023, (first()? >> 10) & 511, area.2, area.3),
            0xe4 => area = (area.0, area.1, first()? & 1023, (first()? >> 10) & 511),
            0xe5 => offset = (signed(first()?, 11), signed(first()? >> 11, 11)),
            _ => {}
        }
        let Some((xy, uv, clut, tpage)) = polygons(op, &words, mode)? else {
            continue;
        };
        // Polygon page words also update the GPU page used by rectangles.
        mode = (mode & !0x1ff) | (tpage & 0x1ff);
        let xy: Vec<Point> = xy
            .iter()
            .map(|&(x, y)| (x + offset.0, y + offset.1))
            .collect();
        let triangles: &[[usize; 3]] = if xy.len() == 4 {
            &[[0, 1, 2], [1, 2, 3]]
        } else {
            &[[0, 1, 2]]
        };
        for indices in triangles {
            let pxy: Vec<Point> = indices.iter().map(|&i| xy[i]).collect();
            let puv: Vec<Point> = indices.iter().map(|&i| uv[i]).collect();
            let xs = pxy.iter().map(|p| p.0);
            let ys = pxy.iter().map(|p| p.1);
            if xs.clone().max().unwrap() < area.0
                || xs.min().unwrap() > area.2
                || ys.clone().max().unwrap() < area.1
                || ys.min().unwrap() > area.3
            {
                outside += 1;
                continue;
            }
            let Some(scale) = magnification(&pxy, &puv) else {
                degenerate += 1;
                continue;
            };
            textured += 1;
            let bank = banks
                .iter()
                .find(|(k, _)| *k == (clut, tpage & !0x60))
                .map(|(_, l)| l.as_slice())
                .unwrap_or(&[]);
            let matches: Vec<usize> = bank
                .iter()
                .copied()
                .filter(|&i| {
                    let p = &stats[i].placement;
                    puv.iter().all(|&(u, v)| {
                        p.get("u") <= u
                            && u < p.get("u") + p.get("width")
                            && p.get("v") <= v
                            && v < p.get("v") + p.get("height")
                    })
                })
                .collect();
            if matches.len() != 1 {
                unmatched += 1;
                continue;
            }
            let row = &mut stats[matches[0]];
            row.triangles += 1;
            row.magnified += i64::from(scale > 1.05);
            row.over_2x += i64::from(scale > 2.0);
            if scale > row.maximum_scale {
                row.maximum_scale = scale;
            }
        }
    }
    let summary = Value::object()
        .with("textured_triangles", textured)
        .with("unmatched_triangles", unmatched)
        .with("degenerate_triangles", degenerate)
        .with("outside_draw_area_triangles", outside)
        .with(
            "sampled_images",
            stats.iter().filter(|s| s.triangles > 0).count(),
        )
        .with(
            "magnified_images",
            stats.iter().filter(|s| s.magnified > 0).count(),
        );
    let images: Vec<Value> = stats
        .iter()
        .map(|s| {
            let mut image = Value::object().with("source", s.placement.source.as_str());
            for (k, v) in &s.placement.fields {
                image.set(k, *v);
            }
            image
                .with("triangles", s.triangles)
                .with("magnified_triangles", s.magnified)
                .with("over_2x_triangles", s.over_2x)
                .with("maximum_scale", s.maximum_scale)
        })
        .collect();
    Ok(Value::object()
        .with("summary", summary)
        .with("images", images)
        .with("caveat", "Sampled packets with draw-area bounding-box intersection; affine triangle maximum, not full-game visibility coverage. Unmatched/degenerate packets remain explicit."))
}

/// textures.csv as placements (`int()` of every column but `source`).
pub fn read_placements(path: &Path) -> Result<Vec<Placement>> {
    read_dicts(path)?
        .into_iter()
        .map(|row| {
            let source = row
                .iter()
                .find(|(k, _)| k == "source")
                .map(|(_, v)| v.clone())
                .ok_or("textures.csv has no source column")?;
            let fields = row
                .into_iter()
                .filter(|(k, _)| k != "source")
                .map(|(k, v)| {
                    crate::args::parse_int(&v)
                        .and_then(|n| i64::try_from(n).ok())
                        .map(|n| (k, n))
                        .ok_or_else(|| {
                            Error::new(format!("invalid literal for int() with base 10: '{v}'"))
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Placement { source, fields })
        })
        .collect()
}

/// `wo-tools audit-projection`.
pub fn main(argv: &[String]) -> Result<()> {
    let parser = Parser::new("wo-tools audit-projection", "Measure affine texel magnification from PSoXide GP0 packet captures.\n\nJoin --dump-draws against the cooker's textures.csv.")
        .value("--draws", "the emulator's --dump-draws CSV")
        .value("--placements", "the cooker's textures.csv")
        .value("--out", "result JSON");
    let args = parser.parse(argv)?;
    let draws = PathBuf::from(parser.required(&args, "--draws")?);
    let placements = PathBuf::from(parser.required(&args, "--placements")?);
    let out = PathBuf::from(parser.required(&args, "--out")?);
    let placements = read_placements(&placements)?;
    let result = audit(&records(&read_text(&draws)?), &placements)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    write(&out, result.pretty() + "\n")?;
    println!("{}", result.get("summary").unwrap().pretty());
    Ok(())
}
