//! `wo-tools audit-textures`: inventory TIM images on the user's disc,
//! including every CMP entry.
//!
//! Metadata only: no image bytes are exported. A 2x width AND height costs
//! 4x pixel storage. Dimensions cannot establish on-screen magnification;
//! capture measurements are a separate step before choosing replacement
//! assets.

use std::fs;
use std::path::PathBuf;

use crate::args::Parser;
use crate::csv;
use crate::json::Value;
use crate::util::{self, read_text, sha256_hex, write, Error, Result};

// The disc reader and the CMP/LZSS decoder are the one copy in shared/wo-disc.
use wo_disc::iso::Disc;
pub use wo_disc::lzss::archive;

fn u32_le(data: &[u8], at: usize) -> Result<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| Error::new("unpack requires a buffer of 4 bytes"))
}

fn u16_le(data: &[u8], at: usize) -> Result<u32> {
    data.get(at..at + 2)
        .map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])))
        .ok_or_else(|| Error::new("unpack requires a buffer of 2 bytes"))
}

/// What one TIM declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tim {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per pixel (4, 8, 16, 24).
    pub bpp: u32,
    /// VRAM x of the pixel block.
    pub source_x: u32,
    /// VRAM y of the pixel block.
    pub source_y: u32,
    /// Bytes of pixel data declared.
    pub pixel_bytes: u32,
    /// Bytes of palette.
    pub palette_bytes: u32,
    /// Pixel bytes at twice the width and height.
    pub doubled_pixel_bytes: u32,
    /// True when the doubled image still fits a 256x256 page.
    pub doubled_fits_256_page: bool,
    /// SHA-256 of the whole TIM.
    pub sha256: String,
}

impl Tim {
    /// The fields in inventory order, for JSON.
    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("width", self.width.into()),
            ("height", self.height.into()),
            ("bpp", self.bpp.into()),
            ("source_x", self.source_x.into()),
            ("source_y", self.source_y.into()),
            ("pixel_bytes", self.pixel_bytes.into()),
            ("palette_bytes", self.palette_bytes.into()),
            ("doubled_pixel_bytes", self.doubled_pixel_bytes.into()),
            ("doubled_fits_256_page", self.doubled_fits_256_page.into()),
            ("sha256", self.sha256.clone().into()),
        ]
    }
}

/// Read a TIM's header and check its declared lengths.
pub fn tim_metadata(data: &[u8]) -> Result<Tim> {
    let (magic, mode) = (u32_le(data, 0)?, u32_le(data, 4)?);
    if magic != 16 || mode & 7 > 3 {
        return Err(Error::new("Invalid TIM header"));
    }
    let mut at = 8;
    let mut palette_bytes = 0;
    if mode & 8 != 0 {
        let length = u32_le(data, at)? as usize;
        let (width, height) = (u16_le(data, at + 8)?, u16_le(data, at + 10)?);
        palette_bytes = width * height * 2;
        if length != 12 + palette_bytes as usize || at + length > data.len() {
            return Err(Error::new("Invalid TIM palette length"));
        }
        at += length;
    }
    let length = u32_le(data, at)? as usize;
    let (x, y, width, height) = (
        u16_le(data, at + 4)?,
        u16_le(data, at + 6)?,
        u16_le(data, at + 8)?,
        u16_le(data, at + 10)?,
    );
    let pixel_bytes = width * height * 2;
    if length < 12 + pixel_bytes as usize || at + length > data.len() {
        return Err(Error::new("Invalid TIM pixel length"));
    }
    let bpp = [4, 8, 16, 24][(mode & 7) as usize];
    let pixel_width = width * 16 / bpp;
    Ok(Tim {
        width: pixel_width,
        height,
        bpp,
        source_x: x,
        source_y: y,
        pixel_bytes,
        palette_bytes,
        doubled_pixel_bytes: 4 * pixel_bytes,
        doubled_fits_256_page: pixel_width * 2 <= 256 && height * 2 <= 256,
        sha256: sha256_hex(data),
    })
}

