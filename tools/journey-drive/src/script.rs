//! Script runner: boot, ordinary presses, screenshots, RAM checks, race autopilot.
use crate::autopilot::{self, Params};
use crate::machine::Machine;
use crate::png;
use crate::world::World;
use emulator_core::button;
use emulator_core::pad::MemcardEventKind;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

struct RaceOut {
    finished: bool,
    ticks: u64,
    rank: u8,
    total: i32,
    max_lap: i32,
}

struct Run {
    tick_log: Option<std::io::BufWriter<std::fs::File>>,
    snap: Option<(Vec<u8>, u64)>,
    m: Machine,
    out: PathBuf,
    tape: Vec<u16>,
    syms: HashMap<String, u32>,
    log: String,
    failed: bool,
    /// Port 2's buttons while a second pad is attached (`pad2 on`).
    pad2: Option<u16>,
    /// Log each change of the pads' vibration motors (`motorlog on`): (small on, big strength) of ports 1 and 2.
    motors: Option<[(bool, u8); 2]>,
    gp: Option<crate::gpstat::GpStat>,
    gp_armed: bool,
    race_stop: i32,
    race_laps: Option<i32>,
    race_every: u64,
    /// Route ticks at which a race also saves a screenshot (`at=t1/t2/...`),
    /// for before and after frames at the same poses.
    race_at: Vec<u64>,
    vlog: Option<String>,
    /// wo-fix (local): the human ship is racing (hole accounting runs only then).
    racing_now: bool,
    /// wo-fix (local): per displayed race frame: tick, hole px, thin cracks, wide gaps, wide px, oversize prims so far.
    hole_frames: Vec<(u64, u32, u32, u32, u32, u64, u32)>,
    hole_pngs: u32,
    /// wo-fix (local, WO_STALL): per displayed race frame: tick, CPU work since the last flip, present waits.
    frame_work: Vec<(u64, u64, u64, u64, u64, u64)>,
    /// The GPU's summed GP0 command cycles at the last flip.
    gpu_mark: u64,
    /// wo-fix (local): GPU time and overdraw per displayed race frame (`gpuprof`).
    gpuprof: Option<crate::gpuprof::GpuProf>,
}

fn parse_buttons(s: &str) -> Result<u16, String> {
    let mut m = 0;
    for part in s.split('+') {
        m |= match part {
            "none" => 0,
            "cross" => button::CROSS,
            "circle" => button::CIRCLE,
            "square" => button::SQUARE,
            "triangle" => button::TRIANGLE,
            "start" => button::START,
            "select" => button::SELECT,
            "up" => button::UP,
            "down" => button::DOWN,
            "left" => button::LEFT,
            "right" => button::RIGHT,
            "l1" => button::L1,
            "r1" => button::R1,
            "l2" => button::L2,
            "r2" => button::R2,
            other => return Err(format!("unknown button {other}")),
        };
    }
    Ok(m)
}

fn load_syms(map: &Path) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    let text = std::fs::read_to_string(map).unwrap_or_default();
    for line in text.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() == 5 && (t[4].starts_with("wipeout_psx::") || t[4].starts_with("__psx_rt_fault")) {
            if let Ok(a) = u32::from_str_radix(t[0], 16) {
                out.entry(t[4].to_string()).or_insert(a);
            }
        }
    }
    out
}

fn set_param(p: &mut Params, k: &str, v: &str) -> Result<(), String> {
    let f = |v: &str| v.parse::<f64>().map_err(|e| format!("{k}={v}: {e}"));
    match k {
        "look" => p.look = f(v)?,
        "lookv" => p.look_speed = f(v)?,
        "far" => p.look_far = f(v)? as u32,
        "gain" => p.gain = f(v)?,
        "berr" => p.brake_err = f(v)?,
        "bfar" => p.brake_far = f(v)?,
        "bspeed" => p.brake_speed = f(v)?,
        "lat" => p.lat_gain = f(v)?,
        "pred" => p.pred = f(v)?,
        "margin" => p.margin = f(v)?,
        "coast" => p.coast_far = f(v)?,
        "pad" => p.pad_look = f(v)? as u32,
        "mpc" => p.mpc = f(v)? != 0.0,
        "humans" => p.humans = f(v)? as u8,
        "swap" => p.swap = f(v)? != 0.0,
        "fire" => p.fire = f(v)? as u32,
        "chase" => p.chase = f(v)? as u32,
        "arms" => p.arms = f(v)? as u32,
        "wild" => p.wild = f(v)? as u32,
        "minelog" => p.minelog = f(v)? != 0.0,
        "veer" => {
            // START:TICKS:left|right
            let t: Vec<&str> = v.split(':').collect();
            if t.len() != 3 || !matches!(t[2], "left" | "right") {
                return Err(format!("{k}={v}: expected START:TICKS:left|right"));
            }
            let n = |s: &str| s.parse::<u64>().map_err(|e| format!("{k}={v}: {e}"));
            p.veer = Some((n(t[0])?, n(t[1])?, t[2] == "left"));
        }
        "shots" => p.shots = v.split(':').map(|t| t.parse::<u64>().map_err(|e| format!("{k}={v}: {e}"))).collect::<Result<_, _>>()?,
        _ => return Err(format!("unknown param {k}")),
    }
    Ok(())
}

fn num(s: &str) -> Result<i64, String> {
    if let Some(h) = s.strip_prefix("0x") {
        i64::from_str_radix(h, 16).map_err(|e| format!("{s}: {e}"))
    } else {
        s.parse::<i64>().map_err(|e| format!("{s}: {e}"))
    }
}

