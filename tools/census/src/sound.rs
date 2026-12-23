//! Bounded retail VAB metadata according to original PSX26 LIBSND.H.
pub fn program_samples(vh: &[u8]) -> Result<Vec<u16>, String> {
    if vh.len() < 2080 || &vh[..4] != b"pBAV" {
        return Err("invalid retail VAB header/program table".into());
    }
    let word = |offset| u16::from_le_bytes([vh[offset], vh[offset + 1]]);
    let programs = word(18) as usize;
    let tones = word(20) as usize;
    let samples = word(22) as usize;
    if programs == 0 || programs > 128 || tones != programs || samples != programs {
        return Err("unsupported VAB layout: expected dense one-tone programs".into());
    }
    let required = 2080 + programs * 512 + 512;
    if vh.len() < required {
        return Err("truncated VAB tone/sample-size tables".into());
    }
    let mut result = Vec::new();
    for program in 0..128 {
        let count = vh[32 + program * 16];
        if program >= programs {
            if count != 0 {
                return Err("non-dense VAB program table".into());
            }
            continue;
        }
        let tone = 2080 + program * 512;
        let parent = word(tone + 20) as usize;
        let sample = word(tone + 22);
        if count != 1 || parent != program || sample == 0 || sample as usize > samples {
            return Err(format!(
                "invalid VAB program {program} tone/sample reference"
            ));
        }
        result.push(sample);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_or_unsupported_vab_never_shrinks_inventory() {
        let mut vh = vec![0; 2080 + 512 + 512];
        vh[..4].copy_from_slice(b"pBAV");
        for offset in [18, 20, 22] {
            vh[offset] = 1;
        }
        vh[32] = 1;
        vh[2102] = 1;
        assert_eq!(program_samples(&vh).unwrap(), vec![1]);
        assert!(program_samples(&vh[..2100]).is_err());
        vh[2102] = 2;
        assert!(program_samples(&vh).is_err());
        vh[2102] = 1;
        vh[48] = 1;
        assert!(program_samples(&vh).is_err());
    }
}
