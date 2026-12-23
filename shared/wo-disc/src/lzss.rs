//! The LZSS variant the `.CMP` texture archives use: a 13-bit window
//! index, a 4-bit length, a flag bit per token, MSB first.

const INDEX_BITS: u32 = 13;
const LENGTH_BITS: u32 = 4;
const WINDOW: usize = 1 << INDEX_BITS;
const BREAK_EVEN: usize = (1 + INDEX_BITS as usize + LENGTH_BITS as usize) / 9;

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    rack: u8,
    mask: u8,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<bool, String> {
        if self.mask == 0x80 {
            self.rack = *self.data.get(self.at).ok_or("LZSS stream ends early")?;
            self.at += 1;
        }
        let set = self.rack & self.mask != 0;
        self.mask = self.mask.rotate_right(1);
        Ok(set)
    }

    fn bits(&mut self, n: u32) -> Result<usize, String> {
        let mut value = 0;
        for _ in 0..n {
            value = value << 1 | self.bit()? as usize;
        }
        Ok(value)
    }
}

pub fn decompress(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    if expected > 64 * 1024 * 1024 {
        return Err("CMP expanded size exceeds the 64 MiB limit".into());
    }
    let mut out = Vec::with_capacity(expected);
    let mut window = [0u8; WINDOW];
    let mut pos = 1;
    let mut bits = Bits {
        data,
        at: 0,
        rack: 0,
        mask: 0x80,
    };
    loop {
        if bits.bit()? {
            let byte = bits.bits(8)? as u8;
            out.push(byte);
            if out.len() > expected {
                return Err("LZSS exceeds declared archive size".into());
            }
            window[pos] = byte;
            pos = (pos + 1) % WINDOW;
        } else {
            let from = bits.bits(INDEX_BITS)?;
            if from == 0 {
                break;
            }
            let len = bits.bits(LENGTH_BITS)? + BREAK_EVEN;
            for i in 0..=len {
                let byte = window[(from + i) % WINDOW];
                out.push(byte);
                if out.len() > expected {
                    return Err("LZSS exceeds declared archive size".into());
                }
                window[pos] = byte;
                pos = (pos + 1) % WINDOW;
            }
        }
    }
    if out.len() != expected {
        return Err(format!(
            "LZSS produced {} bytes, the archive says {expected}",
            out.len()
        ));
    }
    Ok(out)
}

/// Splits a `.CMP` archive into its decompressed entries (TIM images).
pub fn archive(bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let word = |i: usize| -> Result<usize, String> {
        let b = bytes.get(i * 4..i * 4 + 4).ok_or("CMP header is short")?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let count = word(0)?;
    if count == 0 || count > bytes.len().saturating_sub(4) / 4 {
        return Err("invalid CMP entry count".into());
    }
    let sizes = (1..=count).map(word).collect::<Result<Vec<_>, _>>()?;
    let expanded = sizes.iter().try_fold(0usize, |total, size| {
        total.checked_add(*size).ok_or("CMP size overflow")
    })?;
    let data = decompress(&bytes[4 + 4 * count..], expanded)?;
    let mut at = 0;
    Ok(sizes
        .iter()
        .map(|&size| {
            at += size;
            data[at - size..at].to_vec()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_archive_does_not_shrink_inventory() {
        assert!(archive(&[]).is_err());
        assert!(archive(&(-1i32).to_le_bytes()).is_err());
        assert!(decompress(&[0xff; 4], 0).unwrap_err().contains("exceeds"));
        assert!(decompress(&[], 65 * 1024 * 1024)
            .unwrap_err()
            .contains("limit"));
    }
}
