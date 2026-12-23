//! Manual card workflow. PAL menus own six-letter names, DEL/END,
//! card selection, overwrite confirmation and operation errors. File bytes
//! remain the port's format; no retail-card interoperability is implied.
use crate::saves;
use psx_mc::Entry;
use wo_format::sfx;

const EMPTY: Entry = Entry {
    name: [0; 21],
    name_len: 0,
    blocks: 0,
};

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Stage {
    Browse,
    Name,
    Confirm,
    /// The notice is up and the write is about to block the game.
    Saving,
    Error,
}

pub struct Menu {
    pub slot: u8,
    pub save: bool,
    pub files: [Entry; 15],
    pub count: usize,
    pub at: usize,
    pub stage: Stage,
    pub error: Option<saves::Error>,
    pub letters: [u8; 6],
    pub len: usize,
    pub character: u8,
    pub overwrite: bool,
    /// Saving, and the card has no free block: a new file cannot be made,
    /// only an existing one of this game overwritten.
    pub full: bool,
    selected: Entry,
    resume: Stage,
    repeat: u8,
    /// [`Stage::Saving`] frames still to draw before the write.
    notice: u8,
}

/// Frames the saving notice is drawn before the write starts, enough for
/// it to have left the draw queue and be on screen while the write blocks.
const NOTICE_FRAMES: u8 = 3;

