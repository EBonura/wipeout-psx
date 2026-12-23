//! Read-only fleet observation from a normal guest RAM dump.
#![allow(dead_code)]
#[path = "../../../game/src/fx.rs"]
mod fx;
#[path = "../../../game/src/psx.rs"]
mod psx;
#[path = "../../../game/src/rate.rs"]
mod rate;
#[path = "../../../game/src/ship.rs"]
mod ship;
#[path = "../../../game/src/wall.rs"]
mod wall;
#[path = "../../../game/src/world.rs"]
mod world;
mod sizes {
    pub const SECTIONS_MAX: usize = 593;
}
mod weapons {
    pub mod kind {
        pub const MINE: u8 = 3;
        pub const MISSILE: u8 = 2;
        pub const ROCKET: u8 = 1;
        pub const EBOLT: u8 = 5;
        pub const SHIELD: u8 = 8;
    }
}
fn main() {
    use std::mem::{offset_of, size_of};
    let mut args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "run") {
        assert_eq!(
            args.len(),
            6,
            "run FRONTEND PORT_CUE NEW_OUTPUT_DIR racing|finished"
        );
        let out = std::path::PathBuf::from(&args[4]);
        std::fs::create_dir(&out).expect("output directory must be new");
        let log = std::fs::File::create(out.join("frontend.log")).unwrap();
        let status = std::process::Command::new(&args[2])
            .args(["launch", "--path", &args[3], "--stop-at-poll", "28000", "--steps", "20000000000", "--press",
                "80:cross:4,779:start:4,879:cross:4,959:cross:4,1019:down:4,1039:cross:4,1119:cross:4,1199:cross:4,1279:cross:4,2200:triangle:4"])
            .arg("--config-dir").arg(out.join("cfg"))
            .arg("--dump-ram").arg(out.join("ram.bin"))
            .arg("--dump-hw").arg(out.join("frame.ppm"))
            .stdout(log.try_clone().unwrap()).stderr(log)
            .status().expect("retained frontend must be executable");
        assert!(status.success(), "normal capture failed");
        assert!(
            std::fs::read_to_string(out.join("frontend.log"))
                .unwrap()
                .contains("port1-polls=28000"),
            "capture did not reach its poll limit before the instruction cap"
        );
        args = vec![
            args[0].clone(),
            out.join("ram.bin").to_string_lossy().into_owned(),
            args[5].clone(),
        ];
    }
    let ram = std::fs::read(args.get(1).expect("RAM dump path")).unwrap();
    assert_eq!(ram.len(), 2 * 1024 * 1024);
    let stride = size_of::<ship::Ship>();
    let pilot = offset_of!(ship::Ship, pilot);
    let team = offset_of!(ship::Ship, team);
    let player = offset_of!(ship::Ship, player);
    let lap = offset_of!(ship::Ship, lap);
    let flags = offset_of!(ship::Ship, flags);
    let max_lap = offset_of!(ship::Ship, max_lap);
    let rank = offset_of!(ship::Ship, position_rank);
    println!("layout stride={stride} pilot={pilot} team={team} player={player} lap={lap} max_lap={max_lap} flags={flags} rank={rank}");
    let mut found = 0;
    for base in (0..ram.len() - stride * 8).step_by(4) {
        let mut seen = 0u16;
        let mut humans = 0;
        let valid = (0..8).all(|i| {
            let p = base + i * stride;
            let n = ram[p + pilot];
            if n >= 8 || seen & (1 << n) != 0 || ram[p + team] != n / 2 || ram[p + player] > 1 {
                return false;
            }
            seen |= 1 << n;
            humans += ram[p + player];
            true
        });
        if !valid || humans != 1 {
            continue;
        }
        // Race::new returns its initialized fleet by value, leaving an
        // all-lap-zero constructor copy on the stack. This observer is
        // specifically for a progressed ordinary race, never initial setup.
        let progressed = (0..8).any(|i| {
            let p = base + i * stride;
            ram[p + player] == 0
                && i32::from_le_bytes(ram[p + lap..p + lap + 4].try_into().unwrap()) > 0
        });
        if !progressed {
            continue;
        }
        found += 1;
        println!("fleet=0x{:08x}", 0x80000000u32 + base as u32);
        for i in 0..8 {
            let p = base + i * stride;
            let read = |o| i32::from_le_bytes(ram[p + o..p + o + 4].try_into().unwrap());
            println!(
                "ship={i} pilot={} human={} lap={} max_lap={} flags={:08x} rank={}",
                ram[p + pilot],
                ram[p + player],
                read(lap),
                read(max_lap),
                read(flags),
                ram[p + rank]
            );
            if ram[p + player] == 0 && args.len() > 2 {
                assert!(
                    read(lap) >= 4,
                    "rival {i} must naturally complete three laps"
                );
                let expected = match args[2].as_str() {
                    "racing" => ship::flags::RACING,
                    "finished" => 0,
                    _ => panic!("expected racing or finished"),
                };
                assert_eq!(
                    read(flags) as u32 & ship::flags::RACING,
                    expected,
                    "rival {i} finish flag"
                );
            }
        }
    }
    assert_eq!(
        found, 1,
        "fleet must be uniquely established; no guessed RAM address"
    );
}

// Import only these portable SDK modules, without building the SDK project.
extern crate self as psx_math;
#[path = "../../../.psoxide/sdk/crates/psx-math/src/int32.rs"]
pub mod int32;
#[path = "../../../.psoxide/sdk/crates/psx-math/src/sincos.rs"]
pub mod sincos;
