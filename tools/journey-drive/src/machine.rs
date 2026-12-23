//! The emulated console, ticked once per vblank period (the headless route clock).
use emulator_core::{fast_boot_disc, Bus, ButtonState, Cpu, Deinterlace, EmulatorState, EmulatorStateRef};
use psoxide_settings::savestate::SaveStateV1;
use std::path::Path;

const STEPS_PER_TICK: u64 = 1_000_000;
pub const CENTRE: u8 = 0x80;

pub struct Machine {
    pub cpu: Cpu,
    pub bus: Bus,
    pub ticks: u64,
    deadline: u64,
    period: u64,
    /// wo-next investigation: SPU key-on capture (tick, voice, start, vol_l, vol_r, pitch).
    pub kon_on: bool,
    pub kon_seen: [u32; 24],
    pub kon_events: Vec<(u64, u8, u32, i16, i16, u16)>,
    /// wo-next investigation: mixed SPU output kept while armed.
    pub audio: Option<Vec<(i16, i16)>>,
    pub mmio_last: u64,
    pub spu_writes: Vec<(u64, u64, u32, u32)>,
    /// Per-instruction cycle attribution (`WO_STALL`), recorded while `stall_active`.
    pub stall: Option<crate::stall::Stall>,
    pub stall_active: bool,
}

impl Machine {
    pub fn boot(cue: &Path, card: Option<Vec<u8>>) -> Result<Machine, String> {
        let disc = psoxide_settings::library::load_disc_from_cue(cue)?;
        let mut cpu = Cpu::new();
        let mut bus = Bus::new_without_bios();
        fast_boot_disc(&mut bus, &mut cpu, &disc).map_err(|e| format!("boot: {e:?}"))?;
        bus.cdrom.insert_disc(Some(disc));
        if let Ok(Some(lbas)) = psoxide_settings::library::load_sbi_for(cue) {
            bus.cdrom.set_bad_subq_sectors(lbas);
        }
        // Same as the retained frontend's headless default: a DualShock forced to analog mode.
        bus.attach_digital_pad_port1();
        if std::env::var("WO_DIGITAL").is_err() { let _ = bus.force_port1_analog_mode(); }
        if let Some(c) = card {
            bus.attach_memcard_port1(c);
        }
        if std::env::var("WO_JIT").is_ok() { let _ = psoxide_jit::install_tier(&mut cpu); }
        let period = bus.vblank_period().max(1);
        let deadline = bus.cycles().saturating_add(period);
        let stall = match std::env::var("WO_STALL") {
            Ok(p) => {
                cpu.set_cpu_cycle_profile_enabled(true);
                Some(crate::stall::Stall::create(&p)?)
            }
            Err(_) => None,
        };
        Ok(Machine { cpu, bus, ticks: 0, deadline, period, kon_on: false, kon_seen: [0; 24], kon_events: Vec::new(), audio: None, mmio_last: 0, spu_writes: Vec::new(), stall, stall_active: false })
    }

    /// A second DualShock in analog mode in port 2 (the split screen's second player).
    pub fn attach_pad2(&mut self) {
        self.bus.attach_digital_pad_port2();
        let _ = self.bus.force_port2_analog_mode();
    }

    pub fn set_pad2(&mut self, mask: u16) {
        self.bus.set_port2_buttons(ButtonState::from_bits(mask));
        self.bus.set_port2_sticks(CENTRE, CENTRE, CENTRE, CENTRE);
    }

    pub fn set_pad(&mut self, mask: u16) {
        self.bus.set_port1_buttons(ButtonState::from_bits(mask));
        self.bus.set_port1_sticks(CENTRE, CENTRE, CENTRE, CENTRE);
    }

