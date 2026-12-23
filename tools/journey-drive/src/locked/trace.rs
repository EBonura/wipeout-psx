use std::fmt::Write;

pub(super) struct Pilot {
    pub(super) tape: Vec<u16>,
    pub(super) first: usize,
    pub(super) flips: Vec<bool>,
}

impl Pilot {
    pub(super) fn parse(tape: &str, cadence: &str) -> Result<Self, String> {
        let tape = tape
            .lines()
            .enumerate()
            .map(|(i, line)| {
                if line.len() == 4 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok(u16::from_str_radix(line, 16).unwrap());
                }
                Err(format!("invalid tape word on line {}", i + 1))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut rows = cadence.lines();
        if rows.next() != Some("tick,section,lap,flipped") {
            return Err("expected lap-cadence.csv from lap-matrix.sh".into());
        }
        let mut first = 0;
        let mut flips = Vec::new();
        for row in rows {
            let bad = || format!("invalid or discontinuous lap cadence row: {row}");
            let mut fields = row.split(',');
            let tick = fields
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or_else(bad)?;
            if flips.is_empty() {
                first = tick;
            }
            if tick == 0 || tick > tape.len() || tick != first + flips.len() {
                return Err(bad());
            }
            flips.push(match (fields.nth(2), fields.next()) {
                (Some("0"), None) => false,
                (Some("1"), None) => true,
                _ => return Err(bad()),
            });
        }
        if flips.is_empty() || first - 1 + flips.len() != tape.len() {
            return Err("lap cadence must end at the last tape tick".into());
        }
        Ok(Self { tape, first, flips })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub(super) image: (u32, u32, u64),
    pub(super) flip: bool,
    pub(super) polls: u64,
}

pub(super) fn stats(frames: &[Frame]) -> String {
    let repeats = frames.iter().filter(|f| !f.flip).count();
    let longest = frames.split(|f| f.flip).map(|s| s.len()).max().unwrap_or(0);
    let fps = 33868800.0 / 571237.0 * (frames.len() - repeats) as f64 / frames.len() as f64;
    format!("repeats={repeats} longest={longest} fps={fps:.5}")
}

pub(super) fn compare(pilot: &Pilot, a: &[Frame], b: &[Frame]) -> Result<(String, String), String> {
    let n = pilot.flips.len();
    if a.len() != n || b.len() != n {
        return Err(format!(
            "expected {n} samples, got {} and {}",
            a.len(),
            b.len()
        ));
    }
    let mut csv = String::from("tick,mask,control_flip,trial_flip,control_polls,trial_polls,control_fnv,trial_fnv,same_image\n");
    let (mut exact, mut shifted, mut streak, mut longest) = (0, 0, 0, 0);
    let mut first = None;
    for i in 0..n {
        let tick = pilot.first + i;
        let (x, y) = (a[i], b[i]);
        let same = x.image == y.image;
        if same {
            exact += 1;
            streak = 0;
        } else {
            first.get_or_insert(tick);
            streak += 1;
            longest = longest.max(streak);
            if (i > 0 && a[i - 1].image == y.image) || (i + 1 < n && a[i + 1].image == y.image) {
                shifted += 1;
            }
        }
        writeln!(
            csv,
            "{tick},{:04x},{},{},{},{},{:016x},{:016x},{}",
            pilot.tape[tick - 1],
            x.flip as u8,
            y.flip as u8,
            x.polls,
            y.polls,
            x.image.2,
            y.image.2,
            same as u8
        )
        .unwrap();
    }
    let first = first.map_or_else(|| "none".into(), |t| t.to_string());
    let mut summary = format!("ticks={n} first={} last={}\ncontrol {}\ntrial {}\nexact={exact} off_by_one={shifted} first_mismatch={first} longest_mismatch={longest}\n",
        pilot.first, pilot.tape.len(), stats(a), stats(b));
    for width in [60, 300] {
        append_window(&mut summary, pilot.first, width, a, b);
    }
    Ok((csv, summary))
}

// A better lap average can hide a new stall. Compare at the same tape
// ticks, including the final window, retaining the earliest tie.
pub(super) fn append_window(
    out: &mut String,
    first: usize,
    width: usize,
    a: &[Frame],
    b: &[Frame],
) {
    if width == 0 || width > a.len() {
        return;
    }
    let mut control = 0i32;
    let mut trial = 0i32;
    let mut worst = (-1, 0);
    let mut loss = (0, 0);
    for i in 0..a.len() {
        control += i32::from(!a[i].flip);
        trial += i32::from(!b[i].flip);
        if i >= width {
            control -= i32::from(!a[i - width].flip);
            trial -= i32::from(!b[i - width].flip);
        }
        if i + 1 >= width {
            let start = first + i + 1 - width;
            if trial > worst.0 {
                worst = (trial, start);
            }
            if trial - control > loss.0 {
                loss = (trial - control, start);
            }
        }
    }
    let at = if loss.0 == 0 {
        "none".into()
    } else {
        loss.1.to_string()
    };
    writeln!(
        out,
        "window={width} trial_repeats={} first={} extra_repeats={} extra_first={at}",
        worst.0, worst.1, loss.0
    )
    .unwrap();
}
