//! Owner-disc SDK lookup used by the remote driver, and the table of reviewed
//! retail executables the cooker accepts. Each region's executable is its own
//! revision: tables sit at different addresses and the credits roster differs.
use crate::iso::Disc;

/// Where the attract-credits roster is built and how it is laid out.
pub(crate) struct CreditsLayout {
    /// First instruction of `InitCredits`, and its `jr ra`.
    pub init: u32,
    pub ret: u32,
    /// Address of the first group record, and the number of 72-byte groups.
    pub base: u32,
    pub groups: usize,
    /// Groups from this index on are followed by the long final gap
    /// (`addiu s0, s0, 90` against 16): the display routine's own constant.
    pub long_gap_from: usize,
    /// Roster records the cooked file must hold.
    pub records: usize,
}

/// One reviewed retail executable.
pub(crate) struct Revision {
    pub exe: &'static str,
    len: usize,
    /// FNV-1a over the whole file: identifies a revision, not authenticity.
    fingerprint: u64,
    /// The 1025-entry SDK `ratan2` ratio table.
    angle_table: u32,
    pub credits: CreditsLayout,
}

pub(crate) const REVISIONS: [Revision; 2] = [
    Revision {
        exe: "SCES_000.10",
        len: 460800,
        fingerprint: 0x57d3d2794f3bca5c,
        angle_table: 0x8007c924,
        credits: CreditsLayout { init: 0x800615e0, ret: 0x80061c44, base: 0x800cf588, groups: 23, long_gap_from: 19, records: 93 },
    },
    // Europe v1.1 is SCES_000.10; the US disc boots SCUS_943.01. Addresses are
    // those the tools/ntsc-exe alignment gives for the same routines.
    Revision {
        exe: "SCUS_943.01",
        len: 454656,
        fingerprint: 0x41b7bffe096ec687,
        angle_table: 0x8007ae08,
        credits: CreditsLayout { init: 0x8005ffc8, ret: 0x80060408, base: 0x800cda6c, groups: 20, long_gap_from: 19, records: 58 },
    },
];

pub fn cook(disc: &mut Disc) -> Result<Vec<u8>, String> {
    let (exe, revision) = executable(disc)?;
    extract(&exe, revision)
}

/// The disc's boot executable and the revision it was recognised as.
pub(crate) fn executable(disc: &mut Disc) -> Result<(Vec<u8>, &'static Revision), String> {
    for revision in &REVISIONS {
        if let Ok(exe) = disc.read(revision.exe) {
            validate(&exe, revision)?;
            return Ok((exe, revision));
        }
    }
    Err("no reviewed retail executable (SCES_000.10 or SCUS_943.01) on the disc".into())
}

fn validate(exe: &[u8], revision: &Revision) -> Result<(), String> {
    // Bind the complete known executable before interpreting virtual addresses.
    let fingerprint = exe.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    if exe.len() != revision.len || fingerprint != revision.fingerprint {
        return Err(format!("{}: unknown executable layout", revision.exe));
    }
    Ok(())
}

fn extract(exe: &[u8], revision: &Revision) -> Result<Vec<u8>, String> {
    validate(exe, revision)?;
    let offset = 2048 + revision.angle_table as usize - 0x80010000usize;
    Ok(exe[offset..offset + 2050].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_or_truncated_revision_cannot_supply_a_table() {
        for revision in &REVISIONS {
            for exe in [Vec::new(), vec![0; revision.len], vec![0; revision.len - 1]] {
                assert!(extract(&exe, revision)
                    .unwrap_err()
                    .contains("unknown executable layout"));
            }
        }
    }

    fn check_disc(path: &std::ffi::OsStr, revision: &Revision) {
        let mut disc = Disc::open(std::path::Path::new(path)).unwrap();
        let (mut exe, found) = executable(&mut disc).unwrap();
        assert_eq!(found.exe, revision.exe);
        let table = extract(&exe, revision).unwrap();
        assert_eq!(table.len(), 2050);
        let values: Vec<_> = table
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!((values[0], values[1024]), (0, 512));
        assert!(values.windows(2).all(|v| v[0] <= v[1]));
        exe[2048] ^= 1;
        assert!(extract(&exe, revision).is_err());
    }

    #[test]
    fn owner_disc_table_and_changed_revision() {
        let path = std::env::var_os("WO_ANGLE_TEST_DISC")
            .expect("set WO_ANGLE_TEST_DISC to the reviewed owner PAL disc");
        check_disc(&path, &REVISIONS[0]);
    }

    /// The US executable's table is byte for byte the PAL one.
    #[test]
    fn us_disc_table_and_changed_revision() {
        let us_path = std::env::var_os("WO_US_TEST_DISC")
            .expect("set WO_US_TEST_DISC to the reviewed owner US disc");
        let pal_path = std::env::var_os("WO_ANGLE_TEST_DISC")
            .expect("set WO_ANGLE_TEST_DISC to the reviewed owner PAL disc");
        check_disc(&us_path, &REVISIONS[1]);
        let mut pal = Disc::open(std::path::Path::new(&pal_path)).unwrap();
        let mut us = Disc::open(std::path::Path::new(&us_path)).unwrap();
        let (pal_exe, p) = executable(&mut pal).unwrap();
        let (us_exe, u) = executable(&mut us).unwrap();
        assert_eq!(extract(&pal_exe, p).unwrap(), extract(&us_exe, u).unwrap());
    }
}
