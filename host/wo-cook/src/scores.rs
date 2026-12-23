//! The original's starting best-time tables, read from the user's game
//! executable: its high-score setup calls FillHighScores (five race times
//! in 60ths of a second, which it converts for PAL) and FillHighScoreNames
//! (five name strings) once per table, then stores each lap record.
//! Written as `data/best_times.rs` for the guest's progress module.

use crate::iso::Disc;

/// Tables: Venom's seven circuits, Rapier's, for races, then the same for
/// time trials.
const TABLES: usize = 28;
const ENTRIES: usize = 5;
/// Size of the original's table struct, and its lap record's offset.
const TABLE_BYTES: u32 = 64;
const LAP_OFFSET: u32 = 56;

pub struct Table {
    pub names: [[u8; 3]; ENTRIES],
    /// 30 Hz steps, the port's clock.
    pub times: [u32; ENTRIES],
    pub lap: u32,
}

struct Call {
    target: u32,
    args: [u32; ENTRIES + 1],
}

/// A straight-line walk of the executable's code: constants built with
/// lui/ori/addiu/addu, stack stores and calls (each after its delay slot).
/// Branches are not followed; the setup code is one long run.
fn walk(text: &[u8]) -> (Vec<(usize, Call)>, Vec<(usize, u32, u32)>) {
    let mut r = [0u32; 32];
    let mut stack = [0u32; 8];
    let mut calls = Vec::new();
    let mut stores = Vec::new();
    let word = |o: usize| u32::from_le_bytes([text[o], text[o + 1], text[o + 2], text[o + 3]]);
    let step = |w: u32, r: &mut [u32; 32], stack: &mut [u32; 8], stores: &mut Vec<(usize, u32, u32)>, o: usize| {
        let (op, rs, rt, rd) = (w >> 26, (w >> 21 & 31) as usize, (w >> 16 & 31) as usize, (w >> 11 & 31) as usize);
        let imm = w & 0xffff;
        let sx = imm as i16 as i32 as u32;
        match op {
            0x0f => r[rt] = imm << 16,
            0x0d => r[rt] = r[rs] | imm,
            0x09 => r[rt] = r[rs].wrapping_add(sx),
            0x00 if w & 63 == 0x21 || w & 63 == 0x25 => r[rd] = r[rs] | r[rt],
            0x2b if rs == 29 => {
                if sx < 32 && sx % 4 == 0 {
                    stack[sx as usize / 4] = r[rt];
                }
            }
            0x2b => stores.push((o, sx, r[rt])),
            _ => {}
        }
        r[0] = 0;
    };
    let mut o = 0;
    while o + 8 <= text.len() {
        let w = word(o);
        if w >> 26 == 0x03 {
            // The delay slot runs before the call.
            step(word(o + 4), &mut r, &mut stack, &mut stores, o + 4);
            let target = (w & 0x03ff_ffff) << 2;
            calls.push((o, Call { target, args: [r[4], r[5], r[6], r[7], stack[4], stack[5]] }));
            o += 8;
            continue;
        }
        step(w, &mut r, &mut stack, &mut stores, o);
        o += 4;
    }
    (calls, stores)
}

/// The first run of `TABLES` consecutive calls to one function whose
/// arguments after the first all pass `ok`.
fn run<'a>(calls: &'a [(usize, Call)], ok: impl Fn(u32) -> bool) -> Option<&'a [(usize, Call)]> {
    let mut i = 0;
    while i + TABLES <= calls.len() {
        let target = calls[i].1.target;
        let n = calls[i..].iter().take_while(|(_, c)| c.target == target && c.args[1..].iter().all(|&a| ok(a))).count();
        if n >= TABLES {
            return Some(&calls[i..i + TABLES]);
        }
        i += n.max(1);
    }
    None
}