/// The upper-cased extension of an ISO path, with its dot (Python's
/// `Path(path).suffix.upper()`).
fn suffix_upper(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let trimmed = name.trim_start_matches('.');
    match trimmed.rfind('.') {
        Some(dot) if dot + 1 < trimmed.len() => trimmed[dot..].to_uppercase(),
        _ => String::new(),
    }
}

/// `wo-tools audit-textures`.
pub fn main(argv: &[String]) -> Result<()> {
    let parser = Parser::new("wo-tools audit-textures", "Inventory TIM images on the user's disc, including every CMP entry.\n\nMetadata only: no image bytes are exported.")
        .value("--disc", "your WipEout disc image (default: the remembered one)")
        .value("--out", "output directory (inventory.json, images.csv)");
    let args = parser.parse(argv)?;
    let out = PathBuf::from(parser.required(&args, "--out")?);
    let root = util::root();
    let disc_path = match args.value("--disc") {
        Some(disc) => PathBuf::from(disc),
        None => PathBuf::from(read_text(&root.join(".wopsx/disc.txt"))?.trim()),
    };
    let mut disc = Disc::open(&disc_path)?;
    let (mut images, mut containers, mut non_images) = (Vec::new(), Vec::new(), Vec::new());
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (path, (lba, size)) in disc.files()? {
        let suffix = suffix_upper(&path);
        if suffix != ".TIM" && suffix != ".CMP" {
            continue;
        }
        let data = disc.extent(lba, size)?;
        let entries = if suffix == ".CMP" {
            archive(&data)?
        } else {
            vec![data.clone()]
        };
        containers.push(
            Value::object()
                .with("path", path.as_str())
                .with("entries", entries.len())
                .with("bytes", data.len()),
        );
        for (index, entry) in entries.iter().enumerate() {
            if entry.get(..4) != Some(&[0x10, 0, 0, 0]) {
                non_images.push(
                    Value::object()
                        .with("path", path.as_str())
                        .with("entry", index)
                        .with("bytes", entry.len()),
                );
                continue;
            }
            let tim = tim_metadata(entry)
                .map_err(|e| Error::new(format!("{path} entry {index}: {e}")))?;
            let mut image = Value::object()
                .with("path", path.as_str())
                .with("entry", index);
            let mut row = vec![path.clone(), index.to_string()];
            for (key, value) in tim.fields() {
                row.push(match &value {
                    Value::Bool(b) => {
                        if *b {
                            "True".into()
                        } else {
                            "False".into()
                        }
                    }
                    Value::Str(s) => s.clone(),
                    other => other.dumps(None),
                });
                image.set(key, value);
            }
            images.push((tim, image));
            rows.push(row);
        }
    }
    fs::create_dir_all(&out)?;
    let by_bpp = [4, 8, 16, 24].iter().fold(Value::object(), |acc, b| {
        acc.with(
            &b.to_string(),
            images.iter().filter(|(t, _)| t.bpp == *b).count(),
        )
    });
    let summary = Value::object()
        .with("images", images.len())
        .with("containers", containers.len())
        .with("non_tim_entries", non_images.len())
        .with("by_bpp", by_bpp)
        .with("pixel_bytes", images.iter().map(|(t, _)| u64::from(t.pixel_bytes)).sum::<u64>())
        .with("doubled_pixel_bytes", images.iter().map(|(t, _)| u64::from(t.doubled_pixel_bytes)).sum::<u64>())
        .with("dimension_caveat", "All disc images, including unused variants. Projection stretch is not inferred from dimensions.");
    let inventory = Value::object()
        .with("summary", summary.clone())
        .with(
            "images",
            images.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
        )
        .with("containers", containers)
        .with("non_tim_entries", non_images);
    write(&out.join("inventory.json"), inventory.pretty() + "\n")?;
    if rows.is_empty() {
        return Err(Error::new("list index out of range"));
    }
    let header: Vec<String> = [
        "path",
        "entry",
        "width",
        "height",
        "bpp",
        "source_x",
        "source_y",
        "pixel_bytes",
        "palette_bytes",
        "doubled_pixel_bytes",
        "doubled_fits_256_page",
        "sha256",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut table = csv::line(&header);
    for row in &rows {
        table += &csv::line(row);
    }
    write(&out.join("images.csv"), table)?;
    println!("{}", summary.pretty());
    Ok(())
}
