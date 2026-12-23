//! XA/STR container metadata. This does not decode video or prove playback.
#[derive(Debug)]
pub struct Inventory {
    pub frames: u32,
    pub width: u16,
    pub height: u16,
    pub video: usize,
    pub audio: usize,
    pub other: usize,
}
pub fn inventory(raw: &[u8]) -> Result<Inventory, String> {
    if raw.is_empty() || raw.len() % 2336 != 0 {
        return Err("invalid XA sector extent".into());
    }
    let mut result = Inventory {
        frames: 0,
        width: 0,
        height: 0,
        video: 0,
        audio: 0,
        other: 0,
    };
    let mut pending: Option<(u32, u16, u16, u32)> = None;
    let mut channel = None;
    for (i, sector) in raw.chunks_exact(2336).enumerate() {
        if sector[..4] != sector[4..8] {
            return Err(format!("XA sector {i} subheader copies differ"));
        }
        let mode = sector[2];
        if mode & 4 != 0 {
            if mode & 32 == 0 {
                return Err(format!("XA audio sector {i} is not Form2"));
            }
            let pair = (sector[0], sector[1]);
            if channel.is_some_and(|c| c != pair) {
                return Err("multiple movie audio channels require review".into());
            }
            channel = Some(pair);
            result.audio += 1;
            continue;
        }
        let data = &sector[8..];
        let word = |n| u16::from_le_bytes([data[n], data[n + 1]]);
        let long = |n| u32::from_le_bytes(data[n..n + 4].try_into().unwrap());
        if long(0) != 0x80010160 {
            result.other += 1;
            continue;
        }
        if mode & 32 != 0 {
            return Err("STR video sector unexpectedly Form2".into());
        }
        let index = word(4);
        let count = word(6);
        let frame = long(8);
        let size = long(12);
        let width = word(16);
        let height = word(18);
        if count == 0
            || count > 32
            || index >= count
            || size == 0
            || size as usize > usize::from(count) * 2016
            || width == 0
            || height == 0
            || width % 16 != 0
            || height % 16 != 0
        {
            return Err(format!("invalid STR frame metadata sector {i}"));
        }
        if index == 0 {
            if pending.is_some() || frame != result.frames + 1 {
                return Err(format!("missing/reordered STR frame sector {i}"));
            }
            if result.frames == 0 {
                (result.width, result.height) = (width, height);
            }
            if (width, height) != (result.width, result.height) {
                return Err("movie dimensions change".into());
            }
            pending = Some((frame, count, 0, size));
        }
        let Some((number, chunks, next, bytes)) = pending else {
            return Err("STR frame starts without first chunk".into());
        };
        if (number, chunks, next, bytes) != (frame, count, index, size) {
            return Err(format!("STR chunk discontinuity sector {i}"));
        }
        result.video += 1;
        if index + 1 == count {
            result.frames = frame;
            pending = None;
        } else {
            pending = Some((frame, count, index + 1, size));
        }
    }
    if pending.is_some() || result.frames == 0 {
        return Err("movie incomplete or contains no video frames".into());
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_or_reordered_movie_is_visible() {
        let mut raw = vec![0; 2336];
        raw[8..12].copy_from_slice(&0x80010160u32.to_le_bytes());
        raw[14..16].copy_from_slice(&1u16.to_le_bytes());
        raw[16..20].copy_from_slice(&1u32.to_le_bytes());
        raw[20..24].copy_from_slice(&16u32.to_le_bytes());
        raw[24..26].copy_from_slice(&320u16.to_le_bytes());
        raw[26..28].copy_from_slice(&192u16.to_le_bytes());
        assert_eq!(inventory(&raw).unwrap().frames, 1);
        raw[14..16].copy_from_slice(&2u16.to_le_bytes());
        assert!(inventory(&raw).is_err());
        raw[12..14].copy_from_slice(&1u16.to_le_bytes());
        assert!(inventory(&raw).is_err());
        raw[4] = 1;
        assert!(inventory(&raw).is_err());
    }
}
