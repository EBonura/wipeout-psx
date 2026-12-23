//! Settings the original did not have, each one entry in [`OPTIONS`]: a
//! label, how its value reads, how left and right change it, how a race
//! running behind the pause menu takes the change, and what it does (the
//! texts are in `help.rs`). The [`TITLE`] page lists them in the original's
//! menu style, a scrolling window of lines over a box that describes the
//! chosen one, from the menus and from the pause menu (over the race, so a
//! change shows behind it at once). A new setting is one more entry here
//! (and its field in `progress`, its texts in `help`).

use psx_pad::button;
use psx_hw::gpu::{gp0, packet};
use psx_rt::interrupts;
use wo_format::{sfx, texture, Common};

use crate::help;
use crate::hud::{Hud, Ink, Size, ORIGINAL_X as X};
use crate::progress::{self, Progress};
use crate::race::Race;
use crate::render::Frame;
use crate::screen::Pad;

/// The page's name, in the main menu's list, the pause menu and as its title.
pub const TITLE: &[u8] = b"ENHANCEMENTS";

/// A setting: its label, its value as text (written into `buf`), a step
/// left (-1) or right (+1), and how a paused race takes the new value
/// (`None`: from the next race on). `help` holds what the setting does, one
/// text per value (`variant` picks the one the progress shows), and
/// `original` sets the value the 1995 game had (`None`: the 1995 game had
/// no such setting).
///
/// `repr(C)` with a number after the label: the post-link hazard patcher
/// reads the word 8 (a label's length) followed by an address as `jr zero`
/// and a load, and rewrites them, so no 8-long slice may sit beside a
/// pointer. The label comes first, the number next.
#[repr(C)]
pub struct Setting {
    pub label: &'static [u8],
    /// A number from 16 up, one per entry in the order they were added, not
    /// the page's (see the note above; 8 and 9 would read as `jr` and `jalr`).
    pub id: u32,
    pub value: fn(&Progress, &mut [u8; 12]) -> usize,
    pub step: fn(&mut Progress, i8),
    pub apply: Option<fn(&Progress, &mut Race)>,
    pub variant: fn(&Progress) -> usize,
    pub original: Option<fn(&mut Progress)>,
    pub help: &'static [&'static [u8]],
}

fn text(buf: &mut [u8; 12], s: &[u8]) -> usize {
    let n = s.len().min(buf.len());
    buf[..n].copy_from_slice(&s[..n]);
    n
}

