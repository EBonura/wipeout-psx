//! The guest's linker (`-Clinker`, see build.rs `linker_flags`): rust-lld,
//! with the flat PS-EXE written from the ELF by load address.
//!
//! `ld.lld --oformat=binary` places every section by its run address and
//! ignores the load address (AT, AT>), so a section that runs where other
//! code runs cannot be stored anywhere in the flat image. This links an
//! ELF instead and writes the image from the loadable segments by their
//! physical (load) address, as the flat output would be for sections whose
//! two addresses agree. A link that asks for an ELF (psoxide-pgo's twin
//! adds `--oformat=elf` and sets `PSOXIDE_LINK_ELF`) passes straight
//! through.
//!
//! rustc runs this binary as `wo-tools -flavor gnu ...` (lib.rs dispatches
//! on `-flavor`).

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{Error, Result};

/// rust-lld from the toolchain rustc runs on (rustup sets
/// `RUSTUP_TOOLCHAIN` for it), or `WO_RUST_LLD`.
fn rust_lld() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("WO_RUST_LLD") {
        return Ok(PathBuf::from(path));
    }
    let output = |args: &[&str]| -> Result<String> {
        let out = Command::new("rustc").args(args).output()?;
        if !out.status.success() {
            return Err(Error::new(format!("rustc {} failed", args.join(" "))));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let sysroot = output(&["--print", "sysroot"])?;
    let version = output(&["-vV"])?;
    let host = version
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .ok_or_else(|| Error::new("rustc -vV names no host"))?;
    Ok(Path::new(&sysroot).join("lib/rustlib").join(host).join("bin/rust-lld"))
}

fn lld(args: &[OsString]) -> Result<()> {
    let tool = rust_lld()?;
    let status = Command::new(&tool).args(args).status()?;
    if !status.success() {
        return Err(Error { message: String::new(), status: status.code().unwrap_or(1) });
    }
    Ok(())
}

/// The flat image of a little-endian ELF32, as `objcopy -O binary` writes
/// it: every allocated section with contents at its load address (its
/// segment's physical address plus its offset in the segment), from the
/// lowest one, gaps zero.
pub fn flat_image(elf: &[u8]) -> Result<Vec<u8>> {
    Ok(split_image(elf)?.0)
}

/// Sections stored at or past this load address are not part of the image
/// the BIOS loads: [`split_image`] returns them apart (the split screen's
/// code, overlay.rs `SPLIT_LMA`).
pub const TAIL_LMA: u32 = 0x8020_0000;

/// [`flat_image`], with the sections stored at or past [`TAIL_LMA`] as a
/// second image of their own (empty when there are none).
pub fn split_image(elf: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let bad = || Error::new("the guest link is not a little-endian ELF32");
    if elf.get(..4) != Some(b"\x7fELF") || elf.get(4) != Some(&1) || elf.get(5) != Some(&1) {
        return Err(bad());
    }
    let u16_at = |at: usize| elf.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(bad);
    let u32_at = |at: usize| elf.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(bad);
    let (phoff, phentsize, phnum) = (u32_at(0x1C)? as usize, u16_at(0x2A)? as usize, u16_at(0x2C)? as usize);
    let (shoff, shentsize, shnum) = (u32_at(0x20)? as usize, u16_at(0x2E)? as usize, u16_at(0x30)? as usize);
    // PT_LOAD segments: (file offset, file size, physical address).
    let mut loads = Vec::new();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if u32_at(ph)? == 1 {
            loads.push((u32_at(ph + 4)?, u32_at(ph + 0x10)?, u32_at(ph + 0x0C)?));
        }
    }
    let mut sections = Vec::new();
    for i in 0..shnum {
        let sh = shoff + i * shentsize;
        let (kind, flags, offset, size) = (u32_at(sh + 4)?, u32_at(sh + 8)?, u32_at(sh + 0x10)?, u32_at(sh + 0x14)? as usize);
        // SHF_ALLOC, not SHT_NOBITS (.bss is memory only).
        if flags & 2 == 0 || kind == 8 || size == 0 {
            continue;
        }
        let &(p_offset, _, paddr) = loads
            .iter()
            .find(|&&(o, s, _)| offset >= o && offset as usize + size <= (o + s) as usize)
            .ok_or_else(|| Error::new("an allocated section of the guest link lies in no segment"))?;
        let bytes = elf.get(offset as usize..offset as usize + size).ok_or_else(bad)?;
        sections.push((paddr + (offset - p_offset), bytes));
    }
    let (tail, sections): (Vec<_>, Vec<_>) = sections.into_iter().partition(|(lma, _)| *lma >= TAIL_LMA);
    let lay = |sections: &[(u32, &[u8])]| -> Vec<u8> {
        let Some(base) = sections.iter().map(|(a, _)| *a).min() else { return Vec::new() };
        let end = sections.iter().map(|(a, b)| (*a - base) as usize + b.len()).max().unwrap_or(0);
        let mut image = vec![0u8; end];
        for (lma, bytes) in sections {
            let at = (lma - base) as usize;
            image[at..at + bytes.len()].copy_from_slice(bytes);
        }
        image
    };
    if sections.is_empty() {
        return Err(Error::new("the guest link has no loadable section"));
    }
    Ok((lay(&sections), lay(&tail)))
}

