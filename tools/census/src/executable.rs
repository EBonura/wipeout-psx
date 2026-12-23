//! Retail executable metadata only. Strings corroborate original presence,
//! never runtime implementation or journey coverage.
use std::collections::BTreeMap;

pub fn boot_path(config: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(config).map_err(|_| "non-UTF8 SYSTEM.CNF")?;
    let mut paths = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("BOOT") {
            let value = value.trim();
            let path = value
                .strip_prefix("cdrom:")
                .ok_or("unsupported BOOT prefix")?;
            let path = path.trim_start_matches('\\').replace('\\', "/");
            let path = path.split(';').next().unwrap_or("");
            if path.is_empty()
                || path
                    .split('/')
                    .any(|p| p.is_empty() || p == ".." || p == ".")
            {
                return Err("invalid BOOT path".into());
            }
            paths.push(path.to_string());
        }
    }
    if paths.len() != 1 {
        return Err("expected exactly one BOOT declaration".into());
    }
    Ok(paths.remove(0))
}

pub fn strings(bytes: &[u8]) -> Result<BTreeMap<String, Vec<usize>>, String> {
    if bytes.len() < 2048 || &bytes[..8] != b"PS-X EXE" {
        return Err("retail BOOT is not a PS-X executable".into());
    }
    let declared = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
    if declared > bytes.len() - 2048 {
        return Err("truncated PS-X executable payload".into());
    }
    let mut result = BTreeMap::<String, Vec<usize>>::new();
    let mut start = 2048;
    for end in 2048..2048 + declared {
        if bytes[end] == 0 && end - start >= 3 {
            let value = std::str::from_utf8(&bytes[start..end]).map_err(|_| "invalid ASCII run")?;
            result.entry(value.to_string()).or_default().push(start);
        }
        if !(32..=126).contains(&bytes[end]) {
            start = end + 1;
        }
    }
    Ok(result)
}

/// Direct MIPS argument-zero filename constructions followed by a JAL.
/// Returns static call metadata only; execution and callee behavior need review.
pub fn filename_calls(bytes: &[u8], offset: usize) -> Result<Vec<(u32, u32)>, String> {
    strings(bytes)?;
    let base = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let declared = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
    if offset >= 2048 + declared || declared as u64 + u64::from(base) > u64::from(u32::MAX) {
        return Err("filename outside addressable executable payload".into());
    }
    let address = base
        .checked_add(
            u32::try_from(offset.checked_sub(2048).ok_or("string outside payload")?)
                .map_err(|_| "offset overflow")?,
        )
        .ok_or("address overflow")?;
    let words: Vec<u32> = bytes[2048..2048 + declared]
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let mut result = Vec::new();
    for (i, &instruction) in words.iter().enumerate() {
        if instruction >> 26 != 15 || (instruction >> 16) & 31 != 4 {
            continue;
        }
        let high = (instruction & 0xffff) << 16;
        for (j, &next) in words.iter().enumerate().skip(i + 1).take(4) {
            if !matches!(next >> 26, 9 | 13) || (next >> 21) & 31 != 4 || (next >> 16) & 31 != 4 {
                if clobbers_a0(next) || transfers_control(next) {
                    break;
                }
                continue;
            }
            let resolved = if next >> 26 == 9 {
                high.wrapping_add((next as i16) as i32 as u32)
            } else {
                high | (next & 0xffff)
            };
            if resolved != address {
                break;
            }
            for (k, &call) in words.iter().enumerate().skip(j + 1).take(8) {
                if call >> 26 == 3 {
                    if words.get(k + 1).is_none_or(|delay| clobbers_a0(*delay)) {
                        break;
                    }
                    let pc = base + (k as u32) * 4;
                    result.push((pc, ((pc + 4) & 0xf0000000) | ((call & 0x03ffffff) << 2)));
                    break;
                }
                if clobbers_a0(call) || transfers_control(call) {
                    break;
                }
            }
            // The low-half construction consumes the LUI state. A later
            // ADDIU uses the resulting address, not the original high half.
            break;
        }
    }
    result.sort();
    result.dedup();
    Ok(result)
}

fn clobbers_a0(word: u32) -> bool {
    match word >> 26 {
        0 => (word >> 11) & 31 == 4 && !matches!(word & 63, 8 | 9 | 12 | 13 | 17 | 19 | 24..=27),
        8..=15 | 32..=38 | 48 => (word >> 16) & 31 == 4,
        16..=19 => (word >> 21) & 31 == 0 && (word >> 16) & 31 == 4,
        _ => false,
    }
}
fn transfers_control(word: u32) -> bool {
    matches!(word >> 26, 1..=7)
        || word >> 26 == 0 && matches!(word & 63, 8 | 9 | 12 | 13)
        || matches!(word >> 26, 16..=19) && (word >> 21) & 31 == 8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overwritten_or_branching_filename_arguments_are_not_calls() {
        let mut bytes = vec![0; 2112];
        bytes[..8].copy_from_slice(b"PS-X EXE");
        bytes[24..28].copy_from_slice(&0x80100000u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&64u32.to_le_bytes());
        let write = |bytes: &mut Vec<u8>, index: usize, word: u32| {
            bytes[2048 + index * 4..2052 + index * 4].copy_from_slice(&word.to_le_bytes())
        };
        write(&mut bytes, 0, 0x3c048010);
        write(&mut bytes, 1, 0x24840030);
        write(&mut bytes, 3, 0x0c040020);
        assert_eq!(
            filename_calls(&bytes, 2096).unwrap(),
            vec![(0x8010000c, 0x80100080)]
        );
        write(&mut bytes, 2, 0x00002021);
        assert!(filename_calls(&bytes, 2096).unwrap().is_empty());
        write(&mut bytes, 2, 0x24840030);
        assert!(filename_calls(&bytes, 2096).unwrap().is_empty());
        write(&mut bytes, 2, 0x10000000);
        assert!(filename_calls(&bytes, 2096).unwrap().is_empty());
        for barrier in [
            0x00002010, 0x00002012, 0x0000000c, 0x0000000d, 0x41000000, 0x45000000,
        ] {
            write(&mut bytes, 2, barrier);
            assert!(
                filename_calls(&bytes, 2096).unwrap().is_empty(),
                "barrier {barrier:08x}"
            );
        }
        write(&mut bytes, 2, 0);
        write(&mut bytes, 4, 0x00002021);
        assert!(filename_calls(&bytes, 2096).unwrap().is_empty());
    }
    #[test]
    fn boot_rejects_duplicates_and_traversal() {
        assert_eq!(
            boot_path(b"BOOT = cdrom:\\SLES_000.10;1\r\n").unwrap(),
            "SLES_000.10"
        );
        assert!(boot_path(b"BOOT=cdrom:../X").is_err());
        assert!(boot_path(b"BOOT=cdrom:X\nBOOT=cdrom:Y").is_err());
    }
    #[test]
    fn strings_require_complete_declared_payload() {
        let mut bytes = vec![0; 2056];
        bytes[..8].copy_from_slice(b"PS-X EXE");
        bytes[28..32].copy_from_slice(&8u32.to_le_bytes());
        bytes[2048..2056].copy_from_slice(b"FIRESTAR");
        assert!(strings(&bytes).unwrap().is_empty());
        bytes.push(0);
        bytes[28..32].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(strings(&bytes).unwrap()["FIRESTAR"], vec![2048]);
        bytes[28..32].copy_from_slice(&10u32.to_le_bytes());
        assert!(strings(&bytes).is_err());
    }
}