/// Every added setting, in the order the page lists them: the controls, the
/// starting view, the look of the race and the menus, the picture on the
/// television, two players, and the game.
pub const OPTIONS: &[Setting] = &[
    Setting {
        label: b"CONTROLS",
        id: 16,
        // MODERN: R2 accelerate, L2 fire, L1 and R1 airbrakes (see controls.rs).
        value: |p, buf| text(buf, crate::controls::NAMES[p.controls as usize % crate::controls::NAMES.len()]),
        step: |p, d| p.controls = (p.controls as i8 + d).rem_euclid(crate::controls::NAMES.len() as i8) as u8,
        // The pad is read every frame.
        apply: Some(|_, _| {}),
        help: &help::CONTROLS,
        variant: |p| p.controls as usize,
        original: Some(|p| p.controls = crate::controls::CLASSIC),
    },
    Setting {
        label: b"RUMBLE",
        id: 17,
        value: |p, buf| text(buf, if p.rumble { b"ON" } else { b"OFF" }),
        step: |p, _| p.rumble = !p.rumble,
        // Switched off over a pulse, the motors stop at once.
        apply: Some(|p, _| {
            if !p.rumble {
                crate::rumble::reset();
            }
        }),
        variant: |p| p.rumble as usize,
        original: Some(|p| p.rumble = false),
        help: &help::RUMBLE,
    },
    Setting {
        label: b"DEFAULT VIEW",
        id: 18,
        value: |p, buf| text(buf, if p.start_chase { b"CHASE" } else { b"COCKPIT" }),
        step: |p, _| p.start_chase = !p.start_chase,
        apply: Some(|p, race| race.set_internal_view(!p.start_chase)),
        help: &help::DEFAULT_VIEW,
        variant: |p| p.start_chase as usize,
        original: Some(|p| p.start_chase = false),
    },
    Setting {
        label: b"SCREEN SHAKE",
        id: 19,
        value: |p, buf| text(buf, if p.shake_level == 0 { b"ORIGINAL" } else { b"OFF" }),
        step: |p, _| p.shake_level = if p.shake_level == 0 { 2 } else { 0 },
        // Read when the race needs it.
        apply: Some(|_, _| {}),
        variant: |p| (p.shake_level != 0) as usize,
        original: Some(|p| p.shake_level = 0),
        help: &help::SCREEN_SHAKE,
    },
    Setting {
        label: b"SHIP TRAILS",
        id: 20,
        value: |p, buf| text(buf, if p.trails { b"ON" } else { b"OFF" }),
        step: |p, _| p.trails = !p.trails,
        // The trail pass reads the setting every frame.
        apply: Some(|_, _| {}),
        help: &help::SHIP_TRAILS,
        variant: |p| p.trails as usize,
        original: Some(|p| p.trails = false),
    },
    Setting {
        label: b"SHIELD",
        id: 21,
        value: |p, buf| text(buf, crate::shield::NAMES[p.shield_look as usize % crate::shield::NAMES.len()]),
        step: |p, d| {
            let n = crate::shield::NAMES.len() as i8;
            p.shield_look = (p.shield_look as i8 + d).rem_euclid(n) as u8;
        },
        // The shield is drawn by the setting every frame.
        apply: Some(|_, _| {}),
        help: &help::SHIELD,
        variant: |p| p.shield_look as usize,
        original: Some(|p| p.shield_look = crate::shield::ORIGINAL),
    },
    Setting {
        label: b"HIT CONFIRMATION",
        id: 22,
        value: |p, buf| text(buf, if p.hit_confirm { b"ON" } else { b"OFF" }),
        step: |p, _| p.hit_confirm = !p.hit_confirm,
        // Read when the race needs it.
        apply: Some(|_, _| {}),
        variant: |p| p.hit_confirm as usize,
        original: Some(|p| p.hit_confirm = false),
        help: &help::HIT_CONFIRMATION,
    },
    Setting {
        label: b"HUD SIZE",
        id: 23,
        // ORIGINAL is the 1995 sizes (a split screen, which the 1995 game
        // did not have, always draws small); SMALL is one size smaller.
        value: |p, buf| text(buf, if p.hud_size == 0 { b"ORIGINAL" } else { b"SMALL" }),
        step: |p, _| p.hud_size ^= 1,
        // The HUD reads the setting every frame.
        apply: Some(|_, _| {}),
        help: &help::HUD_SIZE,
        variant: |p| p.hud_size.min(1) as usize,
        original: Some(|p| p.hud_size = 0),
    },
    Setting {
        label: b"HUD OFF",
        id: 24,
        value: |p, buf| text(buf, if p.hud_off { b"ON" } else { b"OFF" }),
        step: |p, _| p.hud_off = !p.hud_off,
        // Read when the race needs it.
        apply: Some(|_, _| {}),
        variant: |p| p.hud_off as usize,
        original: Some(|p| p.hud_off = false),
        help: &help::HUD_OFF,
    },
    Setting {
        label: b"MENU FX",
        id: 26,
        value: |p, buf| text(buf, if p.menu_fx { b"ENHANCED" } else { b"ORIGINAL" }),
        step: |p, _| p.menu_fx = !p.menu_fx,
        // Only the menus animate; a race has nothing to change.
        apply: Some(|_, _| {}),
        help: &help::MENU_FX,
        variant: |p| p.menu_fx as usize,
        original: Some(|p| p.menu_fx = false),
    },
    Setting {
        label: b"TEXTURES",
        id: 27,
        // The texture pack's remastered images, or the disc's own; both are
        // on the disc and a race or the menus load the one picked.
        value: |p, buf| text(buf, if p.original_textures { b"ORIGINAL" } else { b"REMASTERED" }),
        step: |p, _| p.original_textures = !p.original_textures,
        apply: None,
        help: &help::TEXTURES,
        variant: |p| p.original_textures as usize,
        original: Some(|p| p.original_textures = true),
    },
    Setting {
        label: b"BRIGHTNESS",
        id: 28,
        // The font has no minus sign: darker and brighter by steps from the
        // picture as drawn.
        value: |p, buf| match p.brightness {
            0 => text(buf, b"DEFAULT"),
            b if b < 0 => toward(buf, b"DARKER", -b),
            b => toward(buf, b"BRIGHTER", b),
        },
        step: |p, d| p.brightness = (p.brightness + d).clamp(-progress::BRIGHT_STEPS, progress::BRIGHT_STEPS),
        // The frame reads the setting as it starts.
        apply: Some(|_, _| {}),
        help: &help::BRIGHTNESS,
        variant: |_| 0,
        original: Some(|p| p.brightness = 0),
    },
    Setting {
        label: b"SCREEN X",
        id: 29,
        // Where the picture sits on the television: pixels either side of
        // centre (the display range moves at once, see `Page::step`).
        value: |p, buf| match p.screen_x {
            0 => text(buf, b"CENTRE"),
            x if x < 0 => toward(buf, b"LEFT", -x),
            x => toward(buf, b"RIGHT", x),
        },
        step: |p, d| p.screen_x = (p.screen_x + d).clamp(-progress::SCREEN_RANGE, progress::SCREEN_RANGE),
        apply: Some(|_, _| {}),
        help: &help::SCREEN_X,
        variant: |_| 0,
        original: Some(|p| p.screen_x = 0),
    },
    Setting {
        label: b"SCREEN Y",
        id: 30,
        value: |p, buf| match p.screen_y {
            0 => text(buf, b"CENTRE"),
            y if y < 0 => toward(buf, b"UP", -y),
            y => toward(buf, b"DOWN", y),
        },
        step: |p, d| p.screen_y = (p.screen_y + d).clamp(-progress::SCREEN_RANGE, progress::SCREEN_RANGE),
        apply: Some(|_, _| {}),
        help: &help::SCREEN_Y,
        variant: |_| 0,
        original: Some(|p| p.screen_y = 0),
    },
    Setting {
        label: b"SPLIT SCREEN",
        id: 31,
        // Two players: one above the other, or side by side.
        value: |p, buf| text(buf, if p.split_vertical { b"VERTICAL" } else { b"HORIZONTAL" }),
        step: |p, _| p.split_vertical = !p.split_vertical,
        apply: None,
        help: &help::SPLIT_SCREEN,
        variant: |p| p.split_vertical as usize,
        original: None,
    },
    Setting {
        label: b"SPLIT FOV",
        id: 32,
        // DEFAULT is the split's own (narrow one above the other, widest
        // side by side); the rest apply to either split.
        value: |p, buf| text(buf, [&b"DEFAULT"[..], b"WIDEST", b"WIDE", b"MEDIUM", b"NARROW", b"NARROWEST"][p.split_fov.min(5) as usize]),
        step: |p, d| p.split_fov = (p.split_fov as i8 + d).rem_euclid(progress::SPLIT_PROJ.len() as i8 + 1) as u8,
        apply: None,
        help: &help::SPLIT_FOV,
        variant: |_| 0,
        original: None,
    },
    Setting {
        label: b"RANDOM MUSIC",
        id: 33,
        value: |p, buf| text(buf, if p.random_music { b"ON" } else { b"OFF" }),
        step: |p, _| p.random_music = !p.random_music,
        // Read when the race needs it.
        apply: Some(|_, _| {}),
        variant: |p| p.random_music as usize,
        original: Some(|p| p.random_music = false),
        help: &help::RANDOM_MUSIC,
    },
    Setting {
        label: b"PRESS TO CONTINUE",
        id: 34,
        value: |p, buf| text(buf, if p.press_continue { b"ON" } else { b"OFF" }),
        step: |p, _| p.press_continue = !p.press_continue,
        // Read when the race needs it.
        apply: Some(|_, _| {}),
        variant: |p| p.press_continue as usize,
        original: Some(|p| p.press_continue = false),
        help: &help::PRESS_TO_CONTINUE,
    },
    Setting {
        label: b"WALL COLLISION",
        id: 36,
        // 2097: a scrape only kicks the ship off the wall (no speed lost); a
        // nose-first hit throws it back and swings the nose. ORIGINAL is the
        // 1995 bounce (a third of the speed lost, and it keeps rubbing).
        value: |p, buf| text(buf, if p.wall_2097 { b"2097" } else { b"ORIGINAL" }),
        step: |p, _| p.wall_2097 = !p.wall_2097,
        // The human ships take it as the pause menu changes it.
        apply: Some(|p, race| race.set_wall_2097(p.wall_2097)),
        help: &help::WALL_COLLISION,
        variant: |p| p.wall_2097 as usize,
        original: Some(|p| p.wall_2097 = false),
    },
    Setting {
        label: b"MUSIC VOLUME",
        id: 37,
        value: |p, buf| level(buf, p.music),
        // The two levels apart again: the music page's balance gives way to them.
        step: |p, d| {
            p.music = (p.music as i8 + d).clamp(0, 10) as u8;
            p.audio_balance = crate::rate::AUDIO_LEGACY;
        },
        // Heard at once, behind the pause menu too.
        apply: Some(|p, _| {
            crate::music::apply_options(p);
            crate::audio::apply_options(p);
        }),
        help: &help::MUSIC_VOLUME,
        variant: |_| 0,
        original: None,
    },
    Setting {
        label: b"EFFECTS VOLUME",
        id: 38,
        value: |p, buf| level(buf, p.sfx),
        step: |p, d| {
            p.sfx = (p.sfx as i8 + d).clamp(0, 10) as u8;
            p.audio_balance = crate::rate::AUDIO_LEGACY;
        },
        apply: Some(|p, _| {
            crate::music::apply_options(p);
            crate::audio::apply_options(p);
        }),
        help: &help::EFFECTS_VOLUME,
        variant: |_| 0,
        original: None,
    },
    Setting {
        label: b"UNLOCK ALL",
        id: 35,
        // Rapier class and Firestar, open while it is ON. The progress keeps
        // what was won, so OFF locks nothing that was earned.
        value: |p, buf| text(buf, if p.unlock_all { b"ON" } else { b"OFF" }),
        step: |p, _| p.unlock_all = !p.unlock_all,
        // Only the menus read it.
        apply: Some(|_, _| {}),
        help: &help::UNLOCK_ALL,
        variant: |p| p.unlock_all as usize,
        original: Some(|p| p.unlock_all = false),
    },
    Setting {
        label: b"CHASE DISTANCE",
        id: 39,
        value: |p, buf| text(buf, [&b"CLOSE"[..], b"ORIGINAL", b"FAR", b"FARTHEST"][p.camera.distance as usize]),
        step: |p, d| p.camera.distance = (p.camera.distance as i8 + d).rem_euclid(4) as u8,
        apply: Some(|p, race| race.camera.chase = p.camera.chase()),
        help: &help::CHASE_DISTANCE,
        variant: |_| 0,
        original: Some(|p| p.camera.distance = progress::CameraOptions::DEFAULT.distance),
    },
    Setting {
        label: b"RACE FOV",
        id: 40,
        value: |p, buf| text(buf, [&b"90 DEG"[..], b"84 DEG", b"80 DEG"][p.camera.fov as usize]),
        step: |p, d| p.camera.fov = (p.camera.fov as i8 + d).rem_euclid(3) as u8,
        apply: Some(|_, _| {}),
        help: &help::RACE_FOV,
        variant: |_| 0,
        original: Some(|p| p.camera.fov = 0),
    },
];