/// `wo-tools -flavor gnu ...`: link as rustc asked, the flat image by load
/// address when it asked for `--oformat=binary`.
pub fn main(args: &[String]) -> Result<()> {
    let wants_elf = std::env::var_os("PSOXIDE_LINK_ELF").is_some() || args.iter().any(|a| a == "--oformat=elf");
    let binary = args.iter().any(|a| a == "--oformat=binary");
    let os: Vec<OsString> = args.iter().map(OsString::from).collect();
    if wants_elf {
        // The profiling twin assigns split-only code a separate NOLOAD
        // address range. Resident functions have unambiguous addresses
        // in the training image cut from this ELF.
        let resident: Vec<OsString> = args
            .iter()
            .map(|a| match a.strip_prefix("-T") {
                Some(script) if script.ends_with("/wipeout.ld") => {
                    let dir = &script[..script.len() - "wipeout.ld".len()];
                    OsString::from(format!("-T{dir}wipeout-resident.ld"))
                }
                _ => OsString::from(a),
            })
            .collect();
        lld(&resident)?;
        // The resident twin deliberately keeps split-only functions in a
        // NOLOAD section beyond RAM. They have no bytes in the sampled image
        // and must not enter its scratchpad stack guard or profile code map.
        if let Some(map) = args.iter().find_map(|a| a.strip_prefix("-Map=")).map(PathBuf::from) {
            let text = fs::read_to_string(&map)?;
            fs::write(format!("{}.resident.full", map.display()), &text)?;
            fs::write(&map, race_as_text(&without_output_section(&text, ".race_split")))?;
        }
        return Ok(());
    }
    if !binary {
        return lld(&os);
    }
    let at = args
        .iter()
        .position(|a| a == "-o")
        .ok_or_else(|| Error::new("the guest link names no -o output"))?;
    let out = PathBuf::from(&args[at + 1]);
    let elf = out.with_extension("elf");
    let mut forwarded: Vec<OsString> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--oformat=binary" {
            i += 1;
            continue;
        }
        if i == at + 1 {
            forwarded.push(elf.clone().into_os_string());
        } else {
            forwarded.push(OsString::from(&args[i]));
        }
        i += 1;
    }
    lld(&forwarded)?;
    let (image, tail) = split_image(&fs::read(&elf)?)?;
    fs::write(&out, image)?;
    // The split screen's code, cut from the image: beside the link map,
    // whose rows for it move to `<map>.full` (the hazard tools see only
    // what the BIOS loads; `overlay::finish` proves the split code).
    let map = args.iter().find_map(|a| a.strip_prefix("-Map=")).map(PathBuf::from);
    let tail_path = |map: &Path| PathBuf::from(format!("{}.split.raw", map.display()));
    let full_path = |map: &Path| PathBuf::from(format!("{}.full", map.display()));
    if let Some(map) = &map {
        let _ = fs::remove_file(tail_path(map));
        let _ = fs::remove_file(full_path(map));
    }
    if !tail.is_empty() {
        let map = map.ok_or_else(|| Error::new("the guest link stores code past RAM but writes no -Map"))?;
        fs::write(tail_path(&map), &tail)?;
        let text = fs::read_to_string(&map)?;
        fs::write(full_path(&map), &text)?;
        fs::write(&map, race_as_text(&without_output_section(&text, ".race_split")))?;
    }
    Ok(())
}

