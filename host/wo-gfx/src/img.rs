//! PNG in/out, PS1 colour conversion and labelled contact sheets.

use std::path::Path;

pub type Rgba = [u8; 4];

pub fn c15_rgba(c: u16) -> Rgba {
    if c == 0 {
        return [0, 0, 0, 0];
    }
    let e = |v: u16| ((v & 31) << 3 | (v & 31) >> 2) as u8;
    [e(c), e(c >> 5), e(c >> 10), 255]
}

/// RGB to a PS1 15-bit colour (rounded), never 0x0000 (which is transparent).
pub fn rgb_c15(p: [f32; 3], stp: bool) -> u16 {
    let q = |v: f32| ((v.clamp(0.0, 255.0) * 31.0 / 255.0).round() as u16).min(31);
    let c = q(p[0]) | q(p[1]) << 5 | q(p[2]) << 10 | (stp as u16) << 15;
    if c == 0 {
        1 << 10 // nearly black, opaque (blue 1)
    } else {
        c
    }
}

pub fn write_png(path: &Path, w: usize, h: usize, px: &[Rgba]) {
    let f = std::fs::File::create(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().unwrap();
    let flat: Vec<u8> = px.iter().flatten().copied().collect();
    wr.write_image_data(&flat).unwrap();
}

fn read_ppm(path: &Path) -> Result<(usize, usize, Vec<Rgba>), String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // "P6\n<w> <h>\n255\n" then RGB.
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        while b[at].is_ascii_whitespace() {
            at += 1;
        }
        let s = at;
        while !b[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&b[s..at]).to_string());
    }
    at += 1;
    let (w, h): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    Ok((w, h, b[at..at + w * h * 3].chunks(3).map(|c| [c[0], c[1], c[2], 255]).collect()))
}

pub fn read_png(path: &Path) -> Result<(usize, usize, Vec<Rgba>), String> {
    if path.extension().is_some_and(|e| e == "ppm") {
        return read_ppm(path);
    }
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(f));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width as usize, info.height as usize);
    let px = match info.color_type {
        png::ColorType::Rgba => buf.chunks(4).take(w * h).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        png::ColorType::Rgb => buf.chunks(3).take(w * h).map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks(2).take(w * h).map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().take(w * h).map(|&c| [c, c, c, 255]).collect(),
        other => return Err(format!("{}: unsupported colour type {other:?}", path.display())),
    };
    Ok((w, h, px))
}