/// A volume level, 0 to 10, as digits.
fn level(buf: &mut [u8; 12], n: u8) -> usize {
    let mut digits = [0u8; 2];
    let number = psx_math::fmt::u32_dec(&mut digits, n.min(10) as u32).as_bytes();
    text(buf, number)
}

/// `word`, a space and the digit of `n` (1 to 16), for a value that reads
/// as a direction and a distance.
fn toward(buf: &mut [u8; 12], word: &[u8], n: i8) -> usize {
    let mut out = [b' '; 12];
    out[..word.len()].copy_from_slice(word);
    let at = word.len() + 1;
    let mut text = [0u8; 2];
    let number = psx_math::fmt::u32_dec(&mut text, n as u32).as_bytes();
    out[at..at + number.len()].copy_from_slice(number);
    *buf = out;
    at + number.len()
}

/// The original's coordinates land this many lines lower on screen.
const Y: i16 = 5;
const TITLE_Y: i16 = 21 + Y;
/// The list shows this many lines, scrolling to keep the chosen one in view.
const ROWS: usize = 7;
const _: () = assert!(OPTIONS.len() >= ROWS);
pub(crate) const TOP: i16 = 46;
pub(crate) const LINE: i16 = 12;
const LABEL_X: i16 = 20 + X;
pub(crate) const VALUE_X: i16 = 248 + X;

