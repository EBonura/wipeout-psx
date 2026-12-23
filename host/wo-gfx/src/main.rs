//! wo-gfx: host tooling for the remastered textures. Reads the user's own
//! disc (as wo-cook does, through shared/wo-disc), measures VRAM, finds the
//! signs the game draws magnified, and reduces larger local images back to
//! PS1 textures. See docs/TEXTURES.md.

use wo_disc::{iso, lzss};
#[path = "../../wo-cook/src/objects.rs"]
#[allow(dead_code)]
mod objects;
#[path = "../../wo-cook/src/pack.rs"]
mod pack;
#[path = "../../wo-cook/src/tim.rs"]
#[allow(dead_code)]
mod tim;
#[path = "../../wo-cook/src/track.rs"]
#[allow(dead_code)]
mod track;
#[path = "../../wo-cook/src/vram.rs"]
#[allow(dead_code)]
mod vram;

#[path = "../../../.wopsx/bands.rs"]
mod bands;
#[path = "../../wo-cook/src/surface.rs"]
#[allow(dead_code)]
mod surface;
#[path = "../../wo-cook/src/mip.rs"]
#[allow(dead_code)]
mod mip;
#[path = "../../wo-cook/src/sky.rs"]
#[allow(dead_code)]
mod sky;
#[path = "../../wo-cook/src/placement.rs"]
#[allow(dead_code)]
mod placement;

mod audit;
mod img;
mod rank;
mod reduce;
mod signs;

use std::path::{Path, PathBuf};
use tim::Tim;

pub fn textures(cmp: &[u8], what: &str) -> Result<Vec<Tim>, String> {
    lzss::archive(cmp)?
        .iter()
        .enumerate()
        .map(|(i, e)| tim::parse(e).map_err(|err| format!("{what} entry {i}: {err}")))
        .collect()
}

/// Decodes a CLUT TIM to RGBA (0x0000 = transparent, as the GPU treats it).
pub fn tim_rgba(t: &Tim) -> (usize, usize, Vec<[u8; 4]>) {
    let (w, h) = (t.w as usize * if t.bpp == 4 { 4 } else { 2 }, t.h as usize);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let idx = if t.bpp == 4 {
                (t.pixels[y * t.w as usize + x / 4] >> ((x % 4) * 4)) & 0xF
            } else {
                (t.pixels[y * t.w as usize + x / 2] >> ((x % 2) * 8)) & 0xFF
            };
            out.push(img::c15_rgba(t.clut.get(idx as usize).copied().unwrap_or(0)));
        }
    }
    (w, h, out)
}

/// As in wo-cook, the PAL comparison profile keeps the original surface sizes.
fn track_inputs(args: &[String]) -> Result<(iso::Disc, pack::Pack, bool), String> {
    let mut disc = iso::Disc::open(Path::new(args.first().ok_or(USAGE)?))?;
    let mut root = Some(pack::default_root());
    let mut dense = !disc.inventory()?.iter().any(|(path, _)| path == "SCES_000.10");
    let mut options = args[1..].iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--dense-scenery" => dense = true,
            "--no-dense-scenery" => dense = false,
            "--no-pack" => root = None,
            "--pack" => root = Some(PathBuf::from(options.next().ok_or(USAGE)?)),
            _ => return Err(USAGE.into()),
        }
    }
    Ok((disc, pack::Pack::open(root), dense))
}

/// `budget <disc> [--pack DIR | --no-pack]`: each track's VRAM use, placed
/// exactly as wo-cook places it, with the texture pack (the repository's
/// unless another is named).
fn budget(args: &[String]) -> Result<(), String> {
    let (mut disc, pack, dense) = track_inputs(args)?;
    let total = (vram::TRACK_COLUMNS.end - vram::TRACK_COLUMNS.start) * 256;
    println!("track,columns_used,lines_used,usable_free_lines_of_{total},clut_lines_used,layout");
    for track in 1..=14u8 {
        let placed = placement::prepare(&mut disc, track, &pack, dense)?;
        let v = &placed.vram;
        let blocks = v.blocks();
        let lines = v.lines_used();
        let clut: usize = blocks.iter().filter(|b| b.w != 64).map(|b| b.h as usize).sum();
        // With the rest in a fresh column, the library's last column's
        // remainder is not usable.
        let lib_lines = (placed.library.len() * 8 * 32).div_ceil(64);
        let gap = if placed.layout.ends_with("fresh column") { (256 - lib_lines % 256) % 256 } else { 0 };
        println!("{track:02},{},{lines},{},{clut},{}", v.columns_used(), total - lines - gap, placed.layout);
    }
    Ok(())
}

