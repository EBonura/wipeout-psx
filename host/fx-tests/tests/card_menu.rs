//! Run the real menu against disposable SDK memory cards. No console or disc needed.
use fx_tests::rate;
use psx_mc::{Card, RamCard};
use std::cell::RefCell;

#[allow(dead_code)]
#[path = "../../../game/src/card_menu.rs"]
mod card_menu;

mod audio {
    pub fn play(_: u8) {}
}

thread_local! {
    static SLOT: RefCell<Card<RamCard>> = RefCell::new(Card::new(RamCard::new()));
}

mod saves {
    use super::SLOT;
    pub use psx_mc::Error;
    use psx_mc::{Entry, Result};

    pub const PREFIX: &str = "BESLES-99999WO";
    pub const LEGACY_NAME: &str = "BESLES-99999WIPEOUT";

    pub fn free_blocks(_: u8) -> Result<usize> {
        SLOT.with_borrow_mut(|card| card.free_blocks())
    }

    pub fn files(_: u8, out: &mut [Entry; 15]) -> Result<usize> {
        SLOT.with_borrow_mut(|card| {
            if !card.is_formatted()? {
                return Err(Error::NotFormatted);
            }
            card.list(out)
        })
    }

    pub fn display_name(name: &str) -> &[u8] {
        name.strip_prefix(PREFIX).unwrap().as_bytes()
    }

    pub fn load_file(_: u8, _: &str) -> Result<()> {
        unreachable!()
    }

    pub fn save_file(_: u8, name: &str, replace_on_full: bool) -> Result<()> {
        // The SDK replaces a same-name file even when a spare block is available.
        SLOT.with_borrow_mut(|card| {
            if !card.is_formatted()? {
                return Err(Error::NotFormatted);
            }
            match card.write(name, "TEST", b"new") {
                Err(Error::NoSpace) if replace_on_full && card.delete(name).is_ok() => {
                    card.write(name, "TEST", b"new")
                }
                result => result,
            }
        })
    }
}

use card_menu::{Menu, Stage};
const A: &str = "BESLES-99999WOA";

fn new_save_prompt() -> Menu {
    SLOT.with_borrow_mut(|card| card.format().unwrap());
    let mut menu = Menu::new(true);
    menu.refresh();
    assert!(!menu.select()); // NEW FILE
    assert!(!menu.select()); // A
    menu.move_character(false); // END
    assert!(!menu.select());
    assert!(menu.stage == Stage::Confirm && !menu.overwrite);
    assert_eq!(menu.selected_name(), b"A");
    menu
}

#[test]
fn swapped_card_requires_an_explicit_overwrite_prompt() {
    let mut menu = new_save_prompt();
    let before = SLOT.with_borrow_mut(|card| {
        *card = Card::new(RamCard::new());
        card.format().unwrap();
        card.write(A, "TEST", b"other save").unwrap();
        card.device().image().to_vec()
    });
    let completed = menu.activate(true, false);
    SLOT.with_borrow_mut(|card| {
        assert!(
            card.device().image()[..] == before,
            "overwrote the other card"
        );
    });
    assert!(!completed);
    assert!(menu.stage == Stage::Confirm && menu.overwrite);
    assert!(!menu.activate(false, false));
    assert!(!menu.activate(false, true)); // Triangle declines the new prompt
    SLOT.with_borrow_mut(|card| assert!(card.device().image()[..] == before));
}

#[test]
fn unchanged_empty_card_needs_only_the_original_confirmation() {
    let mut menu = new_save_prompt();
    assert!(menu.activate(true, false));
    SLOT.with_borrow_mut(|card| assert!(card.find(A.as_bytes()).unwrap().is_some()));
}

#[test]
fn overwrite_only_runs_after_the_second_confirmation() {
    let mut menu = new_save_prompt();
    SLOT.with_borrow_mut(|card| card.write(A, "TEST", b"previous").unwrap());

    assert!(!menu.activate(true, false));
    assert!(menu.stage == Stage::Confirm && menu.overwrite);
    assert!(!menu.activate(false, false));
    assert!(menu.activate(true, false));

    SLOT.with_borrow_mut(|card| {
        let mut buf = [0; 32];
        let n = card.read(A, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"new");
    });
}

#[test]
fn full_card_warning_needs_its_own_confirmation() {
    let mut menu = new_save_prompt();
    SLOT.with_borrow_mut(|card| card.write(A, "TEST", b"previous").unwrap());
    assert!(!menu.select());
    assert!(menu.overwrite && !menu.full);

    let before = SLOT.with_borrow_mut(|card| {
        for c in 'B'..='O' {
            card.write(&format!("{}{c}", saves::PREFIX), "TEST", b"filler")
                .unwrap();
        }
        assert_eq!(card.free_blocks().unwrap(), 0);
        card.device().image().to_vec()
    });
    assert!(!menu.select());
    assert!(menu.stage == Stage::Confirm && menu.overwrite && menu.full);
    assert!(!menu.back());
    SLOT.with_borrow_mut(|card| assert!(card.device().image()[..] == before));
}

#[test]
fn unformatted_replacement_can_be_retried_without_writing() {
    let mut menu = new_save_prompt();
    let before = SLOT.with_borrow_mut(|card| {
        *card = Card::new(RamCard::new());
        card.device().image().to_vec()
    });
    assert!(!menu.select());
    assert!(menu.stage == Stage::Browse && menu.error == Some(saves::Error::NotFormatted));
    SLOT.with_borrow_mut(|card| {
        assert!(card.device().image()[..] == before);
        card.format().unwrap();
    });
    assert!(!menu.select());
    assert!(menu.stage == Stage::Browse && menu.error.is_none());
    assert_eq!(menu.rows(), 1);
}