/// The description box: its left edge, top, width and height, and its text.
/// The text starts at [`HELP_X`], [`HELP_PITCH`] a line: [`HELP_LINES`] of
/// description, then the line for the next-race notice, then the 1995 line.
const BOX: (i16, i16, i16, i16) = (12, 138, 296, 70);
const HELP_X: i16 = 20 + X;
const HELP_Y: i16 = BOX.1 + 4;
const HELP_PITCH: i16 = 10;
pub const HELP_LINES: usize = 4;
/// The box's text is this wide at most, in pixels.
const HELP_WIDTH: i16 = 280;
/// How far the description's colour is toned down from the list's white
/// (128 is the font's own).
const HELP_TONE: u8 = 104;

/// The first line the list shows when line `at` is chosen: the chosen line
/// sits in the middle, until the list reaches either end.
fn first_row(at: usize) -> usize {
    at.saturating_sub(ROWS / 2).min(OPTIONS.len() - ROWS)
}

/// What the page's input did.
pub enum Step {
    None,
    /// The chosen setting changed (the progress holds its new value).
    Changed,
    Back,
}

/// The page's chosen line and its input.
pub struct Page {
    pub at: usize,
}

impl Page {
    pub const fn new() -> Self {
        Self { at: 0 }
    }

    /// Up and down choose a line; left, right or X change it; triangle
    /// leaves. A change goes into the progress and to the race behind the
    /// page, if there is one and the setting can change mid-race.
    #[optimize(size)]
    pub fn step(&mut self, pad: &Pad, race: Option<&mut Race>) -> Step {
        let n = OPTIONS.len();
        if pad.pressed(button::UP) {
            self.at = (self.at + n - 1) % n;
            crate::audio::play(sfx::MENU_MOVE);
        }
        if pad.pressed(button::DOWN) {
            self.at = (self.at + 1) % n;
            crate::audio::play(sfx::MENU_MOVE);
        }
        if pad.pressed(button::TRIANGLE) {
            crate::audio::play(sfx::MENU_SELECT);
            return Step::Back;
        }
        let step = if pad.pressed(button::CROSS) { 1 } else { pad.pressed(button::RIGHT) as i8 - pad.pressed(button::LEFT) as i8 };
        if step == 0 {
            return Step::None;
        }
        let mut p = progress::get();
        let o = &OPTIONS[self.at];
        (o.step)(&mut p, step);
        progress::set(p);
        // The screen position is the GPU's, not a frame's: it moves now.
        crate::screen::apply_display(&p);
        if let (Some(race), Some(apply)) = (race, o.apply) {
            apply(&p, race);
        }
        crate::audio::play(sfx::MENU_MOVE);
        Step::Changed
    }

