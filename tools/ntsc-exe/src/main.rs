//! Reads the retail executables of two WipEout discs (read only) and
//! reports where region-dependent constants sit in each. The discs are
//! data, never copied into the repository: output goes to a path given on
//! the command line.
mod iso;
mod mips;

use std::path::Path;

/// A PS-X EXE payload and its load address.
struct Exe {
    base: u32,
    words: Vec<u32>,
    bytes: Vec<u8>,
}

impl Exe {
    fn load(path: &str) -> Result<Self, String> {
        let raw = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        if raw.len() < 2048 || &raw[..8] != b"PS-X EXE" {
            return Err(format!("{path}: not a PS-X EXE"));
        }
        let base = u32::from_le_bytes(raw[24..28].try_into().unwrap());
        let size = u32::from_le_bytes(raw[28..32].try_into().unwrap()) as usize;
        let bytes = raw[2048..2048 + size.min(raw.len() - 2048)].to_vec();
        let words = bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        Ok(Self { base, words, bytes })
    }

    fn word(&self, addr: u32) -> u32 {
        self.words[((addr - self.base) / 4) as usize]
    }

    fn index(&self, addr: u32) -> usize {
        ((addr - self.base) / 4) as usize
    }

    fn addr(&self, index: usize) -> u32 {
        self.base + index as u32 * 4
    }

    /// Address of the nearest preceding stack-frame prologue.
    fn function_start(&self, addr: u32) -> u32 {
        let mut i = self.index(addr);
        loop {
            let w = self.words[i];
            if w >> 16 == 0x27bd && (w & 0x8000) != 0 {
                return self.addr(i);
            }
            if i == 0 {
                return self.base;
            }
            i -= 1;
        }
    }
}