// A 5x7 font for sheet labels: uppercase, digits and a few marks.
fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 17, 25, 21, 19, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        ':' => [0, 12, 12, 0, 12, 12, 0],
        '/' => [1, 1, 2, 4, 8, 16, 16],
        '*' => [0, 17, 10, 4, 10, 17, 0],
        '(' => [2, 4, 8, 8, 8, 4, 2],
        ')' => [8, 4, 2, 2, 2, 4, 8],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        _ => [0; 7],
    }
}

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Rgba>,
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: Rgba) -> Self {
        Self { w, h, px: vec![bg; w * h] }
    }
    pub fn text(&mut self, x: usize, y: usize, s: &str, scale: usize, col: Rgba) {
        for (i, c) in s.chars().enumerate() {
            let g = glyph(c);
            for (r, bits) in g.iter().enumerate() {
                for b in 0..5 {
                    if bits >> (4 - b) & 1 != 0 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let (px, py) = (x + (i * 6 + b) * scale + dx, y + r * scale + dy);
                                if px < self.w && py < self.h {
                                    self.px[py * self.w + px] = col;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    /// Pastes an image scaled by nearest neighbour; transparent texels show
    /// a checkerboard.
    pub fn paste(&mut self, x0: usize, y0: usize, w: usize, h: usize, px: &[Rgba], scale: usize) {
        for y in 0..h * scale {
            for x in 0..w * scale {
                let p = px[(y / scale) * w + x / scale];
                let (cx, cy) = (x0 + x, y0 + y);
                if cx >= self.w || cy >= self.h {
                    continue;
                }
                let chk = if ((x / 4) + (y / 4)) % 2 == 0 { 70 } else { 100 };
                let a = p[3] as u32;
                let mix = |c: u8| ((c as u32 * a + chk * (255 - a)) / 255) as u8;
                self.px[cy * self.w + cx] = [mix(p[0]), mix(p[1]), mix(p[2]), 255];
            }
        }
    }
}

/// `sheet <out.png> <scale> <columns> [<label>=<path>[@x,y,w,h]]...`
/// Images (optionally cropped) side by side, each scaled by nearest
/// neighbour, a label above each.
pub fn sheet_main(args: &[String]) -> Result<(), String> {
    if args.len() < 4 {
        return Err("sheet <out.png> <scale> <columns> label=path[@x,y,w,h]...".into());
    }
    let out = Path::new(&args[0]);
    let scale: usize = args[1].parse().map_err(|_| "scale")?;
    let cols: usize = args[2].parse().map_err(|_| "columns")?;
    let mut items = Vec::new();
    for a in &args[3..] {
        let (label, rest) = a.split_once('=').ok_or("label=path")?;
        let (path, crop) = match rest.rsplit_once('@') {
            Some((p, c)) if c.split(',').count() == 4 => (p, Some(c)),
            _ => (rest, None),
        };
        let (w, h, px) = read_png(Path::new(path))?;
        let (w, h, px) = match crop {
            Some(c) => {
                let v: Vec<usize> = c.split(',').map(|s| s.parse().unwrap()).collect();
                let (cx, cy, cw, ch) = (v[0], v[1], v[2].min(w - v[0]), v[3].min(h - v[1]));
                let mut o = Vec::with_capacity(cw * ch);
                for y in cy..cy + ch {
                    o.extend_from_slice(&px[y * w + cx..y * w + cx + cw]);
                }
                (cw, ch, o)
            }
            None => (w, h, px),
        };
        items.push((label.to_string(), w, h, px));
    }
    let cell_w = items.iter().map(|i| i.1 * scale).max().unwrap() + 16;
    let cell_h = items.iter().map(|i| i.2 * scale).max().unwrap() + 40;
    let rows = items.len().div_ceil(cols);
    let mut c = Canvas::new(cell_w * cols.min(items.len()), cell_h * rows, [24, 24, 28, 255]);
    for (k, (label, w, h, px)) in items.iter().enumerate() {
        let (x, y) = ((k % cols) * cell_w + 8, (k / cols) * cell_h + 8);
        c.text(x, y, label, 2, [240, 240, 240, 255]);
        c.paste(x, y + 24, *w, *h, px, scale);
    }
    write_png(out, c.w, c.h, &c.px);
    Ok(())
}

/// Where an image of `w`x`h` sits when scaled by the largest integer
/// factor into a `cw`x`ch` canvas, centred: (x, y, scale).
pub fn letterbox(w: usize, h: usize, cw: usize, ch: usize) -> (usize, usize, usize) {
    let s = (cw / w).min(ch / h).max(1);
    ((cw - w * s) / 2, (ch - h * s) / 2, s)
}

/// `upref <in.png> <out.png> <canvas_w> <canvas_h> [tile]`: a reference
/// for an upscaler, scaled by nearest neighbour and centred on black
/// (or, with `tile`, repeated 3x3 so seams are visible, scaled to fit).
pub fn upref_main(args: &[String]) -> Result<(), String> {
    let (w, h, px) = read_png(Path::new(&args[0]))?;
    let (cw, ch): (usize, usize) = (args[2].parse().unwrap(), args[3].parse().unwrap());
    let mut c = Canvas::new(cw, ch, [0, 0, 0, 255]);
    let (x, y, s) = letterbox(w, h, cw, ch);
    c.paste(x, y, w, h, &px, s);
    write_png(Path::new(&args[1]), cw, ch, &c.px);
    Ok(())
}
