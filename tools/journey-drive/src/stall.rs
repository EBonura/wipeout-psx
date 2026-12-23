//! Per-instruction CPU cycle attribution while racing (`WO_STALL=PATH`).
//!
//! The same counters as the frontend's `--stall-pc-log` (instructions, issue, RAM load, the
//! `$sp` part of RAM load, RAM store, MMIO, I-cache refill, uncached fetch, GTE busy, mul/div
//! interlock, other), keyed by instruction word, but written once per bucket of route ticks
//! (`WO_STALL_BUCKET`, default 30) so a slow stretch of a lap can be summed on its own.
//! Rows: `bucket_tick,pc,` then the eleven counters; a bucket's rows cover the ticks from
//! `bucket_tick` up to the next bucket's.
//!
//! A shadow call stack (pushed at every linking jump once its delay slot has run, popped
//! when execution reaches the saved return address) also gives inclusive costs: `PATH.incl`
//! has the same columns keyed by function entry, each instruction charged once to every
//! distinct function on the stack at the time.
use emulator_core::CpuCycleProfileSnapshot;
use std::io::Write;

pub const COUNTERS: usize = 11;
const RAM_WORDS: usize = 2 * 1024 * 1024 / 4;
const DEPTH: usize = 48;

struct Table {
    rows: Vec<[u64; COUNTERS]>,
    touched: Vec<u32>,
}

impl Table {
    fn new() -> Table {
        Table { rows: vec![[0; COUNTERS]; RAM_WORDS], touched: Vec::new() }
    }

    #[inline]
    fn add(&mut self, i: usize, add: &[u64; COUNTERS]) {
        let row = &mut self.rows[i];
        if row[0] == 0 {
            self.touched.push(i as u32);
        }
        for (r, a) in row.iter_mut().zip(add) {
            *r += a;
        }
    }

    fn flush(&mut self, out: &mut impl Write, start: u64) -> Result<(), String> {
        self.touched.sort_unstable();
        for &i in &self.touched {
            let row = &mut self.rows[i as usize];
            let mut line = format!("{start},0x{:08x}", 0x8000_0000u32 | (i << 2));
            for v in row.iter() {
                line.push(',');
                line.push_str(&v.to_string());
            }
            writeln!(out, "{line}").map_err(|e| e.to_string())?;
            *row = [0; COUNTERS];
        }
        self.touched.clear();
        Ok(())
    }
}

fn index(pc: u32) -> usize {
    // Outside main RAM (none expected on a fast-booted disc) folds into word 0.
    let physical = pc & 0x1fff_ffff;
    if physical < 0x80_0000 {
        ((physical & 0x1f_ffff) >> 2) as usize
    } else {
        0
    }
}

pub struct Stall {
    own: Table,
    incl: Table,
    /// (return address, function entry)
    stack: Vec<(u32, u32)>,
    /// A linking jump ran; its return address once the delay slot has run too.
    pending: Option<u32>,
    pub last: CpuCycleProfileSnapshot,
    out: std::io::BufWriter<std::fs::File>,
    out_incl: std::io::BufWriter<std::fs::File>,
    pub bucket: u64,
    pub bucket_start: Option<u64>,
    /// Present waits (`WO_WAIT=lo-hi,...`, hex): cycles there are idle, not frame work.
    waits: Vec<(u32, u32)>,
    /// Cycles since the last mark, all and in waits.
    pub since: (u64, u64),
    /// World drawing (`WO_RENDER=entry,...`, hex function entries): cycles under any of them
    /// since the last mark.
    render: Vec<u32>,
    pub render_since: u64,
}

const HEADER: &str = "bucket_tick,pc,instructions,issue,ram_load,stack_ram_load,ram_store,mmio,icache,uncached,gte,muldiv,other";

impl Stall {
    pub fn create(path: &str) -> Result<Stall, String> {
        let open = |p: &str| -> Result<std::io::BufWriter<std::fs::File>, String> {
            let mut w = std::io::BufWriter::new(std::fs::File::create(p).map_err(|e| format!("{p}: {e}"))?);
            writeln!(w, "{HEADER}").map_err(|e| e.to_string())?;
            Ok(w)
        };
        let bucket = std::env::var("WO_STALL_BUCKET").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
        Ok(Stall { own: Table::new(), incl: Table::new(), stack: Vec::new(), pending: None, last: CpuCycleProfileSnapshot::default(), out: open(path)?, out_incl: open(&format!("{path}.incl"))?, bucket, bucket_start: None, waits: std::env::var("WO_WAIT").unwrap_or_default().split(',').filter_map(|r| { let (a, b) = r.split_once('-')?; Some((u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?)) }).collect(), since: (0, 0), render: std::env::var("WO_RENDER").unwrap_or_default().split(',').filter_map(|v| u32::from_str_radix(v, 16).ok()).collect(), render_since: 0 })
    }