    /// The screen line of the chosen row, as the list shows it.
    pub fn row_y(&self) -> i16 {
        TOP + (self.at - first_row(self.at)) as i16 * LINE
    }

    /// The page in the menus' style. `in_race`: over a paused race, where a
    /// setting that waits for the next race says so.
    #[optimize(size)]
    pub fn draw(&self, frame: &mut Frame, hud: &Hud, common: &Common, in_race: bool) {
        let p = progress::get();
        let lit = interrupts::vblank_count() / 52 % 2 == 0;
        hud.ink_centered(frame, TITLE_Y, TITLE, Size::S8, Ink::Red);
        let art = |frame: &mut Frame, i: usize, x: i16, y: i16| {
            let t = &common.textures[i];
            hud.sprite(frame, t, x, y, t.w as u16, t.h as u16 + 1, (230, 230, 230));
        };
        let first = first_row(self.at);
        for (k, o) in OPTIONS[first..first + ROWS].iter().enumerate() {
            let y = TOP + k as i16 * LINE;
            let chosen = first + k == self.at;
            hud.ink_text(frame, LABEL_X, y, o.label, Size::S8, if chosen && lit { Ink::Red } else { Ink::White });
            let mut buf = [b' '; 12];
            let n = (o.value)(&p, &mut buf);
            let w = hud.text_width(&buf[..n], Size::S8);
            hud.ink_text(frame, VALUE_X - w / 2, y, &buf[..n], Size::S8, if chosen { Ink::Red } else { Ink::White });
            if chosen {
                // Wider values push the arrows out (the shorter ones keep
                // them where they were placed for COCKPIT).
                art(frame, texture::ARROW_LEFT, VALUE_X - (w / 2 + 12).max(46), y - 2);
                art(frame, texture::ARROW_RIGHT, VALUE_X + (w / 2).max(34), y - 2);
            }
        }
        // More lines above or below the window.
        let mid = crate::render::SCREEN_W / 2 + X;
        if first > 0 {
            more(frame, mid, TOP - 10, -1);
        }
        if first + ROWS < OPTIONS.len() {
            more(frame, mid, TOP + ROWS as i16 * LINE + 1, 1);
        }
        self.help(frame, hud, &p, in_race);
        art(frame, texture::SELECT, 30 + X, 210 + Y);
        art(frame, texture::BACK, 240 + X, 210 + Y);
        // On the HUD SIZE line, the race's HUD behind the page at the size the
        // line reads now. Packets are written in the reverse of the order they
        // draw in: the dimming comes after the page's own and the HUD after it.
        if OPTIONS[self.at].label.starts_with(b"HUD SIZE") {
            frame.packet(0, &[gp0::draw_mode_in_range(0, 0, 0, 0, false, false), packet::FLAT_RECT | packet::SEMI_TRANSPARENT | 0x0008_0808, 0, crate::render::SCREEN_W as u32 | (crate::render::SCREEN_H as u32) << 16]);
            hud_preview(frame, hud, common, &p);
        }
    }

