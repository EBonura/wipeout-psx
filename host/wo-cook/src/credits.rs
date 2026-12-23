//! The owner's native credits roster: 23 groups on the European disc,
//! including music licensing credits, 20 on the US disc. No text from the
//! retail executable is embedded in the source tree.
use crate::{iso::Disc, remote_angle::{self, CreditsLayout}};

const STRIDE: usize = 72;

pub fn cook(disc: &mut Disc) -> Result<Vec<u8>, String> {
    let (exe, revision) = remote_angle::executable(disc)?;
    extract(&exe, &revision.credits)
}

fn bytes(exe: &[u8], address: u32, length: usize) -> Result<&[u8], String> {
    let offset = address
        .checked_sub(0x80010000)
        .ok_or("credits pointer below executable")? as usize
        + 2048;
    exe.get(offset..offset + length)
        .ok_or_else(|| "credits pointer outside executable".into())
}

fn word(exe: &[u8], address: u32) -> Result<u32, String> {
    Ok(u32::from_le_bytes(
        bytes(exe, address, 4)?.try_into().unwrap(),
    ))
}

fn initializer(exe: &[u8], layout: &CreditsLayout) -> Result<Vec<u8>, String> {
    let mut data = vec![0; layout.groups * STRIDE];
    let mut registers = [None; 32];
    registers[0] = Some(0u32);
    // Reviewed InitCredits, including its JR RA delay slot. Reject any
    // changed instruction shape instead of executing unknown code.
    for address in (layout.init..=layout.ret + 4).step_by(4) {
        let instruction = word(exe, address)?;
        let rs = ((instruction >> 21) & 31) as usize;
        let rt = ((instruction >> 16) & 31) as usize;
        let immediate = instruction as i16 as i32 as u32;
        let source = || registers[rs].ok_or("credits initializer reads unknown register");
        match instruction >> 26 {
            15 => registers[rt] = Some((instruction & 65535) << 16),
            13 => registers[rt] = Some(source()? | (instruction & 65535)),
            9 => registers[rt] = Some(source()?.wrapping_add(immediate)),
            43 => {
                let destination = source()?
                    .wrapping_add(immediate)
                    .checked_sub(layout.base)
                    .ok_or("credits initializer store below roster")?
                    as usize;
                let value = registers[rt].ok_or("credits initializer stores unknown register")?;
                data.get_mut(destination..destination + 4)
                    .ok_or("credits initializer store outside roster")?
                    .copy_from_slice(&value.to_le_bytes());
            }
            0 if instruction == 0 => {}
            0 if instruction == 0x03e00008 && address == layout.ret => {}
            _ => return Err(format!("unsupported credits initializer at {address:08x}")),
        }
        registers[0] = Some(0);
    }
    Ok(data)
}

fn line(exe: &[u8], output: &mut Vec<u8>, pointer: u32, y: u16, title: bool) -> Result<(), String> {
    let text = bytes(exe, pointer, 32)?;
    let length = text
        .iter()
        .position(|b| *b == 0)
        .ok_or("unterminated credit line")?;
    if length == 0
        || !text[..length]
            .iter()
            .all(|b| b.is_ascii_graphic() || *b == b' ')
    {
        return Err("invalid credit line".into());
    }
    // Fixed 36-byte records permit allocation-free guest rendering.
    output.extend_from_slice(&y.to_le_bytes());
    output.extend_from_slice(&[u8::from(title), length as u8]);
    output.extend_from_slice(&text[..length]);
    output.resize(output.len() + 32 - length, 0);
    Ok(())
}

fn extract(exe: &[u8], layout: &CreditsLayout) -> Result<Vec<u8>, String> {
    let data = initializer(exe, layout)?;
    let mut output = Vec::new();
    let mut y = 0u16;
    for (index, group) in data.chunks_exact(STRIDE).enumerate() {
        let pointer = |offset| u32::from_le_bytes(group[offset..offset + 4].try_into().unwrap());
        let count = pointer(68) as usize;
        if count == 0 || count > 16 {
            return Err("invalid native credits group size".into());
        }
        line(exe, &mut output, pointer(0), y, true)?;
        y += 16;
        for name in 0..count {
            line(exe, &mut output, pointer(4 + name * 4), y, false)?;
            y += 12;
        }
        y += if index < layout.long_gap_from { 16 } else { 90 };
    }
    if output.len() != layout.records * 36 {
        return Err(format!("unexpected native credits roster size: {} records, expected {}", output.len() / 36, layout.records));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_angle::REVISIONS;

    #[test]
    fn initializer_rejects_unknown_reads_stores_and_instructions() {
        for revision in &REVISIONS {
            let mut exe = vec![0; 0x80000];
            let at = 2048 + revision.credits.init as usize - 0x80010000;
            for instruction in [0x25080001u32, 0xac080000, 0x08000000] {
                exe[at..at + 4].copy_from_slice(&instruction.to_le_bytes());
                assert!(initializer(&exe, &revision.credits).is_err());
            }
        }
    }

    fn roster(env: &str, revision: usize) -> Vec<u8> {
        let path = std::env::var_os(env).unwrap_or_else(|| panic!("set {env} to the owner disc"));
        let mut disc = Disc::open(std::path::Path::new(&path)).unwrap();
        let (exe, found) = remote_angle::executable(&mut disc).unwrap();
        assert_eq!(found.exe, REVISIONS[revision].exe);
        extract(&exe, &found.credits).unwrap()
    }

    #[test]
    fn native_owner_roster_and_spacing() {
        let roster = roster("WO_ANGLE_TEST_DISC", 0);
        assert_eq!(roster.len(), 93 * 36);
        assert_eq!(roster.chunks_exact(36).filter(|r| r[2] == 1).count(), 23);
        assert_eq!(u16::from_le_bytes(roster[36..38].try_into().unwrap()), 16);
        let last = roster.chunks_exact(36).last().unwrap();
        assert_eq!(u16::from_le_bytes(last[..2].try_into().unwrap()), 1770);
    }

    #[test]
    fn native_us_roster_and_spacing() {
        let roster = roster("WO_US_TEST_DISC", 1);
        assert_eq!(roster.len(), US_RECORDS * 36);
        assert_eq!(roster.chunks_exact(36).filter(|r| r[2] == 1).count(), 20);
        assert_eq!(u16::from_le_bytes(roster[36..38].try_into().unwrap()), 16);
        let last = roster.chunks_exact(36).last().unwrap();
        assert_eq!(u16::from_le_bytes(last[..2].try_into().unwrap()), US_LAST_Y);
    }
    const US_RECORDS: usize = 58;
    const US_LAST_Y: u16 = 1068;
}