impl Run {
    fn tick(&mut self, mask: u16) -> Result<(), String> {
        self.m.set_pad(mask);
        if let Some(p2) = self.pad2 {
            self.m.set_pad2(p2);
        }
        self.tape.push(mask);
        if self.m.stall.is_some() && self.racing_now != self.m.stall_active {
            let now = self.m.cpu.cpu_cycle_profile();
            let tick = self.m.ticks;
            let s = self.m.stall.as_mut().unwrap();
            s.flush(tick)?;
            s.last = now;
            self.m.stall_active = self.racing_now;
        }
        let r = self.m.tick();
        if self.m.stall_active {
            let tick = self.m.ticks;
            let s = self.m.stall.as_mut().unwrap();
            if s.bucket_start.map_or(true, |b| tick - b >= s.bucket) {
                s.flush(tick)?;
            }
        }
        if self.vlog.is_some() {
            let env = self.m.bus.spu.voice_envelope_levels();
            let (_, voiced) = self.m.bus.spu.voice_debug_counts();
            let mut line = format!("{}", self.m.ticks);
            for v in 0..24u32 {
                let a = 0x1f80_1c00 + v * 16;
                let _ = write!(line, ",{},{},{},{}", env[v as usize], self.m.bus.spu.read16(a) as i16, self.m.bus.spu.read16(a + 2) as i16, voiced[v as usize]);
            }
            let _ = write!(line, ",{},{}", self.m.bus.spu.read16(0x1f80_1d80) as i16, self.m.bus.spu.read16(0x1f80_1db0) as i16);
            let s = self.vlog.as_mut().unwrap();
            s.push_str(&line);
            s.push('\n');
        }
        if self.gp_armed {
            let log = self.m.bus.gpu.drain_completed_cmd_log();
            if let Some(g) = self.gp.as_mut() {
                g.frames += 1;
                for e in &log {
                    g.packet(e.opcode, e.fifo.as_slice());
                    g.coverage(e.opcode, e.fifo.as_slice());
                }
                if let Some(p) = self.gpuprof.as_mut() {
                    if self.racing_now { p.push(self.m.ticks, &log) } else { p.reset() }
                }
                let a = self.m.bus.gpu.display_area();
                if (a.x, a.y) != g.last_disp {
                    g.flips += 1;
                    g.last_disp = (a.x, a.y);
                    if self.racing_now {
                        let (w, h) = (a.width as u32, a.height as u32);
                        if let Some(holes) = g.holes(a.x as u32, a.y as u32, w, h) {
                            let (thin, wide, wide_px) = crate::gpstat::components(&holes, w, h);
                            let dvis = g.dropped_visible(a.x as u32, a.y as u32, w, h);
                            self.hole_frames.push((self.m.ticks, holes.len() as u32, thin, wide, wide_px, g.gpu_dropped, dvis));
                            if let Some(((all, wait), render)) = self.m.stall.as_mut().map(|s| (core::mem::take(&mut s.since), core::mem::take(&mut s.render_since))) {
                                let gpu: u64 = self.m.bus.gpu.gp0_timing_histogram().iter().sum();
                                let (rgba, _, _) = self.m.display();
                                let hash = crate::machine::image_hash(&rgba);
                                self.frame_work.push((self.m.ticks, all - wait, wait, gpu.wrapping_sub(self.gpu_mark), hash, render));
                                self.gpu_mark = gpu;
                            }
                            if !holes.is_empty() && self.hole_pngs < 60 && self.hole_frames.iter().rev().nth(1).map_or(true, |p| p.1 == 0 || self.m.ticks % 30 == 0) {
                                self.hole_pngs += 1;
                                let (rgba, pw, ph) = self.m.display();
                                let mut m = rgba.clone();
                                for &(x, y) in &holes {
                                    let i = ((y * pw + x) * 4) as usize;
                                    if x < pw && y < ph && i + 3 < m.len() { m[i] = 255; m[i + 1] = 0; m[i + 2] = 255; }
                                }
                                let _ = crate::png::write(&self.out.join(format!("hf-t{}.png", self.m.ticks)), pw, ph, &m);
                                let _ = crate::png::write(&self.out.join(format!("hf-t{}-plain.png", self.m.ticks)), pw, ph, &rgba);
                            }
                        }
                    }
                }
            }
        }
        if let Some(last) = self.motors {
            let now = [self.m.bus.port1_motor_state(), self.m.bus.port2_motor_state()];
            if now != last {
                self.motors = Some(now);
                self.say(format!("motors tick={} port1={:?} port2={:?}", self.m.ticks, now[0], now[1]));
            }
        }
        if self.tick_log.is_some() {
            let _ = writeln!(self.tick_log.as_mut().unwrap(), "{},{}", self.m.ticks, self.m.bus.port1_completed_polls());
        }
        r
    }

    fn wait(&mut self, n: u32) -> Result<(), String> {
        for _ in 0..n {
            self.tick(0)?;
        }
        Ok(())
    }

    /// Card reads and writes begun on port 1 since the card was plugged in.
    fn card_commands(&self) -> (u32, u32) {
        self.m.bus.port1_memcard_command_histogram().map_or((0, 0), |h| (h[0x52], h[0x57]))
    }

    fn card_bytes(&self) -> Option<Vec<u8>> {
        self.m.bus.sio0().port1().memcard().map(|c| c.as_bytes().to_vec())
    }

    /// Ticks (one per vblank) from the first card command after pressing
    /// `mask` to the last. A second without one ends it. The first write saves
    /// the picture NAME-write, and NAME-card.mcd holds what the card ends
    /// with. `pull` takes the card out as that many writes have begun. `drop`
    /// undoes that write once the card has acknowledged it, as a card that
    /// accepts a frame and does not keep it.
    fn card_time(&mut self, name: &str, max: u32, mask: u16, pull: Option<u32>, mut drop: Option<u32>) -> Result<(), String> {
        let start = self.card_commands();
        let (mut before, mut first, mut last, mut wrote) = (start, None, 0, false);
        let mut old = self.card_bytes().ok_or("no card")?;
        for i in 0..max {
            self.tick(if i < 4 { mask } else { 0 })?;
            let now = self.card_commands();
            let bytes = self.card_bytes().ok_or("no card")?;
            if now != before {
                first.get_or_insert(self.m.ticks);
                last = self.m.ticks;
                before = now;
            }
            let writes = now.1 - start.1;
            if writes != 0 && !wrote {
                wrote = true;
                self.shot(&format!("{name}-write"))?;
            }
            if pull.is_some_and(|n| writes >= n) {
                std::fs::write(self.out.join(format!("{name}-card.mcd")), bytes).map_err(|e| e.to_string())?;
                self.m.bus.detach_memcard_port1();
                self.say(format!("cardtime {name}: pulled at write {writes} tick={}", self.m.ticks));
                return Ok(());
            }
            if bytes != old {
                let ended = self.m.bus.port1_memcard_recent_events().last().is_some_and(|e| e.kind == MemcardEventKind::End);
                if drop.is_some_and(|n| writes >= n) {
                    // Not before the acknowledgement, or the game would see a refused write.
                    if ended {
                        self.m.bus.replace_memcard_port1_contents(&old);
                        let frame = bytes.iter().zip(&old).position(|(a, b)| a != b).unwrap() / 128;
                        self.say(format!("cardtime {name}: dropped write {writes}, frame {frame}, tick={}", self.m.ticks));
                        drop = None;
                    }
                } else {
                    old = bytes;
                }
            }
            if first.is_some() && self.m.ticks - last > 60 {
                break;
            }
        }
        let first = first.ok_or("no card command")?;
        if drop.is_some() {
            return Err("no write was dropped".into());
        }
        std::fs::write(self.out.join(format!("{name}-card.mcd")), self.card_bytes().ok_or("no card")?).map_err(|e| e.to_string())?;
        self.say(format!(
            "cardtime {name}: ticks={} reads={} writes={} from {first} to {last}",
            last - first + 1,
            before.0 - start.0,
            before.1 - start.1
        ));
        Ok(())
    }

    fn press(&mut self, mask: u16, hold: u32) -> Result<(), String> {
        for _ in 0..hold {
            self.tick(mask)?;
        }
        Ok(())
    }