fn parse(s: &str) -> Result<u32, String> {
    let t = s.trim_start_matches("0x");
    u32::from_str_radix(t, 16).map_err(|e| format!("{s}: {e}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("ntsc-exe: {e}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["ls", cue, rest @ ..] => {
            let mut disc = iso::Disc::open(Path::new(cue))?;
            for (name, size, lba) in disc.list_dir(rest.first().copied().unwrap_or(""))? {
                println!("{name:20} {size:10} lba {lba}");
            }
            Ok(())
        }
        ["extract", cue, path, out] => {
            let mut disc = iso::Disc::open(Path::new(cue))?;
            let bytes = disc.read(path)?;
            std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))?;
            println!("{path}: {} bytes", bytes.len());
            Ok(())
        }
        // dis EXE START_HEX END_HEX
        ["dis", exe, start, end] => {
            let e = Exe::load(exe)?;
            let (s, t) = (parse(start)?, parse(end)?.min(e.base + e.bytes.len() as u32));
            let mut p = s;
            while p < t {
                let w = e.word(p);
                println!("{p:08x}  {w:08x}  {}", mips::disasm(w, p));
                p += 4;
            }
            Ok(())
        }
        // sites EXE VALUE... : instructions whose 16-bit immediate is VALUE
        ["sites", exe, values @ ..] => {
            let e = Exe::load(exe)?;
            let wanted: Vec<i32> =
                values.iter().map(|v| v.parse::<i32>().map_err(|x| x.to_string())).collect::<Result<_, _>>()?;
            for (i, &w) in e.words.iter().enumerate() {
                if let Some(v) = mips::imm_value(w) {
                    if wanted.contains(&v) {
                        let p = e.addr(i);
                        println!("{p:08x}  {w:08x}  {:<28} fn {:08x}", mips::disasm(w, p), e.function_start(p));
                    }
                }
            }
            Ok(())
        }
        // data EXE HEX_BYTES... : byte-pattern search (little endian as given)
        ["bytes", exe, pattern @ ..] => {
            let e = Exe::load(exe)?;
            let pat: Vec<u8> = pattern
                .iter()
                .map(|b| u8::from_str_radix(b.trim_start_matches("0x"), 16).map_err(|x| x.to_string()))
                .collect::<Result<_, _>>()?;
            for (i, win) in e.bytes.windows(pat.len()).enumerate() {
                if win == pat.as_slice() {
                    println!("{:08x}", e.base + i as u32);
                }
            }
            Ok(())
        }
        // pairs PAL US VALUE.. : each PAL site and its best US counterpart
        ["pairs", pal, us, values @ ..] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            let wanted: Vec<i32> =
                values.iter().map(|v| v.parse::<i32>().map_err(|x| x.to_string())).collect::<Result<_, _>>()?;
            for (i, &w) in p.words.iter().enumerate() {
                if mips::imm_value(w).is_some_and(|v| wanted.contains(&v)) {
                    let pa = p.addr(i);
                    let found = counterparts(&p, &u, i, 16, 2);
                    let ptxt = mips::disasm(w, pa);
                    match found.first() {
                        Some(&(score, q)) => {
                            let ua = u.addr(q);
                            let tie = found.get(1).filter(|x| x.0 == score).map_or("", |_| " TIE");
                            println!("{pa:08x} {ptxt:<26} -> {ua:08x} {:<26} [{score}/33{tie}] fn {:08x}", mips::disasm(u.words[q], ua), p.function_start(pa));
                        }
                        None => println!("{pa:08x} {ptxt:<26} -> none"),
                    }
                }
            }
            Ok(())
        }
        // diffall PAL US : whole-executable structural alignment, then every
        // literal and instruction-run difference between the two regions
        ["diffall", pal, us] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            diff_all(&p, &u);
            Ok(())
        }
        // funcs PAL US : per-function PAL/US difference summary
        ["funcs", pal, us] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            funcs(&p, &u);
            Ok(())
        }
        // region PAL US START END : how a PAL address range corresponds to US
        ["region", pal, us, start, end] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            region(&p, &u, parse(start)?, parse(end)?);
            Ok(())
        }
        // match PAL US PAL_ADDR RADIUS [TOP]: best structural windows in US
        ["match", pal, us, addr, radius, rest @ ..] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            let at = p.index(parse(addr)?);
            let r: usize = radius.parse().map_err(|e: std::num::ParseIntError| e.to_string())?;
            let top: usize = rest.first().map_or(5, |t| t.parse().unwrap_or(5));
            let lo = at.saturating_sub(r);
            let hi = (at + r + 1).min(p.words.len());
            let pat: Vec<u32> = p.words[lo..hi].iter().map(|&w| mips::skeleton(w)).collect();
            let mut scored: Vec<(usize, usize)> = Vec::new();
            for q in 0..u.words.len().saturating_sub(pat.len()) {
                let score = pat.iter().zip(&u.words[q..]).filter(|(&a, &b)| a == mips::skeleton(b)).count();
                if score * 2 > pat.len() {
                    scored.push((score, q));
                }
            }
            scored.sort_by(|x, y| y.cmp(x));
            for (score, q) in scored.into_iter().take(top) {
                let ua = u.addr(q + (at - lo));
                println!("score {score}/{}  US {ua:08x}  fn {:08x}", pat.len(), u.function_start(ua));
            }
            Ok(())
        }
        // align PAL PS PE US US_START US_END
        ["align", pal, ps, pe, us, uss, ue] => {
            let (p, u) = (Exe::load(pal)?, Exe::load(us)?);
            align(&p, parse(ps)?, parse(pe)?, &u, parse(uss)?, parse(ue)?);
            Ok(())
        }
        _ => Err("usage: ntsc-exe ls CUE [DIR] | extract CUE PATH OUT | dis EXE START END | sites EXE VALUE.. | bytes EXE HEX.. | match PAL US ADDR RADIUS [TOP] | align PAL PS PE US US UE".into()),
    }
}