/// wo-next (local): every placed track texture, for joining GP0 captures.
fn placements(args: &[String]) -> Result<(), String> {
    let (mut disc, pack, dense) = track_inputs(args)?;
    println!("track,source,entry,clut_x,clut_y,tpage_x,tpage_y,depth,u,v,w,h,scale_x,scale_y");
    for track in 1..=14u8 {
        let p = placement::prepare(&mut disc, track, &pack, dense)?;
        for (source, refs) in [
            ("LIBRARY", p.road.as_slice()),
            ("SCENE", p.scene_tex.as_slice()),
            ("SKY", p.sky_tex.as_slice()),
            ("ICE_STRIP", p.ice_left.as_slice()),
        ] {
            for (i, t) in refs.iter().enumerate() {
                let (sw, sh) = t.source_size.unwrap_or((t.w, t.h));
                let sx = match source {
                    "SKY" if p.wide.is_some() => 2.0,
                    // The two overlapping ice strips both map 128 source columns to 160.
                    "SCENE" | "ICE_STRIP" if i == 0 && p.ice_left.is_some() => 1.25,
                    _ => f64::from(t.w) / f64::from(sw),
                };
                let sy = f64::from(t.h) / f64::from(sh);
                println!("{track:02},{source},{i},{},{},{},{},{},{},{},{},{},{sx},{sy}",
                    (t.clut & 0x3f) * 16, t.clut >> 6, (t.tpage & 0xf) * 64, ((t.tpage >> 4) & 1) * 256,
                    (t.tpage >> 7) & 3, t.u, t.v, t.w, t.h);
            }
        }
    }
    Ok(())
}

/// `extract <disc> <DIR/FILE.CMP|.TIM> <entry|-> <out.tim>`: an original
/// texture as it sits on the disc, plus a PNG (local reference only).
fn extract(args: &[String]) -> Result<(), String> {
    let mut disc = iso::Disc::open(Path::new(&args[0]))?;
    let bytes = disc.read(&args[1])?;
    let raw = if args[2] == "-" { bytes } else { lzss::archive(&bytes)?.swap_remove(args[2].parse::<usize>().map_err(|e| e.to_string())?) };
    let t = tim::parse(&raw)?;
    let out = Path::new(&args[3]);
    std::fs::write(out, &raw).map_err(|e| e.to_string())?;
    let (w, h, px) = tim_rgba(&t);
    img::write_png(&out.with_extension("png"), w, h, &px);
    println!("{} {}bpp {}x{} clut {}", args[1], t.bpp, w, h, t.clut.len());
    Ok(())
}

/// `menuprm <disc> <WIPEOUT/COMMON/NAME.PRM>`: each textured polygon's
/// object, texture, UV box and object-space box, to size what the menus
/// draw magnified.
fn menuprm(args: &[String]) -> Result<(), String> {
    let mut disc = iso::Disc::open(Path::new(&args[0]))?;
    let prm = disc.read(&args[1])?;
    println!("object,texture,uv_x0,uv_y0,uv_x1,uv_y1,x0,y0,z0,x1,y1,z1");
    for (object, texture, uvs, points) in objects::textured_polys(&prm)? {
        let uv = |f: fn(&(u8, u8)) -> u8| (uvs.iter().map(f).min().unwrap(), uvs.iter().map(f).max().unwrap());
        let pt = |k: usize| (points.iter().map(|v| v[k]).min().unwrap(), points.iter().map(|v| v[k]).max().unwrap());
        let (u, v) = (uv(|t| t.0), uv(|t| t.1));
        let (x, y, z) = (pt(0), pt(1), pt(2));
        println!("{object},{texture},{},{},{},{},{},{},{},{},{},{}", u.0, v.0, u.1, v.1, x.0, y.0, z.0, x.1, y.1, z.1);
    }
    Ok(())
}

const USAGE: &str = "usage: wo-gfx <command> ...
  menuprm <disc> <PRM path>                  textured polygons of a menu model file
  budget|audit|placements <disc> [--pack DIR|--no-pack] [--dense-scenery|--no-dense-scenery]
                                             VRAM totals, packing audit or per-texture coordinates
  extract <disc> <path> <entry|-> <out.tim>  an original texture (+ .png)
  signrank <disc> <track> <out.csv>          scenery ranked by on-screen size along the centre line
  upref <in.png> <out.png> <w> <h>           nearest-neighbour reference on a canvas, for an upscaler
  reduce <orig.tim> <gen.png> <out.tim> <out.png> [--scale K] [--canvas W,H] [--register] [--wrap] [--keep-clut] [--bleed]
  variant <orig.tim> <out.tim> nearest2x|solid1x:R,G,B|solid2x:R,G,B
  signscan <plain_dir> <marker_dir> <out.csv> NNN=R,G,B...
  diffscan <dir_a> <dir_b> <out.csv>
  sheet <out.png> <scale> <columns> label=path[@x,y,w,h]...";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let r = match args.first().map(String::as_str) {
        Some("budget") => budget(rest),
        Some("placements") => placements(rest),
        Some("audit") => audit::main(rest),
        Some("extract") => extract(rest),
        Some("menuprm") => menuprm(rest),
        Some("signrank") => rank::main(rest),
        Some("upref") => img::upref_main(rest),
        Some("reduce") => reduce::main(rest),
        Some("variant") => signs::variant(rest),
        Some("signscan") => signs::scan(rest),
        Some("diffscan") => signs::diffscan(rest),
        Some("sheet") => img::sheet_main(rest),
        _ => Err(USAGE.into()),
    };
    if let Err(e) = r {
        eprintln!("wo-gfx: {e}");
        std::process::exit(1);
    }
}
