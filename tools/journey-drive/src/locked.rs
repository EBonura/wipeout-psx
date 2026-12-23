//! Fixed-input diagnostic companion to the live lap matrix.
use crate::machine::Machine;
use std::{fs, path::Path};
mod trace;
use trace::{compare, Frame, Pilot};

impl Pilot {
    fn replay(&self, cue: &Path, control: bool) -> Result<Vec<Frame>, String> {
        // Same fresh card, controller and flip definition as Run::race.
        let mut m = Machine::boot(cue, Some(Vec::new()))?;
        let mut frames = Vec::with_capacity(self.flips.len());
        for (i, &mask) in self.tape.iter().enumerate() {
            let before = m.bus.gpu.display_area();
            m.set_pad(mask);
            m.tick()?;
            let tick = i + 1;
            if m.ticks != tick as u64 {
                return Err(format!("expected tick {tick}, got {}", m.ticks));
            }
            if tick < self.first {
                continue;
            }
            let after = m.bus.gpu.display_area();
            let flip = (before.x, before.y) != (after.x, after.y);
            if control && flip != self.flips[tick - self.first] {
                return Err(format!(
                    "control cadence differs at tick {tick}, check pilot and disc revisions"
                ));
            }
            let (rgba, width, height) = m.display();
            let hash = crate::machine::image_hash(&rgba);
            frames.push(Frame {
                image: (width, height, hash),
                flip,
                polls: m.bus.port1_completed_polls(),
            });
        }
        Ok(frames)
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let parallel = args.first().is_some_and(|arg| arg == "--parallel");
    let args = if parallel { &args[1..] } else { args };
    let [pilot, control, trial, out] = args else {
        return Err(
            "usage: journey-drive locked [--parallel] PILOT_DIR CONTROL.cue TRIAL.cue NEW_DIR"
                .into(),
        );
    };
    for var in ["WO_JIT", "WO_DIGITAL", "WO_STALL"] {
        if std::env::var_os(var).is_some() {
            return Err(format!("unset {var} for locked comparisons"));
        }
    }
    let read = |name: &str| {
        fs::read_to_string(Path::new(pilot).join(name)).map_err(|e| format!("{name}: {e}"))
    };
    let tape = read("tape.txt")?;
    let cadence = read("lap-cadence.csv")?;
    let pilot = Pilot::parse(&tape, &cadence)?;
    let out = Path::new(out);
    fs::create_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let write = |name: &str, text: &str| {
        fs::write(out.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    write("tape.txt", &tape)?;
    write("lap-cadence.csv", &cadence)?;
    let baseline = || pilot.replay(Path::new(control), true);
    let candidate = || pilot.replay(Path::new(trial), false);
    let (a, b) = if parallel {
        // Construct each console on its own thread. Share only the immutable
        // pilot and join even on error, reporting a bad control first.
        std::thread::scope(|scope| -> Result<_, String> {
            let worker = std::thread::Builder::new()
                .name("trial".into())
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, candidate)
                .map_err(|e| format!("start trial: {e}"))?;
            let control = baseline();
            let result = worker.join().map_err(|_| "trial replay panicked");
            Ok((control?, result??))
        })?
    } else {
        (baseline()?, candidate()?)
    };
    let (csv, stats) = compare(&pilot, &a, &b)?;
    write("frames.csv", &csv)?;
    let summary = format!("control={control}\ntrial={trial}\n{stats}");
    write("summary.txt", &summary)?;
    print!("{summary}");
    Ok(())
}

/// `journey-drive cost PILOT_DIR DISC.cue OUT.csv`: replay a tape on one disc, attribute every
/// instruction of the lap (the `WO_STALL` table) and write each displayed picture's hash to
/// OUT.csv.frames. Two gate builds given the same tape draw the same pictures, so their tables
/// compare instruction and stall counts for the same work, whatever the speed of either.
pub fn cost(args: &[String]) -> Result<(), String> {
    let [dir, cue, out] = args else {
        return Err("usage: journey-drive cost PILOT_DIR DISC.cue OUT.csv".into());
    };
    let read = |name: &str| {
        fs::read_to_string(Path::new(dir).join(name)).map_err(|e| format!("{name}: {e}"))
    };
    let pilot = Pilot::parse(&read("tape.txt")?, &read("lap-cadence.csv")?)?;
    let mut m = Machine::boot(Path::new(cue), Some(Vec::new()))?;
    m.cpu.set_cpu_cycle_profile_enabled(true);
    let mut table = crate::stall::Stall::create(out)?;
    table.bucket_start = Some(pilot.first as u64);
    m.stall = Some(table);
    let mut pictures = String::from("tick,hash,gpu\n");
    for (i, &mask) in pilot.tape.iter().enumerate() {
        if i + 1 == pilot.first {
            m.stall.as_mut().unwrap().last = m.cpu.cpu_cycle_profile();
            m.stall_active = true;
        }
        let before = m.bus.gpu.display_area();
        m.set_pad(mask);
        m.tick()?;
        let after = m.bus.gpu.display_area();
        if i + 1 >= pilot.first && (before.x, before.y) != (after.x, after.y) {
            let gpu: u64 = m.bus.gpu.gp0_timing_histogram().iter().sum();
            pictures.push_str(&format!("{},{:016x},{gpu}\n", i + 1, crate::machine::image_hash(&m.display().0)));
        }
    }
    m.stall.as_mut().unwrap().flush(pilot.tape.len() as u64)?;
    fs::write(format!("{out}.frames"), pictures).map_err(|e| format!("{out}.frames: {e}"))
}
