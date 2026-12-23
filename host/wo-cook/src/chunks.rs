//! Culling groups: runs of consecutive sections, each with the scenery
//! objects nearest it, under two bounding spheres. The guest tests a
//! chunk before any of its members, so a frame tests tens of spheres
//! instead of every section and object on the track.

use wo_format::{Chunk, Object, Section};

/// Sections per chunk.
const SECTIONS: usize = 8;

fn dist(a: [i32; 3], b: [i32; 3]) -> f64 {
    let d = |i: usize| (a[i] - b[i]) as f64;
    (d(0) * d(0) + d(1) * d(1) + d(2) * d(2)).sqrt()
}

/// Builds the chunks and returns the scenery reordered so each chunk's
/// objects are contiguous (the sky, last, is left out and stays last).
pub fn build(sections: &[Section], scenery: &[Object]) -> Result<(Vec<Chunk>, Vec<Object>), String> {
    let mut chunks: Vec<Chunk> = sections
        .chunks(SECTIONS)
        .enumerate()
        .map(|(i, run)| {
            let n = run.len() as i64;
            let sum = |k: usize| run.iter().map(|s| s.center[k] as i64).sum::<i64>() / n;
            let center = [sum(0) as i32, sum(1) as i32, sum(2) as i32];
            let radius = run.iter().map(|s| dist(center, s.center) + s.radius as f64).fold(0.0, f64::max);
            Chunk {
                center,
                section_radius: radius.ceil() as u32,
                object_radius: 0,
                section_start: (i * SECTIONS) as u16,
                section_count: run.len() as u16,
                object_start: 0,
                object_count: 0,
            }
        })
        .collect();
    if chunks.is_empty() {
        return Err("a track without sections".into());
    }

    let nearest: Vec<usize> = scenery
        .iter()
        .map(|o| {
            (0..chunks.len())
                .min_by(|&a, &b| dist(chunks[a].center, o.origin).total_cmp(&dist(chunks[b].center, o.origin)))
                .unwrap()
        })
        .collect();
    let mut ordered = Vec::with_capacity(scenery.len());
    for (c, chunk) in chunks.iter_mut().enumerate() {
        chunk.object_start = ordered.len() as u16;
        for (o, object) in scenery.iter().enumerate().filter(|&(o, _)| nearest[o] == c) {
            let reach = dist(chunk.center, object.origin) + scenery[o].radius as f64;
            chunk.object_radius = chunk.object_radius.max(reach.ceil() as u32);
            ordered.push(*object);
        }
        chunk.object_count = (ordered.len() - chunk.object_start as usize) as u16;
    }
    Ok((chunks, ordered))
}