    /// The box under the list: what the chosen setting does at its current
    /// value, a notice when a paused race waits for the next one to use it,
    /// and what the 1995 game had.
    #[optimize(size)]
    fn help(&self, frame: &mut Frame, hud: &Hud, p: &Progress, in_race: bool) {
        let o = &OPTIONS[self.at];
        let text = o.help[(o.variant)(p).min(o.help.len() - 1)];
        // The description, toned down so the list reads first.
        let (mut y, mut at) = (HELP_Y, 0);
        for _ in 0..HELP_LINES {
            if at >= text.len() {
                break;
            }
            let (end, next) = line_end(hud, text, at);
            hud.text(frame, HELP_X, y, &text[at..end], Size::S8, (HELP_TONE, HELP_TONE, HELP_TONE));
            (y, at) = (y + HELP_PITCH, next);
        }
        y = HELP_Y + HELP_LINES as i16 * HELP_PITCH;
        // The notice takes the orange; the 1995 line below it goes white.
        let notice = in_race && o.apply.is_none();
        if notice {
            hud.ink_text(frame, HELP_X, y, b"FROM THE NEXT RACE", Size::S8, Ink::Red);
        }
        let mut note = [b' '; 40];
        let n = match o.original {
            None => copy(&mut note, 0, b"NOT IN THE 1995 GAME"),
            Some(set) => {
                // The 1995 value's name is what the setting reads with it set.
                let mut old = *p;
                set(&mut old);
                let (mut now, mut then) = ([b' '; 12], [b' '; 12]);
                let (a, b) = ((o.value)(p, &mut now), (o.value)(&old, &mut then));
                if now[..a] == then[..b] {
                    copy(&mut note, 0, b"THIS IS THE 1995 SETTING")
                } else {
                    let at = copy(&mut note, 0, b"1995 SETTING: ");
                    copy(&mut note, at, &then[..b])
                }
            }
        };
        hud.ink_text(frame, HELP_X, y + HELP_PITCH, &note[..n], Size::S8, if notice { Ink::White } else { Ink::Red });
        // The box itself, behind the text: the order packets are written in
        // is the reverse of the order they draw in.
        let (x, y, w, h) = BOX;
        let edge = 0x000C_4C70;
        rect(frame, x, y, w, 1, edge);
        rect(frame, x, y + h - 1, w, 1, edge);
        rect(frame, x, y, 1, h, edge);
        rect(frame, x + w - 1, y, 1, h, edge);
        // A veil of dark blue over whatever is behind (half and half).
        frame.packet(0, &[gp0::draw_mode_in_range(0, 0, 0, 0, false, false), packet::FLAT_RECT | packet::SEMI_TRANSPARENT | 0x0028_1810, point(x, y), w as u32 | (h as u32) << 16]);
    }
}

