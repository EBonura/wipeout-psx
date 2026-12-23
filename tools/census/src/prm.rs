#[derive(Debug)]
pub struct Object {
    pub name: String,
    pub offset: usize,
    pub vertices: usize,
    pub primitives: usize,
}

fn count(bytes: &[u8], at: usize) -> Result<usize, String> {
    let b = bytes.get(at..at + 2).ok_or("PRM count truncated")?;
    let n = i16::from_be_bytes([b[0], b[1]]);
    usize::try_from(n).map_err(|_| "negative PRM count".into())
}

/// Reads object boundaries without exporting geometry or textures.
/// Layout matches the existing host cooker and original LoadPrm records.
pub fn inventory(bytes: &[u8]) -> Result<Vec<Object>, String> {
    let mut at = 0usize;
    let mut objects = Vec::new();
    while at < bytes.len() {
        let offset = at;
        let header = bytes.get(at..at + 144).ok_or("PRM header truncated")?;
        let name =
            String::from_utf8_lossy(header[..16].split(|&b| b == 0).next().unwrap_or_default())
                .into_owned();
        let vertices = count(header, 16)?;
        let normals = count(header, 24)?;
        let primitives = count(header, 32)?;
        at = at
            .checked_add(144 + (vertices + normals) * 8)
            .ok_or("PRM offset overflow")?;
        if at > bytes.len() {
            return Err("PRM vectors truncated".into());
        }
        for _ in 0..primitives {
            let b = bytes
                .get(at..at + 4)
                .ok_or("PRM primitive header truncated")?;
            let kind = i16::from_be_bytes([b[0], b[1]]);
            let size = match kind {
                1 | 3 | 10 | 11 | 12 => 16,
                2 | 7 | 13 | 16 => 28,
                4 | 15 => 32,
                5 => 24,
                6 | 18 => 36,
                8 => 44,
                14 => 20,
                17 => 40,
                19 => 52,
                20 => 56,
                21 => 16,
                22 => 28,
                23 => 40,
                _ => return Err(format!("unsupported PRM primitive {kind} at {at}")),
            };
            at += size;
            if at > bytes.len() {
                return Err("PRM primitive truncated".into());
            }
        }
        objects.push(Object {
            name,
            offset,
            vertices,
            primitives,
        });
    }
    if objects.is_empty() {
        return Err("empty PRM inventory".into());
    }
    Ok(objects)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_and_unknown_records_fail_visibly() {
        assert!(inventory(&[0; 143]).is_err());
        let mut bytes = vec![0; 148];
        bytes[33] = 1;
        bytes[145] = 99;
        assert!(inventory(&bytes).unwrap_err().contains("unsupported"));
    }
    #[test]
    fn object_count_and_offsets_are_exact() {
        let bytes = vec![0; 288];
        let objects = inventory(&bytes).unwrap();
        assert_eq!(objects.len(), 2);
        assert_eq!(objects[1].offset, 144);
    }
}