/// Best matches in `u` for the window of words around index `at` in `p`:
/// (score, index in `u` of the word aligned with `at`).
fn counterparts(p: &Exe, u: &Exe, at: usize, radius: usize, top: usize) -> Vec<(usize, usize)> {
    let lo = at.saturating_sub(radius);
    let hi = (at + radius + 1).min(p.words.len());
    let pat: Vec<u32> = p.words[lo..hi].iter().map(|&w| mips::skeleton(w)).collect();
    let mut scored: Vec<(usize, usize)> = Vec::new();
    for q in 0..u.words.len().saturating_sub(pat.len()) {
        let score = pat.iter().zip(&u.words[q..]).filter(|(&a, &b)| a == mips::skeleton(b)).count();
        if score * 2 > pat.len() {
            scored.push((score, q + (at - lo)));
        }
    }
    scored.sort_by(|x, y| y.cmp(x));
    scored.truncate(top);
    scored
}

/// Longest-common-subsequence alignment on structural fingerprints; a
/// `*` marks aligned instructions whose literal differs.
fn align(p: &Exe, ps: u32, pe: u32, u: &Exe, us: u32, ue: u32) {
    let a: Vec<u32> = (ps..pe).step_by(4).map(|x| p.word(x)).collect();
    let b: Vec<u32> = (us..ue).step_by(4).map(|x| u.word(x)).collect();
    let (n, m) = (a.len(), b.len());
    let mut dp = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if mips::skeleton(a[i]) == mips::skeleton(b[j]) {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        let pa = ps + i as u32 * 4;
        let ua = us + j as u32 * 4;
        if i < n && j < m && mips::skeleton(a[i]) == mips::skeleton(b[j]) {
            let mark = if a[i] == b[j] { ' ' } else { '*' };
            println!("{mark} {pa:08x} {:<30} | {ua:08x} {}", mips::disasm(a[i], pa), mips::disasm(b[j], ua));
            i += 1;
            j += 1;
        } else if j >= m || (i < n && dp[i + 1][j] >= dp[i][j + 1]) {
            println!("< {pa:08x} {:<30} |", mips::disasm(a[i], pa));
            i += 1;
        } else {
            println!("> {:8} {:<30} | {ua:08x} {}", "", "", mips::disasm(b[j], ua));
            j += 1;
        }
    }
}