/// The map with the race region's header row named `.text`: psoxide-pgo's
/// layout reads only `.text`, and the race loop must be in its call graph
/// (the SDK pinned here, 934f0407e, has no way to name other sections).
/// The hazard tools bound code by `__text_start`..`__text_end`, which
/// already span the region, and `overlay::finish` reads `<map>.full`.
pub fn race_as_text(map: &str) -> String {
    let mut out = String::new();
    for line in map.lines() {
        match line.strip_suffix(" .race") {
            Some(head) if line.split_whitespace().count() == 5 => {
                out.push_str(head);
                out.push_str(" .text");
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// An ld.lld map without one output section's rows (its header row and
/// everything up to the next output section).
pub fn without_output_section(map: &str, name: &str) -> String {
    // An output section row: four number columns, one space, the name.
    let header = |line: &str| {
        let mut rest = line;
        for _ in 0..4 {
            rest = rest.trim_start();
            let Some(end) = rest.find(' ') else { return false };
            if !rest[..end].bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            rest = &rest[end..];
        }
        rest.starts_with(" .")
    };
    let mut out = String::new();
    let mut skipping = false;
    for line in map.lines() {
        if header(line) {
            skipping = line.split_whitespace().nth(4) == Some(name);
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resident_profile_map_excludes_unloaded_split_stack_entry() {
        let full = "80010000 80010000 40 4 .text\n80010000 80010000 40 1 resident_stack_entry\n80200000 80200000 80 4 .race_split\n80200020 80200020 40 1 split_stack_entry\n80011000 80011000 40 4 .race\n80011000 80011000 40 1 race_loop\n80012000 80012000 10 4 .data\n";
        let sampled = race_as_text(&without_output_section(full, ".race_split"));
        assert!(sampled.contains("resident_stack_entry"));
        assert!(sampled.contains("race_loop"));
        assert!(sampled.contains("80011000 80011000 40 4 .text"));
        assert!(sampled.contains(".data"));
        assert!(!sampled.contains("split_stack_entry"));
        assert!(!sampled.contains("80200000"));
    }

    /// A minimal ELF32: two sections in two segments, the second stored
    /// past the first by load address though both run at one address.
    #[test]
    fn drops_one_output_section_from_a_map() {
        let map = "     VMA      LMA     Size Align Out     In      Symbol
80010000 80010000       10     4 .text
80010000 80010000       10     4         a.o:(.text.f)
80010000 80010000        0     1                 f
80010000 80200000        8     4 .race_split
80010000 80200000        8     4         a.o:(.text.g)
80010000 80200000        0     1                 g
80010010 80010010        4     4 .data
";
        let out = without_output_section(map, ".race_split");
        assert!(out.contains(".text.f") && out.contains(".data"));
        assert!(!out.contains("race_split") && !out.contains(".text.g"));
    }

    #[test]
    fn names_the_race_region_text() {
        let map = "80022000 80022000     1000  4096 .race\n80022000 80022000       10     4         a.o:(.text.race_x)\n";
        let out = race_as_text(map);
        assert!(out.starts_with("80022000 80022000     1000  4096 .text\n"));
        assert!(out.contains("(.text.race_x)"));
    }

    #[test]
    fn places_sections_by_load_address() {
        let mut elf = vec![0u8; 0x200];
        elf[..6].copy_from_slice(b"\x7fELF\x01\x01");
        let put = |elf: &mut Vec<u8>, at: usize, v: u32| elf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut elf, 0x1C, 0x34);
        put(&mut elf, 0x20, 0x100);
        elf[0x2A..0x2C].copy_from_slice(&32u16.to_le_bytes());
        elf[0x2C..0x2E].copy_from_slice(&2u16.to_le_bytes());
        elf[0x2E..0x30].copy_from_slice(&40u16.to_le_bytes());
        elf[0x30..0x32].copy_from_slice(&3u16.to_le_bytes());
        for (at, offset, paddr) in [(0x34, 0x80, 0x8000_F800u32), (0x54, 0x90, 0x8000_F810)] {
            put(&mut elf, at, 1);
            put(&mut elf, at + 4, offset);
            put(&mut elf, at + 8, 0x8001_0000);
            put(&mut elf, at + 12, paddr);
            put(&mut elf, at + 16, 4);
        }
        // Section 0 is the null section; 1 and 2 are allocated PROGBITS.
        for (sh, offset) in [(0x128, 0x80u32), (0x150, 0x90)] {
            put(&mut elf, sh + 4, 1);
            put(&mut elf, sh + 8, 2);
            put(&mut elf, sh + 0x10, offset);
            put(&mut elf, sh + 0x14, 4);
        }
        elf[0x80..0x84].copy_from_slice(&[1, 2, 3, 4]);
        elf[0x90..0x94].copy_from_slice(&[5, 6, 7, 8]);
        let image = flat_image(&elf).unwrap();
        assert_eq!(image.len(), 0x14);
        assert_eq!(&image[..4], &[1, 2, 3, 4]);
        assert_eq!(&image[0x10..], &[5, 6, 7, 8]);
    }
}