    fn shot(&mut self, name: &str) -> Result<(), String> {
        let (rgba, w, h) = self.m.display();
        let p = self.out.join(format!("{name}.png"));
        png::write(&p, w, h, &rgba).map_err(|e| e.to_string())?;
        let hsh = crate::machine::image_hash(&rgba);
        self.say(format!("shot {name} tick={} polls={} {w}x{h} fnv={hsh:016x}", self.m.ticks, self.m.bus.port1_completed_polls()));
        if let Some(g) = self.gp.as_ref() {
            let area = self.m.bus.gpu.display_area();
            let dv = g.dropped_visible_px(area.x as u32, area.y as u32, w, h);
            if !dv.is_empty() {
                let mut m = rgba.clone();
                for &(x, y) in &dv {
                    let i = ((y * w + x) * 4) as usize;
                    if i + 3 < m.len() {
                        m[i] = 0;
                        m[i + 1] = 255;
                        m[i + 2] = 255;
                    }
                }
                png::write(&self.out.join(format!("{name}-dropped.png")), w, h, &m).map_err(|e| e.to_string())?;
                let mut l = String::from("seq,opcode,corners\n");
                for (sq, op, v) in &g.drops {
                    let _ = writeln!(l, "{sq},{op:02x},{v:?}");
                }
                std::fs::write(self.out.join(format!("{name}-drops.csv")), l).map_err(|e| e.to_string())?;
            }
            if let Some(holes) = g.holes(area.x as u32, area.y as u32, w, h) {
                let msg = format!("holes {name} tick={} count={} dropped_total={} dropped_visible_px={}", self.m.ticks, holes.len(), g.gpu_dropped, g.dropped_visible(area.x as u32, area.y as u32, w, h));
                if !holes.is_empty() {
                    let mut m = rgba.clone();
                    for &(x, y) in &holes {
                        let i = ((y * w + x) * 4) as usize;
                        if i + 3 < m.len() {
                            m[i] = 255;
                            m[i + 1] = 0;
                            m[i + 2] = 255;
                        }
                    }
                    png::write(&self.out.join(format!("{name}-holes.png")), w, h, &m).map_err(|e| e.to_string())?;
                    if let Some(csv) = g.draws_csv(area.x as u32, area.y as u32, &holes) {
                        std::fs::write(self.out.join(format!("{name}-draws.csv")), csv).map_err(|e| e.to_string())?;
                    }
                    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
                    for &(x, y) in &holes {
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x);
                        y1 = y1.max(y);
                    }
                    self.say(format!("{msg} bbox={x0},{y0}..{x1},{y1}"));
                } else {
                    self.say(msg);
                }
            }
        }
        if self.motors.is_some() {
            self.say(format!("pads port1={:?} port2={:?}", self.m.bus.port1_pad_mode(), self.m.bus.port2_pad_mode()));
        }
        Ok(())
    }

    fn say(&mut self, s: String) {
        println!("{s}");
        let _ = writeln!(self.log, "{s}");
    }

    fn addr(&self, sym: &str, off: u32) -> Result<u32, String> {
        if let Some(h) = sym.strip_prefix("0x") {
            return Ok(u32::from_str_radix(h, 16).map_err(|e| e.to_string())? + off);
        }
        self.syms.get(sym).map(|a| a + off).ok_or_else(|| format!("unknown symbol {sym}"))
    }

    fn peek(&self, addr: u32, len: usize) -> Vec<u8> {
        let o = (addr & 0x1F_FFFF) as usize;
        self.m.ram()[o..o + len].to_vec()
    }

    fn peek_le(&self, addr: u32, len: usize) -> i64 {
        let b = self.peek(addr, len);
        b.iter().rev().fold(0i64, |a, &x| (a << 8) | x as i64)
    }

    fn load_track(&self) -> Option<Vec<u32>> {
        let base = *self.syms.get("wipeout_psx::loader::TRACK_BUF")? as usize & 0x1F_FFFF;
        let ram = self.m.ram();
        let probe = &ram[base..base + 128];
        let magic: [u8; 4] = probe[0..4].try_into().unwrap();
        if magic != wo_format::TRACK_MAGIC {
            return None;
        }
        // SAFETY: Header is plain data, 128 bytes, and the copy below is 4-aligned.
        let mut hdr_words = [0u32; 32];
        for (i, w) in hdr_words.iter_mut().enumerate() {
            *w = u32::from_le_bytes(probe[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let hdr = unsafe { &*(hdr_words.as_ptr() as *const wo_format::Header) };
        let len = hdr.total_len as usize;
        if len < 128 || len > 0x3a800 {
            return None;
        }
        let mut words = vec![0u32; len.div_ceil(4)];
        let dst = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, len) };
        dst.copy_from_slice(&ram[base..base + len]);
        Some(words)
    }

    /// Drive a race with ordinary pad input until the player's third lap completes.
    fn race(&mut self, name: &str, max: u32, params: &Params, pre_cross: bool, lap_goal: Option<i32>, quiet: bool) -> Result<RaceOut, String> {
        let mut cadence = String::from("tick,section,lap,flipped\n");
        self.racing_now = false;
        let mut csv = String::from("tick,sec,section,total,lap,max_lap,rank,speed,thrust,posx,posy,posz,hdg,angvel,err,errfar,mask,flags,ai_best_total,ai_ahead\n");
        let start_tick = self.m.ticks;
        let mut cands: Vec<(usize, Option<([i32; 3], i32, i32)>, u32)> = Vec::new();
        let mut live: Option<usize> = None;
        let mut track_words: Option<Vec<u32>> = None;
        let mut world_track: Option<Box<wo_format::Track<'static>>> = None;
        let mut finished = false;
        let mut finished_tick = 0u64;
        let mut best_rank = 0u8;
        let mut stuck = 0u32;
        let mut stuck_max = 0u32;
        let mut last_sec = 0u16;
        let mut idx = 0u32;
        let mut last_total = 0i32;
        let mut road: Option<crate::mpc::Road> = None;
        let mut mpc_mask = 0u16;
        let mut mpc_mask2 = 0u16;
        let mut last_max_lap = -1i32;
        let mut last_state: Option<([i32; 3], i32, i32)> = None;
        let mut still = 0u32;
        let mut last_mines: Vec<u8> = Vec::new();
        let (mut wild, mut wild_until, mut wild_mask) = (params.wild, 0u64, None);
        while self.m.ticks - start_tick < max as u64 {
            let mut mask = 0u16;
            if live.is_none() && self.m.ticks % 4 == 0 {
                let found = autopilot::scan_fleets(self.m.ram(), params.humans);
                let mut next: Vec<(usize, Option<([i32; 3], i32, i32)>, u32)> = Vec::new();
                for b in found {
                    // A fresh race only: the previous race's fleet (max_lap 3) can still sit in RAM, and
                    // a popped stack frame of it keeps its pilots and teams while newer frames scribble
                    // over the rest (a speed below zero, a lap far out of range), which also changes
                    // every step. A live fleet has laps -1 to 2 and a speed and thrust of zero or more.
                    let h = autopilot::human(self.m.ram(), b).filter(|(_, s)| (-1..3).contains(&s.max_lap) && s.speed >= 0 && s.thrust_mag >= 0).map(|(_, s)| (s.pos, s.update_timer, s.speed));
                    let (prev, mut changes) = cands.iter().find(|c| c.0 == b).map(|c| (c.1, c.2)).unwrap_or((None, 0));
                    if let (Some(p), Some(n)) = (prev, h) {
                        if p != n {
                            changes += 1;
                        }
                    }
                    next.push((b, h, changes));
                }
                cands = next;
                // The live fleet changes every step; stale copies change once at most.
                if let Some(best) = cands.iter().filter(|c| c.2 >= 5).max_by_key(|c| c.2) {
                    live = Some(best.0);
                    self.say(format!("race {name}: locked fleet base {:#x} at tick {} ({} candidates: {:?})", best.0, self.m.ticks, cands.len(), cands.iter().map(|c| (c.0, c.2)).collect::<Vec<_>>()));
                    track_words = self.load_track();
                    if track_words.is_none() {
                        live = None;
                    }
                }
            }
            if let (Some(b), Some(words)) = (live, track_words.as_ref()) {
                if world_track.is_none() {
                    let bytes: &'static [u8] = unsafe { std::slice::from_raw_parts(words.as_ptr() as *const u8, words.len() * 4) };
                    let len = unsafe { &*(bytes.as_ptr() as *const wo_format::Header) }.total_len as usize;
                    match wo_format::Track::parse(&bytes[..len]) {
                        Ok(t) => world_track = Some(Box::new(t)),
                        Err(e) => return Err(format!("track parse {e:?}")),
                    }
                }
                let track: &'static wo_format::Track<'static> = unsafe { &*(world_track.as_ref().unwrap().as_ref() as *const _) };
                let w = World::new::<false>(track);
                if road.is_none() {
                    road = Some(crate::mpc::Road::new(&w));
                }
                let h = track.header;
                let circuit = crate::ship::Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32, spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
                if autopilot::human(self.m.ram(), b).is_none() && self.m.ticks % 300 == 0 {
                    let stride = std::mem::size_of::<crate::ship::Ship>();
                    let off = [std::mem::offset_of!(crate::ship::Ship, mode), std::mem::offset_of!(crate::ship::Ship, strategy), std::mem::offset_of!(crate::ship::Ship, player), std::mem::offset_of!(crate::ship::Ship, wall), std::mem::offset_of!(crate::ship::Ship, pilot)];
                    let mut line = format!("tick {} no human at base {:#x}:", self.m.ticks, b);
                    for i in 0..8 {
                        let r = self.m.ram();
                        let _ = write!(line, " [{}:{:?}]", i, off.map(|o| r[b + i * stride + o]));
                    }
                    self.say(line);
                }
                // A split screen has two humans: pad 1 steers one, pad 2 the other.
                let hs = autopilot::humans(self.m.ram(), b);
                let two = params.humans == 2 && hs.len() == 2;
                let pick = usize::from(two && params.swap);
                let mut second_done = true;
                if two {
                    if let Some(s2) = autopilot::read_ship(self.m.ram(), b, hs[1 - pick].0) {
                        let m2 = if autopilot::racing(&s2) {
                            let d2 = autopilot::decide(&w, &s2, params);
                            if params.mpc {
                                if idx % 2 == 0 {
                                    mpc_mask2 = crate::mpc::plan(&w, road.as_ref().unwrap(), &s2, &circuit, params, &crate::mpc::MpcParams::default());
                                }
                                mpc_mask2
                            } else {
                                d2.mask
                            }
                        } else if s2.mode == crate::ship::Mode::Intro {
                            autopilot::intro_mask(&s2)
                        } else {
                            0
                        };
                        second_done = s2.max_lap >= 3;
                        self.pad2 = Some(if second_done { 0 } else { m2 });
                    }
                }
                if let Some(s) = if two { autopilot::read_ship(self.m.ram(), b, hs[pick].0) } else { autopilot::human(self.m.ram(), b).map(|h| h.1) } {
                    self.racing_now = autopilot::racing(&s);
                    let d = if autopilot::racing(&s) {
                        let mut d = autopilot::decide(&w, &s, params);
                        if params.mpc && idx % 2 == 0 {
                            mpc_mask = crate::mpc::plan(&w, road.as_ref().unwrap(), &s, &circuit, params, &crate::mpc::MpcParams::default());
                        }
                        if params.mpc {
                            d.mask = mpc_mask;
                        }
                        d
                    } else if s.mode == crate::ship::Mode::Intro {
                        autopilot::Decision { mask: autopilot::intro_mask(&s), err: 0, err_far: 0, rate: 0 }
                    } else {
                        autopilot::Decision { mask: 0, err: 0, err_far: 0, rate: 0 }
                    };
                    mask = d.mask;
                    if self.race_stop > 0 && s.total_section_num >= self.race_stop {
                        mask = autopilot::BRAKE_L | autopilot::BRAKE_R;
                        if s.speed < 30 {
                            self.say(format!("race {name}: stopped at tick {} section {} total {} pos {:?} hdg {}", self.m.ticks, s.section, s.total_section_num, s.pos.map(|c| c >> 6), s.angle[1] >> 8));
                            finished = true;
                            finished_tick = self.m.ticks;
                            best_rank = s.position_rank;
                            break;
                        }
                    }
                    if self.race_at.contains(&self.m.ticks) {
                        self.shot(&format!("{name}-at-t{}-s{}", self.m.ticks, s.section))?;
                    }
                    if self.race_every > 0 && autopilot::racing(&s) && (self.m.ticks - start_tick) % self.race_every == 0 {
                        self.say(format!("every {name} tick={} section={} total={} lap={} pos={:?} hdg={}", self.m.ticks, s.section, s.total_section_num, s.max_lap, s.pos.map(|c| c >> 6), s.angle[1] >> 8));
                        self.shot(&format!("{name}-t{}-s{}", self.m.ticks, s.section))?;
                    }
                    let state = (s.pos, s.update_timer, s.speed);
                    if Some(state) == last_state {
                        still += 1;
                    } else {
                        still = 0;
                    }
                    last_state = Some(state);
                    if still > 60 && !finished && s.max_lap < 3 {
                        self.say(format!("race {name}: locked fleet stopped changing at tick {}, relocking", self.m.ticks));
                        live = None;
                        cands.clear();
                        world_track = None;
                        track_words = None;
                        still = 0;
                        last_state = None;
                    }
                    last_total = s.total_section_num;
                    last_max_lap = s.max_lap;
                    if let Some(g) = lap_goal {
                        if s.max_lap >= g && !finished {
                            finished = true;
                            finished_tick = self.m.ticks;
                            best_rank = s.position_rank;
                            break;
                        }
                    }
                    if s.max_lap >= 3 && second_done && !finished {
                        finished = true;
                        finished_tick = self.m.ticks;
                        best_rank = s.position_rank;
                    }
                    let (mut ai_best, mut ai_ahead) = (i32::MIN, 0);
                    for k in 0..8 {
                        if let Some(o) = autopilot::read_ship(self.m.ram(), b, k) {
                            if !o.player {
                                ai_best = ai_best.max(o.total_section_num);
                                if o.total_section_num > s.total_section_num {
                                    ai_ahead += 1;
                                }
                            }
                        }
                    }
                    if idx % 2 == 0 {
                        let _ = writeln!(
                            csv,
                            "{},{:.1},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:04x},{:x},{},{}",
                            self.m.ticks,
                            (self.m.ticks - start_tick) as f32 / 60.0,
                            s.section,
                            s.total_section_num,
                            s.lap,
                            s.max_lap,
                            s.position_rank,
                            s.speed,
                            s.thrust_mag,
                            s.pos[0] >> 6,
                            s.pos[1] >> 6,
                            s.pos[2] >> 6,
                            s.angle[1] >> 8,
                            s.ang_vel[1],
                            d.err,
                            d.err_far,
                            d.mask,
                            s.flags,
                            ai_best,
                            ai_ahead
                        );
                    }
                    idx += 1;
                    if s.section == last_sec && s.speed < 200 && autopilot::racing(&s) {
                        stuck += 1;
                    } else {
                        stuck = 0;
                    }
                    stuck_max = stuck_max.max(stuck);
                    last_sec = s.section;
                    if finished {
                        if self.pad2.is_some() {
                            self.pad2 = Some(0);
                        }
                        if self.m.ticks - finished_tick >= 2 {
                            break;
                        }
                        mask = 0;
                    }
                }
            }
            if live.is_none() && pre_cross {
                // Between races the results pages wait for Cross (Hall of Fame names too).
                let phase = (self.m.ticks - start_tick) % 100;
                if phase < 4 && self.m.ticks - start_tick >= 60 {
                    mask = button::CROSS;
                }
            }
            if let Some((from, ticks, left)) = params.veer {
                let at = self.m.ticks - start_tick;
                if live.is_some() && !finished && at >= from && at < from + ticks {
                    mask = (mask & !(button::LEFT | button::RIGHT | button::L1 | button::R1)) | button::R2 | if left { button::LEFT } else { button::RIGHT };
                }
            }
            if params.chase > 0 && (self.m.ticks - start_tick) >= params.chase as u64 && (self.m.ticks - start_tick) < params.chase as u64 + 4 {
                mask |= button::TRIANGLE;
            }
            if params.fire > 0 && live.is_some() && !finished && (self.m.ticks - start_tick) % (params.fire as u64) < 3 {
                mask |= button::L2;
            }
            let at = self.m.ticks - start_tick;
            if params.wild > 0 && live.is_some() && !finished {
                if at >= wild_until {
                    let mut next = |n: u32| {
                        wild = wild.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (wild >> 16) % n
                    };
                    // About half the time the pilot drives; the rest holds a random pad.
                    wild_until = at + 10 + next(90) as u64;
                    wild_mask = (next(2) == 0).then(|| {
                        let bit = |on: bool, b: u16| if on { b } else { 0 };
                        let turn = next(5);
                        bit(next(8) != 0, button::R2)
                            | bit(turn < 2, button::LEFT)
                            | bit(turn > 2, button::RIGHT)
                            | bit(next(5) == 0, button::L1)
                            | bit(next(5) == 0, button::R1)
                            | bit(next(6) == 0, button::UP)
                            | bit(next(6) == 0, button::DOWN)
                            | bit(next(20) == 0, button::TRIANGLE)
                    });
                }
                if let Some(w) = wild_mask {
                    mask = w;
                }
            }
            if let (Some(b), true) = (live.filter(|_| params.arms > 0 && !finished), self.racing_now) {
                use crate::weapons::kind;
                const HUMAN: [u8; 8] = [kind::ROCKET, kind::MISSILE, kind::MINE, kind::SPECIAL, kind::EBOLT, kind::REV_CON, kind::SHIELD, kind::TURBO];
                const REMOTE: [u8; 5] = [0x80 | kind::MINE, kind::SHIELD, 0x80 | kind::ROCKET, 0x80 | kind::MISSILE, 0x80 | kind::EBOLT];
                let (turn, part) = ((at / params.arms as u64) as usize, at % params.arms as u64);
                if part == 0 {
                    let stride = std::mem::size_of::<crate::ship::Ship>();
                    for i in 0..8 {
                        let Some(s) = autopilot::read_ship(self.m.ram(), b, i) else { continue };
                        let (field, value) = if s.player {
                            (std::mem::offset_of!(crate::ship::Ship, weapon), HUMAN[turn % HUMAN.len()])
                        } else if i == turn % 8 {
                            (std::mem::offset_of!(crate::ship::Ship, fire_request), REMOTE[turn % REMOTE.len()])
                        } else {
                            continue;
                        };
                        self.m.bus.write8(0x8000_0000 + (b + i * stride + field) as u32, value);
                    }
                }
                if (6..10).contains(&part) {
                    mask |= button::L2;
                    if let Some(p) = &mut self.pad2 {
                        *p |= button::L2;
                    }
                }
            }
            if let Some(&a) = self.syms.get("__psx_rt_fault_count") {
                if self.peek_le(a, 4) != 0 {
                    self.shot(&format!("{name}-fault"))?;
                    let epc = self.syms.get("__psx_rt_fault_epc").map_or(0, |&a| self.peek_le(a, 4));
                    return Err(format!("race {name}: the program stopped at {epc:#x}, tick {}", self.m.ticks));
                }
            }
            if params.shots.contains(&self.m.ticks) {
                self.shot(&format!("{name}-t{}", self.m.ticks))?;
            }
            if params.minelog && live.is_some() {
                if let Ok(a) = self.addr("wipeout_psx::mine_lights::MODEL_RED", 0) {
                    let now = self.peek(a, 30);
                    if now != last_mines {
                        let lit = now.chunks(2).filter(|c| c[0] == 1).count();
                        self.say(format!("mines tick={} lit={} red={}", self.m.ticks, lit, now.chunks(2).map(|c| if c[0] == 1 { format!("{:02x}", c[1]) } else { "--".into() }).collect::<Vec<_>>().join(" ")));
                        last_mines = now;
                    }
                }
            }
            // Sample the display origin every VBlank, independently of controller polls.
            let before = self.m.bus.gpu.display_area();
            self.tick(mask)?;
            if !quiet && self.racing_now {
                let after = self.m.bus.gpu.display_area();
                let flip = (before.x, before.y) != (after.x, after.y);
                let _ = writeln!(cadence, "{},{},{},{}", self.m.ticks, last_sec, last_max_lap, flip as u8);
            }
        }
        self.racing_now = false;
        if !quiet {
            std::fs::write(self.out.join(format!("{name}-cadence.csv")), cadence).map_err(|e| e.to_string())?;
            std::fs::write(self.out.join(format!("{name}.csv")), csv).map_err(|e| e.to_string())?;
            self.say(format!(
                "race {name}: finished={finished} ticks={} finish_tick={} rank={} stuck_max={stuck_max}",
                self.m.ticks - start_tick,
                finished_tick,
                best_rank
            ));
        }
        Ok(RaceOut { finished, ticks: self.m.ticks - start_tick, rank: best_rank, total: last_total, max_lap: last_max_lap })
    }

    fn exec(&mut self, line: &str) -> Result<(), String> {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() {
            return Ok(());
        }
        match t[0] {
            "wait" => self.wait(num(t[1])? as u32)?,
            // cardtime NAME MAX BTN [pull=N|drop=N]: press BTN and time the card traffic it starts.
            "cardtime" => {
                let (mut pull, mut drop) = (None, None);
                for kv in &t[4..] {
                    match kv.split_once('=').ok_or("cardtime option k=v")? {
                        ("pull", n) => pull = Some(num(n)? as u32),
                        ("drop", n) => drop = Some(num(n)? as u32),
                        _ => return Err(format!("cardtime option {kv}")),
                    }
                }
                self.card_time(t[1], num(t[2])? as u32, parse_buttons(t[3])?, pull, drop)?;
            }
            // cardin FILE|- : plug a card into port 1, `-` for one with nothing on it.
            "cardin" => {
                let bytes = if t[1] == "-" { vec![0; 128 * 1024] } else { std::fs::read(t[1]).map_err(|e| format!("{}: {e}", t[1]))? };
                self.m.bus.attach_memcard_port1(bytes);
                self.say(format!("cardin {} tick={}", t[1], self.m.ticks));
            }
            "cardpull" => {
                self.m.bus.detach_memcard_port1();
                self.say(format!("cardpull tick={}", self.m.ticks));
            }
            "replay" => {
                // replay TAPE FROM TO SHIFT [retail] [shots=T1:T2:..]: feed another run's tape.txt (hex pad
                // word per tick) to this one: tape tick N is pressed at this run's tick N + SHIFT, for
                // N in FROM..TO. `retail` maps the port's MODERN thrust (R2) to the original's (Cross).
                // `shots=` are this run's absolute ticks.
                let text = std::fs::read_to_string(t[1]).map_err(|e| format!("{}: {e}", t[1]))?;
                let tape: Vec<u16> = text.lines().filter_map(|l| u16::from_str_radix(l.trim(), 16).ok()).collect();
                let (from, to, shift) = (num(t[2])? as usize, num(t[3])? as usize, num(t[4])?);
                let retail = t[5..].contains(&"retail");
                let shots: Vec<u64> = t[5..].iter().find_map(|x| x.strip_prefix("shots=")).map(|v| v.split(':').filter_map(|n| n.parse().ok()).collect()).unwrap_or_default();
                for n in from..to.min(tape.len()) {
                    let at = n as i64 + shift;
                    if at < self.m.ticks as i64 {
                        return Err(format!("replay: tape tick {n} lands on tick {at}, already tick {}", self.m.ticks));
                    }
                    while (self.m.ticks as i64) < at {
                        self.tick(0)?;
                    }
                    let mut m = tape[n];
                    if retail && m & button::R2 != 0 {
                        m = (m & !button::R2) | button::CROSS;
                    }
                    if shots.contains(&self.m.ticks) {
                        self.shot(&format!("replay-t{}", self.m.ticks))?;
                    }
                    self.tick(m)?;
                }
            }
            "stop_poll" => {
                // Same stop rule as the frontend's --stop-at-poll: reach the poll count, then
                // run to the next display-start flip.
                let target = num(t[1])? as u64;
                while self.m.bus.port1_completed_polls() < target {
                    self.tick(0)?;
                }
                let area = self.m.bus.gpu.display_area();
                let start = (area.x, area.y);
                loop {
                    let a = self.m.bus.gpu.display_area();
                    if (a.x, a.y) != start {
                        break;
                    }
                    self.tick(0)?;
                }
            }
            "at" => {
                let target = num(t[1])? as u64;
                if self.m.ticks > target {
                    return Err(format!("at {target}: already tick {}", self.m.ticks));
                }
                while self.m.ticks < target {
                    self.tick(0)?;
                }
            }
            "press" => {
                let hold = t.get(2).map(|h| num(h)).transpose()?.unwrap_or(4) as u32;
                self.press(parse_buttons(t[1])?, hold)?
            }
            "pad2" => {
                self.m.attach_pad2();
                self.pad2 = Some(0);
            }
            "press2" => {
                let hold = t.get(2).map(|h| num(h)).transpose()?.unwrap_or(4) as u32;
                let mask = parse_buttons(t[1])?;
                for _ in 0..hold {
                    self.pad2 = Some(mask);
                    self.tick(0)?;
                }
                self.pad2 = Some(0);
            }
            "motorlog" => self.motors = Some([(false, 0); 2]),
            "shot" => self.shot(t[1])?,
            "note" => self.say(format!("note {}", t[1..].join(" "))),
            "race" => {
                let mut p = Params::default();
                let mut pre = false;
                for kv in &t[3..] {
                    let (k, v) = kv.split_once('=').ok_or("param k=v")?;
                    if k == "pre" {
                        pre = v == "cross";
                        continue;
                    }
                    match k {
                        "stop" => { self.race_stop = num(v)? as i32; continue; }
                        "laps" => { self.race_laps = Some(num(v)? as i32); continue; }
                        "every" => { self.race_every = num(v)? as u64; continue; }
                        "at" => {
                            self.race_at = v.split('/').map(|t| num(t).map(|n| n as u64)).collect::<Result<_, _>>()?;
                            continue;
                        }
                        _ => {}
                    }
                    set_param(&mut p, k, v)?;
                }
                let laps = self.race_laps.take();
                let ok = self.race(t[1], num(t[2])? as u32, &p, pre, laps, false)?.finished;
                self.race_stop = 0;
                self.race_every = 0;
                if !ok && p.wild > 0 {
                    // A random pad may never complete the laps: such a race runs its ticks and the
                    // script goes on. A program that stopped has already failed inside `race`.
                    self.shot(&format!("{}-ran", t[1]))?;
                } else if !ok {
                    self.failed = true;
                    self.shot(&format!("{}-timeout", t[1]))?;
                    return Err("race did not finish".into());
                }
            }
            "snapsave" => {
                let b = self.m.snapshot()?;
                let mut out = self.m.ticks.to_le_bytes().to_vec();
                out.extend_from_slice(&b);
                std::fs::write(t[1], out).map_err(|e| e.to_string())?;
                self.say(format!("snapsave {} tick={} polls={}", t[1], self.m.ticks, self.m.bus.port1_completed_polls()));
            }
            "snapload" => {
                // Exploration only: the tape of a run that loads a snapshot is not a boot-to-end journey.
                let raw = std::fs::read(t[1]).map_err(|e| e.to_string())?;
                let tick = u64::from_le_bytes(raw[0..8].try_into().unwrap());
                self.m.restore(&raw[8..], tick)?;
                // Save states do not carry the memory card; a fresh formatted one is attached.
                self.m.bus.attach_memcard_port1(Vec::new());
                self.say(format!("snapload {} tick={}", t[1], tick));
            }
            "snap" => {
                let b = self.m.snapshot()?;
                self.say(format!("snap tick={} bytes={}", self.m.ticks, b.len()));
                self.snap = Some((b, self.m.ticks));
            }
            "eval" => {
                // eval LABEL MAXTICKS LAPGOAL key=val...
                let (bytes, tick) = self.snap.clone().ok_or("eval needs snap")?;
                let mut p = Params::default();
                for kv in &t[4..] {
                    let (k, v) = kv.split_once('=').ok_or("param k=v")?;
                    set_param(&mut p, k, v)?;
                }
                self.m.restore(&bytes, tick)?;
                let t0 = std::time::Instant::now();
                let out = self.race(t[1], num(t[2])? as u32, &p, false, Some(num(t[3])? as i32), true)?;
                self.say(format!(
                    "eval {} {}: finished={} ticks={} total={} max_lap={} rank={} wall={:.1}s",
                    t[1],
                    t[4..].join(" "),
                    out.finished,
                    out.ticks,
                    out.total,
                    out.max_lap,
                    out.rank,
                    t0.elapsed().as_secs_f32()
                ));
            }
            "peek" => {
                let a = self.addr(t[1], num(t[2])? as u32)?;
                let len = num(t[3])? as usize;
                let b = self.peek(a, len);
                self.say(format!("peek {}+{} = {}", t[1], t[2], b.iter().map(|x| format!("{x:02x}")).collect::<String>()));
            }
            "expect" => {
                let a = self.addr(t[1], num(t[2])? as u32)?;
                let len = num(t[3])? as usize;
                let v = self.peek_le(a, len);
                let want = num(t[4])?;
                self.say(format!("expect {}+{} len{} = {} want {} {}", t[1], t[2], len, v, want, if v == want { "OK" } else { "FAIL" }));
                if v != want {
                    self.failed = true;
                    return Err("expect failed".into());
                }
            }
            // poke SYM OFF LEN VALUE: write guest RAM, to prove a check can fail.
            "poke" => {
                let a = self.addr(t[1], num(t[2])? as u32)?;
                for (i, b) in num(t[4])?.to_le_bytes().into_iter().take(num(t[3])? as usize).enumerate() {
                    self.m.bus.write8(a + i as u32, b);
                }
            }
            "dumpram" => {
                std::fs::write(self.out.join(format!("{}.ram", t[1])), self.m.ram()).map_err(|e| e.to_string())?;
            }
            // ---- wo-next investigation commands (local) ----
            "gpon" => {
                if !self.m.bus.gpu.cmd_log_enabled() {
                    self.m.bus.gpu.enable_cmd_log();
                }
                let _ = self.m.bus.gpu.drain_completed_cmd_log();
                self.gp_armed = true;
                self.gp = Some(crate::gpstat::GpStat::new());
                self.say(format!("gpon tick={}", self.m.ticks));
            }
            // Count holes on every displayed frame from here to gpoff, outside a
            // race command too (an attract demonstration, another disc).
            "holeson" => self.racing_now = true,
            // GPU time and overdraw of every displayed race frame from here to gpoff (needs gpon).
            "gpuprof" => self.gpuprof = Some(crate::gpuprof::GpuProf::new()),
            "gpoff" => {
                if let Some(p) = self.gpuprof.take() {
                    std::fs::write(self.out.join(format!("{}-gpu.csv", t[1])), &p.rows).map_err(|e| e.to_string())?;
                    for (tick, d) in &p.dumps {
                        std::fs::write(self.out.join(format!("{}-gpu-{tick}.csv", t[1])), d).map_err(|e| e.to_string())?;
                    }
                }
                self.racing_now = false;
                let mut hf = String::from("tick,hole_px,thin,wide,wide_px,oversize_total,dropped_visible_px\n");
                let (mut fr, mut with, mut thin, mut wide, mut px) = (0u32, 0u32, 0u32, 0u32, 0u64);
                let (mut dfr, mut dpx) = (0u32, 0u64);
                for &(tk, n, t, wd, wpx, d, dv) in &self.hole_frames {
                    let _ = writeln!(hf, "{tk},{n},{t},{wd},{wpx},{d},{dv}");
                    dfr += (dv > 0) as u32;
                    dpx += dv as u64;
                    fr += 1;
                    with += (n > 0) as u32;
                    thin += t;
                    wide += wd;
                    px += n as u64;
                }
                std::fs::write(self.out.join(format!("{}-holeframes.csv", t[1])), hf).map_err(|e| e.to_string())?;
                if !self.frame_work.is_empty() {
                    let mut s = String::from("tick,work,wait,gpu,fnv,render\n");
                    for (tk, w, wt, g, h, r) in self.frame_work.drain(..) {
                        let _ = writeln!(s, "{tk},{w},{wt},{g},{h:016x},{r}");
                    }
                    std::fs::write(self.out.join(format!("{}-work.csv", t[1])), s).map_err(|e| e.to_string())?;
                }
                self.say(format!("holeframes {} race_frames={fr} frames_with_holes={with} thin_cracks={thin} wide_gaps={wide} hole_px={px} frames_with_dropped_visible={dfr} dropped_visible_px={dpx}", t[1]));
                self.hole_frames.clear();
                let g = self.gp.take().ok_or("gpoff without gpon")?;
                let mut ops: Vec<_> = g.dropped_by_op.iter().map(|(k, v)| (*k, *v)).collect();
                ops.sort();
                self.say(format!("oversize {} by_opcode={:02x?}", t[1], ops));
                std::fs::write(self.out.join(format!("{}.csv", t[1])), g.csv()).map_err(|e| e.to_string())?;
                let mut up = String::from("x,y,w,h,count\n");
                let mut seen: HashMap<(u16, u16, u16, u16), u32> = HashMap::new();
                for u in &g.uploads {
                    *seen.entry(*u).or_default() += 1;
                }
                let mut v: Vec<_> = seen.into_iter().collect();
                v.sort();
                for ((x, y, w, h), c) in v {
                    let _ = writeln!(up, "{x},{y},{w},{h},{c}");
                }
                std::fs::write(self.out.join(format!("{}-uploads.csv", t[1])), up).map_err(|e| e.to_string())?;
                self.say(format!("gpoff {} tick={} frames={} flips={} keys={} textured_prims={} untextured_px={:.0} sprite_px={:.0}", t[1], self.m.ticks, g.frames, g.flips, g.map.len(), g.textured_prims, g.untextured_px, g.sprite_px));
            }
            "konon" => {
                self.m.kon_events.clear();
                self.m.kon_on = true;
                self.say(format!("konon tick={}", self.m.ticks));
            }
            "konoff" => {
                self.m.kon_on = false;
                let mut s = String::from("tick,voice,addr,vol_l,vol_r,pitch\n");
                for (tk, v, a, l, r, p) in &self.m.kon_events {
                    let _ = writeln!(s, "{tk},{v},{a:#x},{l},{r},{p:#x}");
                }
                std::fs::write(self.out.join(format!("{}.csv", t[1])), s).map_err(|e| e.to_string())?;
                self.say(format!("konoff {} tick={} events={}", t[1], self.m.ticks, self.m.kon_events.len()));
            }
            "wavon" => self.m.audio = Some(Vec::new()),
            "vlogon" => self.vlog = Some(String::new()),
            "vlogoff" => {
                let s = self.vlog.take().ok_or("vlogoff without vlogon")?;
                let mut head = String::from("tick");
                for v in 0..24 {
                    let _ = write!(head, ",env{v},vl{v},vr{v},voiced{v}");
                }
                head.push_str(",main_l,cd_l\n");
                std::fs::write(self.out.join(format!("{}.csv", t[1])), head + &s).map_err(|e| e.to_string())?;
            }
            "wavoff" => {
                let a = self.m.audio.take().ok_or("wavoff without wavon")?;
                let mut b = Vec::with_capacity(44 + a.len() * 4);
                let data = (a.len() * 4) as u32;
                b.extend_from_slice(b"RIFF");
                b.extend_from_slice(&(36 + data).to_le_bytes());
                b.extend_from_slice(b"WAVEfmt ");
                b.extend_from_slice(&16u32.to_le_bytes());
                b.extend_from_slice(&1u16.to_le_bytes());
                b.extend_from_slice(&2u16.to_le_bytes());
                b.extend_from_slice(&44100u32.to_le_bytes());
                b.extend_from_slice(&(44100u32 * 4).to_le_bytes());
                b.extend_from_slice(&4u16.to_le_bytes());
                b.extend_from_slice(&16u16.to_le_bytes());
                b.extend_from_slice(b"data");
                b.extend_from_slice(&data.to_le_bytes());
                for (l, r) in &a {
                    b.extend_from_slice(&l.to_le_bytes());
                    b.extend_from_slice(&r.to_le_bytes());
                }
                std::fs::write(self.out.join(format!("{}.wav", t[1])), b).map_err(|e| e.to_string())?;
                self.say(format!("wavoff {} tick={} samples={}", t[1], self.m.ticks, a.len()));
            }
            "spuram" => {
                let h = self.m.bus.spu.ram_halfwords();
                let b: Vec<u8> = h.iter().flat_map(|w| w.to_le_bytes()).collect();
                std::fs::write(self.out.join(format!("{}.spu", t[1])), b).map_err(|e| e.to_string())?;
            }
            "spureg" => {
                let r = |a: u32| self.m.bus.spu.read16(a);
                let line = format!(
                    "spureg tick={} main={:04x}/{:04x} cd={:04x}/{:04x} ext={:04x}/{:04x} rev={:04x}/{:04x} spucnt={:04x} endx={:04x}{:04x}",
                    self.m.ticks, r(0x1f80_1d80), r(0x1f80_1d82), r(0x1f80_1db0), r(0x1f80_1db2), r(0x1f80_1db4), r(0x1f80_1db6), r(0x1f80_1d84), r(0x1f80_1d86), r(0x1f80_1daa), r(0x1f80_1d9e), r(0x1f80_1d9c)
                );
                let mut vl = String::new();
                for v in 0..24u32 {
                    let a = 0x1f80_1c00 + v * 16;
                    let _ = write!(vl, " v{v}:{:04x}/{:04x}@{:04x}", r(a), r(a + 2), r(a + 4));
                }
                self.say(line);
                self.say(format!("spuvoices{vl}"));
            }
            "spuwrites" => {
                let mut s = String::from("tick,cycle,addr,value\n");
                for (tk, c, a, v) in &self.m.spu_writes {
                    let _ = writeln!(s, "{tk},{c},{a:#010x},{v:#06x}");
                }
                std::fs::write(self.out.join(format!("{}.csv", t[1])), s).map_err(|e| e.to_string())?;
                self.say(format!("spuwrites {} n={}", t[1], self.m.spu_writes.len()));
                self.m.spu_writes.clear();
            }
            "vram" => {
                let words = self.m.bus.gpu.vram.words().to_vec();
                let b: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                std::fs::write(self.out.join(format!("{}.vram", t[1])), b).map_err(|e| e.to_string())?;
                let rgba: Vec<u8> = words
                    .iter()
                    .flat_map(|&w| {
                        let c = |s: u16| (((w >> s) & 31) as u8) << 3;
                        [c(0), c(5), c(10), 255]
                    })
                    .collect();
                png::write(&self.out.join(format!("{}-vram.png", t[1])), 1024, 512, &rgba).map_err(|e| e.to_string())?;
            }
            other => return Err(format!("unknown command {other}")),
        }
        Ok(())
    }
}