    /// The instruction `word` at `pc` retired, the profile now reads `now` and `next` is the
    /// PC that runs next.
    #[inline]
    pub fn record(&mut self, pc: u32, word: u32, now: CpuCycleProfileSnapshot, next: u32) {
        // Returned: pop to the frame whose return address this is.
        if let Some(k) = self.stack.iter().rposition(|f| f.0 == pc) {
            if self.stack.len() - k <= 4 {
                self.stack.truncate(k);
            }
        }
        let d = now.delta_since(self.last);
        self.last = now;
        let add = [1, d.issue_cycles, d.ram_load_stall_cycles, d.stack_ram_load_stall_cycles, d.ram_store_stall_cycles, d.mmio_stall_cycles, d.icache_refill_stall_cycles, d.uncached_fetch_stall_cycles, d.gte_busy_stall_cycles, d.muldiv_interlock_stall_cycles, d.other_stall_cycles];
        self.own.add(index(pc), &add);
        let cycles = add[1..].iter().sum::<u64>() - add[3];
        self.since.0 += cycles;
        if self.waits.iter().any(|w| (w.0..w.1).contains(&pc)) {
            self.since.1 += cycles;
        }
        if !self.render.is_empty() && self.stack.iter().any(|f| self.render.contains(&f.1)) {
            self.render_since += cycles;
        }
        let n = self.stack.len();
        for j in 0..n {
            let e = self.stack[j].1;
            // Recursion: charge each function once.
            if self.stack[j + 1..].iter().all(|f| f.1 != e) {
                self.incl.add(index(e), &add);
            }
        }
        if let Some(ret) = self.pending {
            if pc.wrapping_add(4) == ret {
                self.pending = None;
                if self.stack.len() >= DEPTH {
                    self.stack.remove(0);
                }
                self.stack.push((ret, next));
            }
        }
        let op = word >> 26;
        let links = op == 3 || (op == 0 && word & 0x3f == 9) || (op == 1 && (word >> 16) & 0x1e == 0x10);
        if links {
            self.pending = Some(pc.wrapping_add(8));
        }
    }

    /// Write the open bucket's rows and start a new one at `tick`.
    pub fn flush(&mut self, tick: u64) -> Result<(), String> {
        if let Some(start) = self.bucket_start {
            self.own.flush(&mut self.out, start)?;
            self.incl.flush(&mut self.out_incl, start)?;
        }
        self.bucket_start = Some(tick);
        self.out.flush().map_err(|e| e.to_string())?;
        self.out_incl.flush().map_err(|e| e.to_string())
    }
}

/// `journey-drive stallsum MAP CSV`: a `WO_STALL` table's cycles (every counter but the
/// instruction count), instructions and I-cache refill cycles summed per function of the linker map, largest first.
pub fn summarise(args: &[String]) -> Result<(), String> {
    let [map, csv] = args else { return Err("usage: journey-drive stallsum MAP CSV".into()) };
    let map = std::fs::read_to_string(map).map_err(|e| format!("{map}: {e}"))?;
    let mut syms: Vec<(u32, u32, String)> = Vec::new();
    for line in map.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 || f[3] != "1" || !f[0].starts_with("800") {
            continue;
        }
        let (Ok(a), Ok(s)) = (u32::from_str_radix(f[0], 16), u32::from_str_radix(f[2], 16)) else { continue };
        if s == 0 {
            continue;
        }
        syms.push((a, s, f[4..].join(" ")));
    }
    syms.sort();
    let text = std::fs::read_to_string(csv).map_err(|e| format!("{csv}: {e}"))?;
    let mut sums: std::collections::HashMap<&str, (u64, u64, u64)> = std::collections::HashMap::new();
    let mut total = (0u64, 0u64, 0u64);
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        let Ok(pc) = u32::from_str_radix(f[1].trim_start_matches("0x"), 16) else { continue };
        let ins: u64 = f[2].parse().unwrap_or(0);
        let cyc: u64 = f[3..].iter().map(|v| v.parse::<u64>().unwrap_or(0)).sum();
        let i = syms.partition_point(|s| s.0 <= pc);
        let name = if i > 0 && pc < syms[i - 1].0 + syms[i - 1].1 { syms[i - 1].2.as_str() } else { "?" };
        let e = sums.entry(name).or_default();
        e.0 += cyc;
        e.1 += ins;
        let icache: u64 = f[8].parse().unwrap_or(0);
        e.2 += icache;
        total.0 += cyc;
        total.1 += ins;
        total.2 += icache;
    }
    let mut rows: Vec<_> = sums.into_iter().collect();
    rows.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("{}\t{}\t{}\tTOTAL", total.0, total.1, total.2);
    for (name, (c, i, ic)) in rows {
        println!("{c}\t{i}\t{ic}\t{name}");
    }
    Ok(())
}