pub fn cook(disc: &mut Disc) -> Result<Vec<Table>, String> {
    // The boot executable named by SYSTEM.CNF.
    let cnf = String::from_utf8_lossy(&disc.read("SYSTEM.CNF")?).into_owned();
    let boot = cnf
        .lines()
        .find_map(|l| l.trim().strip_prefix("BOOT"))
        .and_then(|l| l.split(['\\', ':']).last())
        .map(|p| p.trim().trim_end_matches(";1").to_string())
        .ok_or("SYSTEM.CNF names no boot executable")?;
    let exe = disc.read(&boot)?;
    if exe.len() < 2048 || &exe[..8] != b"PS-X EXE" {
        return Err(format!("{boot} is not a PS-X EXE"));
    }
    let load = u32::from_le_bytes([exe[0x18], exe[0x19], exe[0x1a], exe[0x1b]]);
    let text = &exe[2048..];
    let at = |addr: u32| addr.checked_sub(load).map(|o| o as usize).filter(|&o| o < text.len());
    let name = |addr: u32| -> Option<[u8; 3]> {
        let o = at(addr)?;
        let s: Vec<u8> = text[o..].iter().take(4).take_while(|&&c| c != 0).copied().collect();
        (!s.is_empty() && s.len() <= 3 && s.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())).then(|| {
            let mut n = [0u8; 3];
            n[..s.len()].copy_from_slice(&s);
            n
        })
    };
    let (calls, stores) = walk(text);
    let times = run(&calls, |a| (1000..60_000).contains(&a)).ok_or(format!("{boot}: no best-time setup found"))?;
    let names = run(&calls, |a| name(a).is_some()).ok_or(format!("{boot}: no best-time names found"))?;
    // The lap records: stores to each table's lap field, after the names.
    let after = names[TABLES - 1].0;
    let mut laps = [0u32; TABLES];
    for &(o, off, value) in stores.iter().filter(|&&(o, _, _)| o > after && o < after + 1024) {
        let _ = o;
        if off % TABLE_BYTES == LAP_OFFSET && (off / TABLE_BYTES) < TABLES as u32 && laps[(off / TABLE_BYTES) as usize] == 0 {
            laps[(off / TABLE_BYTES) as usize] = value;
        }
    }
    if laps.contains(&0) {
        return Err(format!("{boot}: a best-time lap record is missing"));
    }
    // Each executable keeps its tables in its own clock. The US disc holds
    // race times and lap records in plain 60ths of a second (retail shows
    // 15270 as 04:14.5); the PAL setup code converts the race times to 50ths
    // (and adds its 200) and stores lap records in 50ths. The port runs 30
    // steps a second.
    let us = boot == "SCUS_943.01";
    let lap_steps = |raw: u32| if us { raw / 2 } else { raw * 3 / 5 };
    let time_steps = |raw: u32| if us { raw / 2 } else { (raw / 60 * 50 + 200) * 3 / 5 };
    let mut out = Vec::with_capacity(TABLES);
    for i in 0..TABLES {
        let t = &times[i].1.args[1..];
        let n = &names[i].1.args[1..];
        let mut table = Table { names: [[0; 3]; ENTRIES], times: [0; ENTRIES], lap: lap_steps(laps[i]) };
        for k in 0..ENTRIES {
            table.times[k] = time_steps(t[k]);
            table.names[k] = name(n[k]).unwrap();
        }
        out.push(table);
    }
    println!("BEST TIMES: {TABLES} tables from {boot}");
    Ok(out)
}

/// The tables as Rust source.
pub fn source(tables: &[Table]) -> String {
    let mut s = String::from(
        "// Generated by host/wo-cook from the user's game executable.\n\
         /// The original's starting best-time tables: names, race times and\n\
         /// lap record in 30 Hz steps, in its order (Venom's circuits, then\n\
         /// Rapier's, for races, then the same for time trials).\n\
         pub const BEST_TIMES: [([[u8; 3]; 5], [u32; 5], u32); 28] = [\n",
    );
    for t in tables {
        let names: Vec<String> = t.names.iter().map(|n| format!("{n:?}")).collect();
        let times: Vec<String> = t.times.iter().map(|x| x.to_string()).collect();
        s += &format!("    ([{}], [{}], {}),\n", names.join(", "), times.join(", "), t.lap);
    }
    s += "];\n";
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(var: &str) -> Vec<Table> {
        let path = std::env::var(var).unwrap_or_else(|_| panic!("set {var} to the owner disc"));
        cook(&mut Disc::open(std::path::Path::new(&path)).unwrap()).unwrap()
    }

    /// Retail US shows Altima VII Venom's best race times as 04:14.5,
    /// 04:31.1, 04:49.5, 04:54.5 and 05:14.5 and its lap record as 01:22.5
    /// (tenths are steps / 3). The European disc's lap record reads 01:26.0.
    #[test]
    fn tables_read_in_each_regions_own_clock() {
        let us = &tables("WO_US_TEST_DISC")[0];
        let tenths = |steps: u32| steps / 3;
        assert_eq!(us.times.map(tenths), [2545, 2711, 2895, 2945, 3145]);
        assert_eq!(tenths(us.lap), 825);
        assert_eq!(tenths(tables("WO_ANGLE_TEST_DISC")[0].lap), 860);
    }
}