impl Menu {
    pub const fn new(save: bool) -> Self {
        Self {
            slot: 0,
            save,
            files: [EMPTY; 15],
            count: 0,
            at: 0,
            stage: Stage::Browse,
            error: None,
            letters: [0; 6],
            len: 0,
            character: 0,
            overwrite: false,
            full: false,
            selected: EMPTY,
            resume: Stage::Browse,
            repeat: 0,
            notice: 0,
        }
    }
    pub fn refresh(&mut self) {
        self.at = 0;
        self.stage = Stage::Browse;
        self.error = None;
        self.full = false;
        match saves::files(self.slot, &mut self.files) {
            Ok(n) => self.count = n,
            Err(e) => {
                self.count = 0;
                self.error = Some(e);
            }
        }
        // A save needs one block. With none free and no file of this game to
        // overwrite there is nothing to choose: say so now, not after the
        // name has been typed.
        if self.save && self.error.is_none() && matches!(saves::free_blocks(self.slot), Ok(0)) {
            self.full = true;
            if self.count == 0 {
                self.error = Some(saves::Error::NoSpace);
            }
        }
    }
    pub fn rows(&self) -> usize {
        self.count + usize::from(self.save && self.error.is_none() && !self.full && self.count < 15)
    }
    pub fn switch_card(&mut self) {
        self.slot ^= 1;
        self.refresh();
    }
    pub fn move_row(&mut self, down: bool) {
        crate::audio::play(sfx::MENU_MOVE);
        let n = self.rows();
        if n != 0 {
            let rows = (n + 1) / 2;
            let row = self.at / 2;
            let next = if down {
                (row + 1) % rows
            } else {
                (row + rows - 1) % rows
            };
            self.at = (next * 2 + self.at % 2).min(n - 1);
        }
    }
    pub fn move_column(&mut self, right: bool) {
        crate::audio::play(sfx::MENU_MOVE);
        if self.rows() != 0 {
            self.at = (self.at / 2 * 2 + usize::from(right)).min(self.rows() - 1);
        }
    }
    /// Preserve the old menu's Select-before-Back ordering, including
    /// simultaneous input, with one feedback note for the chosen action.
    pub fn activate(&mut self, select: bool, back: bool) -> bool {
        if select {
            self.select()
        } else if back {
            self.back()
        } else {
            false
        }
    }
    /// True only for a completed successful operation or leaving the page.
    pub fn select(&mut self) -> bool {
        crate::audio::play(sfx::MENU_SELECT);
        match self.stage {
            Stage::Browse => {
                if self.error.is_some() {
                    self.refresh();
                    return false;
                }
                if self.rows() == 0 {
                    return false;
                }
                if self.at < self.count {
                    self.selected = self.files[self.at];
                    if self.save {
                        // Legacy WIPEOUT is seven letters: retain its exact
                        // filename rather than silently truncating it.
                        if self.selected.name() == saves::LEGACY_NAME {
                            self.overwrite = true;
                            self.stage = Stage::Confirm;
                        } else {
                            let name = self
                                .selected
                                .name()
                                .strip_prefix(saves::PREFIX)
                                .unwrap_or("")
                                .as_bytes();
                            self.len = name.len().min(6);
                            self.letters = [0; 6];
                            self.letters[..self.len].copy_from_slice(&name[..self.len]);
                            self.character = if self.len == 6 { 27 } else { 0 };
                            self.repeat = 0;
                            self.stage = Stage::Name;
                        }
                    } else {
                        return self.perform();
                    }
                } else {
                    self.letters = [0; 6];
                    self.len = 0;
                    self.character = 0;
                    self.repeat = 0;
                    self.stage = Stage::Name;
                }
            }
            Stage::Name => match self.character {
                26 => {
                    if self.len != 0 {
                        self.len -= 1;
                        self.letters[self.len] = 0;
                        self.character = 0;
                    }
                }
                27 => {
                    if self.len == 0 {
                        return false;
                    }
                    self.selected = EMPTY;
                    let prefix = saves::PREFIX.as_bytes();
                    self.selected.name[..prefix.len()].copy_from_slice(prefix);
                    self.selected.name[prefix.len()..prefix.len() + self.len]
                        .copy_from_slice(&self.letters[..self.len]);
                    self.selected.name_len = (prefix.len() + self.len) as u8;
                    self.overwrite = self.selected_exists();
                    self.stage = Stage::Confirm;
                }
                c => {
                    if self.len < 6 {
                        self.letters[self.len] = b'A' + c;
                        self.len += 1;
                        if self.len == 6 {
                            self.character = 27;
                        }
                    }
                }
            },
            Stage::Confirm => {
                // A player can exchange cards while the prompt is on screen.
                // Cross authorizes only the operation and warning just shown.
                let (overwrite, full) = (self.overwrite, self.full);
                self.refresh();
                if self.error.is_none() {
                    self.overwrite = self.selected_exists();
                    self.stage = Stage::Confirm;
                    if self.overwrite == overwrite && (!overwrite || self.full == full) {
                        self.stage = Stage::Saving;
                        self.notice = NOTICE_FRAMES;
                    }
                }
            }
            Stage::Saving => {}
            Stage::Error => {
                self.stage = self.resume;
                self.error = None;
            }
        }
        false
    }
    /// Once a frame while the notice is up: writes after its last frame, and
    /// returns as [`Menu::select`] does.
    pub fn saving(&mut self) -> bool {
        self.notice -= 1;
        if self.notice != 0 {
            return false;
        }
        // A failed write goes back to the confirmation.
        self.stage = Stage::Confirm;
        self.perform()
    }
    /// PAL entry counts all menu frames, including neutral input. Right
    /// wins when both directions are held; the newly-set count is decremented
    /// on that same frame, so the next move is five frames later.
    pub fn name_input(&mut self, left: bool, right: bool) {
        if self.repeat == 0 && (left || right) {
            self.move_character(right);
            crate::audio::play(sfx::MENU_MOVE);
            self.repeat = crate::rate::CARD_NAME_REPEAT;
        }
        if self.repeat != 0 {
            self.repeat -= 1;
        }
    }
    pub fn move_character(&mut self, right: bool) {
        let first = if self.len == 6 { 26 } else { 0 };
        self.character = if right {
            if self.character == 27 {
                first
            } else {
                self.character + 1
            }
        } else if self.character == first {
            27
        } else {
            self.character - 1
        };
    }
    pub fn back(&mut self) -> bool {
        crate::audio::play(sfx::MENU_SELECT);
        match self.stage {
            Stage::Browse => true,
            Stage::Saving => false,
            Stage::Name | Stage::Confirm => {
                self.stage = Stage::Browse;
                false
            }
            Stage::Error => {
                self.stage = self.resume;
                self.error = None;
                false
            }
        }
    }
    fn selected_exists(&self) -> bool {
        self.files[..self.count]
            .iter()
            .any(|e| e.name() == self.selected.name())
    }
    fn perform(&mut self) -> bool {
        let result = if self.save {
            saves::save_file(self.slot, self.selected.name(), self.full && self.overwrite)
        } else {
            saves::load_file(self.slot, self.selected.name())
        };
        match result {
            Ok(()) => true,
            Err(e) => {
                // The card was there when the question was answered, so this
                // is a save cut short and not an empty port.
                let pulled = self.save && matches!(e, saves::Error::NoCard);
                let e = if pulled { saves::Error::Protocol } else { e };
                self.resume = self.stage;
                self.stage = Stage::Error;
                self.error = Some(e);
                false
            }
        }
    }
    pub fn selected_name(&self) -> &[u8] {
        saves::display_name(self.selected.name())
    }
}

pub fn error_text(error: saves::Error, save: bool) -> &'static [u8] {
    match error {
        saves::Error::NoCard => b"NO CARD PRESENT",
        saves::Error::NotFormatted => b"CARD UNFORMATTED",
        saves::Error::NoSpace => b"CARD IS FULL",
        saves::Error::NotFound => b"NO FILES PRESENT",
        _ => {
            if save {
                b"ERROR DURING SAVE"
            } else {
                b"ERROR DURING LOAD"
            }
        }
    }
}