/// Pairs of (PAL word index, US word index) judged to be the same
/// instruction. Unique 8-word fingerprints anchor the alignment, the
/// longest monotonic run of them is kept, and gaps are filled by LCS.
fn align_all(p: &Exe, u: &Exe) -> Vec<(usize, usize)> {
    use std::collections::HashMap;
    const K: usize = 8;
    let sa: Vec<u32> = p.words.iter().map(|&w| mips::skeleton(w)).collect();
    let sb: Vec<u32> = u.words.iter().map(|&w| mips::skeleton(w)).collect();
    let key = |s: &[u32], i: usize| -> u64 {
        s[i..i + K].iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
    };
    let mut ca: HashMap<u64, (usize, u32)> = HashMap::new();
    for i in 0..sa.len() - K {
        let e = ca.entry(key(&sa, i)).or_insert((i, 0));
        e.1 += 1;
    }
    let mut cb: HashMap<u64, (usize, u32)> = HashMap::new();
    for j in 0..sb.len() - K {
        let e = cb.entry(key(&sb, j)).or_insert((j, 0));
        e.1 += 1;
    }
    let mut anchors: Vec<(usize, usize)> = ca
        .iter()
        .filter(|(_, v)| v.1 == 1)
        .filter_map(|(k, v)| cb.get(k).filter(|w| w.1 == 1).map(|w| (v.0, w.0)))
        .collect();
    anchors.sort();
    // longest increasing subsequence on the US index
    let mut tails: Vec<usize> = Vec::new(); // indices into anchors
    let mut prev = vec![usize::MAX; anchors.len()];
    for (n, &(_, j)) in anchors.iter().enumerate() {
        let pos = tails.partition_point(|&t| anchors[t].1 < j);
        if pos > 0 {
            prev[n] = tails[pos - 1];
        }
        if pos == tails.len() {
            tails.push(n);
        } else {
            tails[pos] = n;
        }
    }
    let mut chain = Vec::new();
    let mut at = *tails.last().unwrap_or(&usize::MAX);
    while at != usize::MAX {
        chain.push(anchors[at]);
        at = prev[at];
    }
    chain.reverse();
    // expand anchors into exact runs, then fill the gaps
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let (mut ci, mut cj) = (0usize, 0usize);
    let mut gaps: Vec<((usize, usize), (usize, usize))> = Vec::new();
    for &(ai, aj) in &chain {
        if ai < ci || aj < cj {
            continue;
        }
        gaps.push(((ci, ai), (cj, aj)));
        let mut n = 0;
        while ai + n < sa.len() && aj + n < sb.len() && sa[ai + n] == sb[aj + n] {
            pairs.push((ai + n, aj + n));
            n += 1;
        }
        ci = ai + n;
        cj = aj + n;
    }
    gaps.push(((ci, sa.len()), (cj, sb.len())));
    for ((a0, a1), (b0, b1)) in gaps {
        let (n, m) = (a1 - a0, b1 - b0);
        if n == 0 || m == 0 || n > 6000 || m > 6000 {
            continue;
        }
        let mut dp = vec![0u16; (n + 1) * (m + 1)];
        let w = m + 1;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if sa[a0 + i] == sb[b0 + j] {
                    dp[(i + 1) * w + j + 1] + 1
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if sa[a0 + i] == sb[b0 + j] {
                pairs.push((a0 + i, b0 + j));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.sort();
    pairs
}

fn diff_all(p: &Exe, u: &Exe) {
    let pairs = align_all(p, u);
    println!("aligned {} of {} PAL words ({} US words)", pairs.len(), p.words.len(), u.words.len());
    let mut last = (0usize, 0usize);
    let mut run_a: Vec<usize> = Vec::new();
    let mut run_b: Vec<usize> = Vec::new();
    let flush = |ra: &mut Vec<usize>, rb: &mut Vec<usize>| {
        if ra.is_empty() && rb.is_empty() {
            return;
        }
        let fa = ra.first().map(|&i| p.addr(i));
        println!("RUN  PAL {:08x}+{} words | US {:08x}+{} words  fn {:08x}",
            fa.unwrap_or(0), ra.len(), rb.first().map_or(0, |&j| u.addr(j)), rb.len(), fa.map_or(0, |a| p.function_start(a)));
        for &i in ra.iter().take(48) {
            println!("   - {:08x} {}", p.addr(i), mips::disasm(p.words[i], p.addr(i)));
        }
        for &j in rb.iter().take(48) {
            println!("   + {:08x} {}", u.addr(j), mips::disasm(u.words[j], u.addr(j)));
        }
        ra.clear();
        rb.clear();
    };
    for &(i, j) in &pairs {
        for k in last.0..i {
            run_a.push(k);
        }
        for k in last.1..j {
            run_b.push(k);
        }
        flush(&mut run_a, &mut run_b);
        let (a, b) = (p.words[i], u.words[j]);
        if a != b {
            let op = a >> 26;
            let imm_like = (8..=14).contains(&op) && op != 15
                || (op == 0 && (a & 63) < 4);
            if imm_like {
                println!("IMM  PAL {:08x} {:<28} | US {:08x} {:<28} fn {:08x}",
                    p.addr(i), mips::disasm(a, p.addr(i)), u.addr(j), mips::disasm(b, u.addr(j)), p.function_start(p.addr(i)));
            }
        }
        last = (i + 1, j + 1);
    }
}

/// Summarises how the PAL words in `[start, end)` correspond to US words:
/// the US range they land in, identical words, and every difference.
fn region(p: &Exe, u: &Exe, start: u32, end: u32) {
    let pairs = align_all(p, u);
    let (lo, hi) = (p.index(start), p.index(end));
    let inside: Vec<(usize, usize)> = pairs.iter().copied().filter(|&(i, _)| i >= lo && i < hi).collect();
    let Some(first) = inside.first() else {
        println!("no aligned words");
        return;
    };
    let last = inside.last().unwrap();
    println!(
        "PAL {:08x}..{:08x} ({} words): {} aligned, US {:08x}..{:08x}",
        start, end, hi - lo, inside.len(), u.addr(first.1), u.addr(last.1 + 1)
    );
    let mut same = 0;
    let mut prev: Option<(usize, usize)> = None;
    for &(i, j) in &inside {
        if let Some((pi, pj)) = prev {
            if i > pi + 1 || j > pj + 1 {
                println!("  gap: PAL {:08x}+{} words, US {:08x}+{} words", p.addr(pi + 1), i - pi - 1, u.addr(pj + 1), j - pj - 1);
            }
        }
        prev = Some((i, j));
        let (a, b) = (p.words[i], u.words[j]);
        if a == b {
            same += 1;
            continue;
        }
        let op = a >> 26;
        if matches!(op, 2 | 3 | 4..=7) || op == 1 {
            same += 1; // branch/jump target relocation only
            continue;
        }
        println!("  {:08x} {:<30} | {:08x} {}", p.addr(i), mips::disasm(a, p.addr(i)), u.addr(j), mips::disasm(b, u.addr(j)));
    }
    println!("  {} identical or relocated", same);
}

/// One line per PAL function that differs from its US counterpart in more
/// than relocation: literal changes (small constants and shifts), words
/// present on one side only, and words with no counterpart at all.
fn funcs(p: &Exe, u: &Exe) {
    let pairs = align_all(p, u);
    let mut map = vec![usize::MAX; p.words.len()];
    let mut taken = vec![false; u.words.len()];
    for &(i, j) in &pairs {
        map[i] = j;
        taken[j] = true;
    }
    // function boundaries by stack-frame prologue
    let mut starts: Vec<usize> = (0..p.words.len()).filter(|&i| p.words[i] >> 16 == 0x27bd && p.words[i] & 0x8000 != 0).collect();
    starts.push(p.words.len());
    println!("{:<9} {:>6} {:>8} {:>8} {:>9}  literal diffs (PAL->US)", "PAL fn", "words", "PAL-only", "US-only", "literals");
    for w in starts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let pal_only = (a..b).filter(|&i| map[i] == usize::MAX).count();
        // US words inside the matched span that nothing in PAL claims
        let mapped: Vec<usize> = (a..b).filter(|&i| map[i] != usize::MAX).map(|i| map[i]).collect();
        let us_only = match (mapped.first(), mapped.last()) {
            (Some(&f), Some(&l)) if l >= f => (f..=l).filter(|&j| !taken[j]).count(),
            _ => 0,
        };
        let mut lits = Vec::new();
        for i in a..b {
            let j = map[i];
            if j == usize::MAX || p.words[i] == u.words[j] {
                continue;
            }
            let (x, y) = (p.words[i], u.words[j]);
            let small = |v: Option<i32>| v.is_some_and(|n| n.abs() < 0x2000);
            let shift = x >> 26 == 0 && x & 63 < 4;
            if (small(mips::imm_value(x)) && small(mips::imm_value(y))) || shift {
                lits.push(format!("{:08x}:{}->{}", p.addr(i), mips::disasm(x, p.addr(i)), mips::disasm(y, u.addr(j))));
            }
        }
        if pal_only > 0 || us_only > 0 || !lits.is_empty() {
            let shown: Vec<String> = lits.iter().take(3).cloned().collect();
            println!("{:08x}  {:>6} {:>8} {:>8} {:>9}  {}", p.addr(a), b - a, pal_only, us_only, lits.len(), shown.join(" ; "));
        }
    }
}