/// A packed screen position.
fn point(x: i16, y: i16) -> u32 {
    x as u16 as u32 | (y as u16 as u32) << 16
}

/// A solid rectangle of `rgb` (0xBBGGRR).
pub(crate) fn rect(frame: &mut Frame, x: i16, y: i16, w: i16, h: i16, rgb: u32) {
    frame.packet(0, &[packet::FLAT_RECT | rgb, point(x, y), w as u32 | (h as u32) << 16]);
}

/// A small triangle centred on `x`, pointing up (-1) or down (1), orange.
fn more(frame: &mut Frame, x: i16, y: i16, dir: i16) {
    let (tip, base) = if dir < 0 { (y, y + 6) } else { (y + 6, y) };
    frame.packet(0, &[packet::FLAT_TRIANGLE | 0x0010_98E8, point(x, tip), point(x - 6, base), point(x + 6, base)]);
}

/// `src` written into `dst` from `at`; returns where it ends.
fn copy(dst: &mut [u8], at: usize, src: &[u8]) -> usize {
    dst[at..at + src.len()].copy_from_slice(src);
    at + src.len()
}

/// The line of `text` that starts at `from`: as many whole words as fit in
/// [`HELP_WIDTH`] (a first word that does not fit stands alone), and where
/// the next line starts.
fn line_end(hud: &Hud, text: &[u8], from: usize) -> (usize, usize) {
    let mut end = from;
    let mut word = from;
    loop {
        let next = text[word..].iter().position(|&c| c == b' ').map_or(text.len(), |k| word + k);
        let fits = hud.text_width(&text[from..next], Size::S8) <= HELP_WIDTH;
        if !fits && end > from {
            return (end, end + 1);
        }
        end = next;
        if next >= text.len() {
            return (end, text.len());
        }
        word = next + 1;
    }
}

/// The race HUD's lines as a sample (a lap, its record, the position, a clock
/// and the speedometer) at the size `p` gives them, in the places the race
/// draws them (play.rs `draw_hud`).
#[optimize(size)]
fn hud_preview(frame: &mut Frame, hud: &Hud, common: &Common, p: &Progress) {
    let small = progress::hud_small(p, false);
    let (big, big_h) = if small { (Size::S12, 12) } else { (Size::S16, 16) };
    let mut buf = [0u8; 10];
    hud.text(frame, 16, 16, b"LAP", Size::S8, crate::hud::ACCENT);
    let lap = crate::hud::digits(&mut buf, 2);
    hud.text(frame, 16, 25, lap, big, crate::hud::WHITE);
    let of_x = 16 + hud.text_width(lap, big);
    hud.text(frame, of_x, 25 + big_h - 9, b"OF", Size::S8, crate::hud::ACCENT);
    let laps_x = of_x + hud.text_width(b"OF", Size::S8);
    let mut buf2 = [0u8; 10];
    hud.text(frame, laps_x, 25, crate::hud::digits(&mut buf2, 3), big, crate::hud::WHITE);
    hud.text(frame, 16, 30 + big_h, b"LAP RECORD", Size::S8, crate::hud::ACCENT);
    hud.time(frame, 16, 42 + big_h, 3_900, Size::S8, crate::hud::WHITE);
    hud.text(frame, 231, 16, b"POSITION", Size::S8, crate::hud::ACCENT);
    let mut buf3 = [0u8; 10];
    hud.text(frame, 264, 25, crate::hud::digits(&mut buf3, 3), big, crate::hud::WHITE);
    let clock = crate::hud::time_text(1_460);
    let clock_y = 234 - big_h;
    hud.text(frame, 16, clock_y, &clock[..5], big, crate::hud::WHITE);
    hud.text(frame, 16 + hud.text_width(&clock[..5], big), clock_y + big_h - 7, &clock[5..], Size::S8, crate::hud::WHITE);
    hud.time(frame, 16, 206, 1_950, Size::S8, crate::hud::ACCENT);
    hud.speedo(frame, common, 14_000, 600);
}