    pub fn tick(&mut self) -> Result<(), String> {
        let mut steps = 0u64;
        loop {
            let n = (STEPS_PER_TICK - steps).min(if cfg!(feature = "mmio") { 1024 } else { 16_384 }).max(1);
            let active = self.stall_active;
            let (ran, result) = match self.stall.as_mut().filter(|_| active) {
                // Attribution: one instruction at a time, charged to the PC it was fetched from.
                Some(s) => {
                    let mut ran = 0u64;
                    let mut result = Ok(());
                    while ran < n && self.bus.cycles() < self.deadline {
                        let pc = self.cpu.pc();
                        let p = (pc & 0x1f_fffc) as usize;
                        let ram = self.bus.ram();
                        let word = u32::from_le_bytes([ram[p], ram[p + 1], ram[p + 2], ram[p + 3]]);
                        let (r, res) = self.cpu.run(&mut self.bus, 1, self.deadline, |_| false);
                        s.record(pc, word, self.cpu.cpu_cycle_profile(), self.cpu.pc());
                        ran += r;
                        if res.is_err() || r == 0 {
                            result = res;
                            break;
                        }
                    }
                    (ran, result)
                }
                None => self.cpu.run(&mut self.bus, n, self.deadline, |_| false),
            };
            steps += ran;
            self.bus.run_spu_to_current_cycle();
            #[cfg(feature = "mmio")]
            {
                let mut last = self.mmio_last;
                for e in self.bus.mmio_trace.iter_chronological() {
                    if e.cycle <= self.mmio_last { continue; }
                    last = last.max(e.cycle);
                    let w = matches!(e.kind, emulator_core::mmio_trace::MmioKind::W8 | emulator_core::mmio_trace::MmioKind::W16 | emulator_core::mmio_trace::MmioKind::W32);
                    let spu = (0x1f80_1c00..0x1f80_1e00).contains(&e.addr);
                    let dma4 = (0x1f80_10c0..0x1f80_10d0).contains(&e.addr);
                    if w && (spu || dma4) {
                        self.spu_writes.push((self.ticks, e.cycle, e.addr, e.value));
                    }
                }
                self.mmio_last = last;
            }
            if self.bus.spu.audio_queue_len() != 0 {
                let a = self.bus.spu.drain_audio();
                if let Some(buf) = self.audio.as_mut() {
                    buf.extend_from_slice(&a);
                }
            }
            {
                let (kon, _) = self.bus.spu.voice_debug_counts();
                if self.kon_on {
                    let cfg = self.bus.spu.voice_keyon_cfg();
                    for v in 0..24 {
                        for _ in self.kon_seen[v]..kon[v] {
                            self.kon_events.push((self.ticks, v as u8, cfg[v].0, cfg[v].4, cfg[v].5, cfg[v].3));
                        }
                    }
                }
                self.kon_seen = kon;
            }
            if let Err(e) = result {
                return Err(format!("guest fault at tick {} pc={:#010x}: {e:?}", self.ticks, self.cpu.pc()));
            }
            if self.bus.cycles() >= self.deadline || steps >= STEPS_PER_TICK {
                break;
            }
            if ran == 0 {
                return Err(format!("no progress at tick {}", self.ticks));
            }
        }
        self.deadline = self.bus.cycles().saturating_add(self.period);
        self.ticks += 1;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<Vec<u8>, String> {
        SaveStateV1::new(EmulatorStateRef { cpu: &self.cpu, bus: &self.bus }, "wo-drive", self.ticks).to_bytes().map_err(|e| e.to_string())
    }

    pub fn restore(&mut self, bytes: &[u8], ticks: u64) -> Result<(), String> {
        let loaded = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(64 * 1024 * 1024)
                .spawn_scoped(scope, || SaveStateV1::<EmulatorState>::from_bytes(bytes))
                .map_err(|e| e.to_string())?
                .join()
                .map_err(|_| "restore panicked".to_string())?
                .map_err(|e| e.to_string())
        })?;
        let mut payload = loaded.payload;
        payload.bus.restore_excluded_from(&mut self.bus);
        self.cpu = payload.cpu;
        self.bus = payload.bus;
        self.kon_seen = self.bus.spu.voice_debug_counts().0;
        if std::env::var("WO_JIT").is_ok() { let _ = psoxide_jit::install_tier(&mut self.cpu); }
        self.ticks = ticks;
        self.deadline = self.bus.cycles().saturating_add(self.period);
        Ok(())
    }

    pub fn ram(&self) -> &[u8] {
        self.bus.ram()
    }

    pub fn display(&self) -> (Vec<u8>, u32, u32) {
        let (rgba, w, h) = self.bus.gpu.display_rgba8_with(Deinterlace::from_env());
        (rgba, w as u32, h as u32)
    }
}

/// FNV-1a over displayed RGBA bytes, shared by screenshots and cadence traces.
pub fn image_hash(rgba: &[u8]) -> u64 {
    rgba.iter().fold(0xcbf29ce484222325u64, |a, &b| {
        (a ^ b as u64).wrapping_mul(0x100000001b3)
    })
}
