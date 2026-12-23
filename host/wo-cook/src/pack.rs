//! The remastered textures. The remaster is computed from the user's disc
//! at build time (`surface.rs` and `sky.rs`); nothing derived from the
//! original art is stored in this repository. A local directory of extra
//! replacement images may be added (`--pack DIR`, or `texture-pack/` at the
//! repository root, which git ignores): each is a PS1-ready TIM named after
//! the archive and entry it replaces, e.g. `TRACK02/LIBRARY/005.tim` for
//! entry 5 of `WIPEOUT/TRACK02/LIBRARY.CMP`. Anything it lacks comes from
//! the disc.

use std::path::{Path, PathBuf};

use crate::tim::{self, Tim};

pub struct Pack {
    remaster: bool,
    root: Option<PathBuf>,
}

impl Pack {
    /// The remaster with the images in `root`, if that directory exists, or
    /// the disc's own textures when `root` is `None`.
    pub fn open(root: Option<PathBuf>) -> Self {
        Self::new(root.is_some(), root)
    }

    /// `remaster` turns the computed remaster on; `root` adds local
    /// replacement images when the directory exists.
    pub fn new(remaster: bool, root: Option<PathBuf>) -> Self {
        let root = root.filter(|r| remaster && r.is_dir());
        if let Some(r) = &root {
            println!("texture pack: {}", r.display());
        }
        Self { remaster, root }
    }

    /// Whether the remaster is on (else every texture is the disc's).
    pub fn is_active(&self) -> bool {
        self.remaster
    }

    /// The pack's TIM for `group`/`name`, if it has one.
    pub fn get(&self, group: &str, name: &str) -> Result<Option<Tim>, String> {
        let Some(root) = &self.root else { return Ok(None) };
        let path = root.join(group).join(name);
        if !path.is_file() {
            return Ok(None);
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        tim::parse(&bytes).map(Some).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Replaces entries of an archive's textures with the pack's
    /// (`group/NNN.tim`), which must keep each texture's depth and size so
    /// every UV that addresses it stays valid, or, where `double` allows,
    /// be exactly twice as wide and tall (the caller scales its UVs).
    /// Returns each texture's scale (1 or 2).
    pub fn replace(&self, group: &str, tims: &mut [Tim], double: bool) -> Result<Vec<u16>, String> {
        let mut n = 0;
        let mut scales = vec![1; tims.len()];
        for (i, t) in tims.iter_mut().enumerate() {
            if let Some(p) = self.get(group, &format!("{i:03}.tim"))? {
                if double && (p.bpp, p.w, p.h) == (t.bpp, t.w * 2, t.h * 2) {
                    scales[i] = 2;
                } else if (p.bpp, p.w, p.h) != (t.bpp, t.w, t.h) {
                    return Err(format!(
                        "texture pack {group}/{i:03}.tim is {}bpp {}x{} halfwords; the disc's is {}bpp {}x{}",
                        p.bpp, p.w, p.h, t.bpp, t.w, t.h
                    ));
                }
                *t = Tim { source_xy: t.source_xy, ..p };
                n += 1;
            }
        }
        if n > 0 {
            let doubled = scales.iter().filter(|&&s| s == 2).count();
            println!("texture pack: {group}: {n} of {} replaced ({doubled} at double size)", tims.len());
        }
        Ok(scales)
    }
}

/// The local images directory beside the cooker (ignored by git), unless
/// `--pack` names another.
pub fn default_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../texture-pack")
}