pub fn main(args: &[String]) -> Result<(), String> {
    let mut cue = None;
    let mut map = None;
    let mut card_in: Option<PathBuf> = None;
    let mut card_out: Option<PathBuf> = None;
    let mut out = None;
    let mut script = None;
    let mut i = 0;
    while i < args.len() {
        let v = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--cue" => cue = Some(PathBuf::from(v)),
            "--map" => map = Some(PathBuf::from(v)),
            "--card-in" => card_in = Some(PathBuf::from(v)),
            "--card-out" => card_out = Some(PathBuf::from(v)),
            "--out" => out = Some(PathBuf::from(v)),
            "--script" => script = Some(PathBuf::from(v)),
            other => return Err(format!("unknown arg {other}")),
        }
        i += 2;
    }
    let (cue, map, out, script) = (cue.ok_or("--cue")?, map.ok_or("--map")?, out.ok_or("--out")?, script.ok_or("--script")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let card = match &card_in {
        Some(p) => Some(std::fs::read(p).map_err(|e| format!("card {}: {e}", p.display()))?),
        None => Some(Vec::new()),
    };
    let m = Machine::boot(&cue, card)?;
    let tick_log = std::env::var("WO_TICK_LOG").ok().map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap()));
    let mut run = Run { tick_log, snap: None, m, out: out.clone(), tape: Vec::new(), syms: load_syms(&map), log: String::new(), failed: false, pad2: None, motors: None, gp: None, gp_armed: false, race_stop: 0, race_laps: None, race_every: 0, race_at: Vec::new(), vlog: None, racing_now: false, hole_frames: Vec::new(), hole_pngs: 0, frame_work: Vec::new(), gpu_mark: 0, gpuprof: None };
    let text = std::fs::read_to_string(&script).map_err(|e| e.to_string())?;
    let mut result = Ok(());
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Err(e) = run.exec(line) {
            result = Err(format!("at tick {} line `{}`: {e}", run.m.ticks, line.trim()));
            break;
        }
    }
    if let Some(s) = run.m.stall.as_mut() {
        s.flush(run.m.ticks)?;
    }
    let mut tape = String::new();
    for m in &run.tape {
        let _ = writeln!(tape, "{m:04x}");
    }
    std::fs::write(out.join("tape.txt"), tape).map_err(|e| e.to_string())?;
    let mut spec = Vec::new();
    for (name, bit) in BUTTONS {
        let mut start = None;
        for (t, m) in run.tape.iter().enumerate().chain(std::iter::once((run.tape.len(), &0u16))) {
            let on = m & bit != 0;
            match (start, on) {
                (None, true) => start = Some(t),
                (Some(s), false) => {
                    spec.push((s, format!("{s}:{name}:{}", t - s)));
                    start = None;
                }
                _ => {}
            }
        }
    }
    spec.sort();
    std::fs::write(out.join("press.spec"), spec.iter().map(|s| s.1.clone()).collect::<Vec<_>>().join(",")).map_err(|e| e.to_string())?;
    if let Some(p) = &card_out {
        match run.m.bus.memcard_port1_snapshot() {
            Some(b) => std::fs::write(p, b).map_err(|e| e.to_string())?,
            None => {
                if let Some(src) = &card_in {
                    if src != p {
                        std::fs::copy(src, p).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    }
    std::fs::write(out.join("run.log"), &run.log).map_err(|e| e.to_string())?;
    println!("ticks={} tape_len={} polls={}", run.m.ticks, run.tape.len(), run.m.bus.port1_completed_polls());
    result
}

const BUTTONS: [(&str, u16); 14] = [
    ("cross", button::CROSS),
    ("circle", button::CIRCLE),
    ("square", button::SQUARE),
    ("triangle", button::TRIANGLE),
    ("start", button::START),
    ("select", button::SELECT),
    ("up", button::UP),
    ("down", button::DOWN),
    ("left", button::LEFT),
    ("right", button::RIGHT),
    ("l1", button::L1),
    ("r1", button::R1),
    ("l2", button::L2),
    ("r2", button::R2),
];
