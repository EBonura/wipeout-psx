//! Digital pad actions for Modern and the original eight presets A..H.
//!
//! MODERN (the default, the layout of today's racers): R2 accelerates, L2
//! fires, L1 and R1 are the airbrakes (both together brake straight),
//! Triangle changes the view and Square held looks back. No button does
//! two jobs.
//!
//! CLASSIC's saved value (1) remains preset A. The native presets choose
//! thrust, fire, view and one physical button for each airbrake. A spare
//! Square retains the port's look-back adaptation; a Square assigned to
//! another action does not also turn the camera.
//!
//! In both, D-pad and left stick steer and pitch. The stick is a switch
//! like the D-pad: the ship's handling is the original's, which answers a
//! direction held, not an amount.

use psx_pad::button;

use crate::progress;
use crate::screen::Pad;
use crate::ship::Input;

/// CONTROLS values, as `Progress::controls` keeps them.
pub const MODERN: u8 = 0;
pub const CLASSIC: u8 = 1;
pub const NAMES: [&[u8]; 9] = [
    b"MODERN",
    b"PRESET A",
    b"PRESET B",
    b"PRESET C",
    b"PRESET D",
    b"PRESET E",
    b"PRESET F",
    b"PRESET G",
    b"PRESET H",
];

/// PAL SetNormPadPresets (80054540): eight digital presets, separate from
/// the neGcon table. Physical left is the original r_brake_rot.
#[derive(Copy, Clone)]
pub struct Binding {
    pub thrust: u16,
    pub view: u16,
    pub fire: u16,
    pub left: u16,
    pub right: u16,
}

pub fn binding(layout: u8) -> Binding {
    use button::*;
    let (thrust, view, fire, left, right) = match layout {
        0 => (R2, TRIANGLE, L2, L1, R1),
        2 => (CROSS, TRIANGLE, SQUARE, L2, R2),
        3 => (CROSS, L1, R1, L2, R2),
        4 => (SQUARE, CIRCLE, CROSS, L2, R2),
        5 => (CROSS, TRIANGLE, CIRCLE, L1, R1),
        6 => (CROSS, TRIANGLE, SQUARE, L1, R1),
        7 => (TRIANGLE, SQUARE, CIRCLE, L2, R2),
        8 => (CIRCLE, SQUARE, TRIANGLE, L2, R2),
        _ => (CROSS, TRIANGLE, CIRCLE, L2, R2),
    };
    Binding {
        thrust,
        view,
        fire,
        left,
        right,
    }
}

/// A page's staged choice: leaving with Back never changes Progress.
pub struct Selection {
    pub layout: u8,
    cooldown: u8,
}

pub enum SelectionStep {
    None,
    Changed,
    Confirm(u8),
    Back,
}

impl Selection {
    pub fn new(layout: u8) -> Self {
        Self {
            layout: layout.min(NAMES.len() as u8 - 1),
            cooldown: 0,
        }
    }

    pub fn step(&mut self, pad: &Pad) -> SelectionStep {
        if pad.pressed(button::TRIANGLE) {
            return SelectionStep::Back;
        }
        if pad.pressed(button::CROSS) {
            progress::set_controls(self.layout);
            return SelectionStep::Confirm(self.layout);
        }
        if self.cooldown != 0 {
            self.cooldown -= 1;
            return SelectionStep::None;
        }
        let mut changed = false;
        // Native MenuPlayPad tests both edges in this order.
        for (mask, delta) in [(button::RIGHT, 1i8), (button::LEFT, -1)] {
            if pad.pressed(mask) {
                // Modern remains the default/Options choice. Once editing
                // native presets, their original eight-way wrap is intact.
                self.layout = if self.layout == MODERN {
                    if delta > 0 {
                        CLASSIC
                    } else {
                        8
                    }
                } else {
                    (self.layout as i8 - 1 + delta).rem_euclid(8) as u8 + 1
                };
                changed = true;
            }
        }
        if changed {
            self.cooldown = crate::rate::PAD_PRESET_COOLDOWN;
            SelectionStep::Changed
        } else {
            SelectionStep::None
        }
    }
}

/// How far the left stick must lean from centre (of 128) before it counts as
/// a direction: past the centre's drift, short of a full push.
const LEAN: i16 = 44;

/// One frame's input from `pad`, pressed edges included.
#[inline(always)]
pub fn read(pad: &Pad) -> Input {
    read_layout(pad, progress::controls())
}

/// The same production mapping, with an explicit layout for focused tests.
pub fn read_layout(pad: &Pad, layout: u8) -> Input {
    let (x, y) = pad.stick;
    let held = |mask| pad.is_held(mask);
    let b = binding(layout);
    Input {
        left: held(button::LEFT) || x < -LEAN,
        right: held(button::RIGHT) || x > LEAN,
        up: held(button::UP) || y < -LEAN,
        down: held(button::DOWN) || y > LEAN,
        thrust: held(b.thrust),
        brake_left: held(b.left),
        brake_right: held(b.right),
        view: pad.pressed(b.view),
        fire: pad.pressed(b.fire),
        // Preserve the port's look-back on a spare Square only.
        look_back: b.thrust != button::SQUARE
            && b.view != button::SQUARE
            && b.fire != button::SQUARE
            && held(button::SQUARE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(bits: u16) -> Pad {
        let mut pad = Pad::new();
        pad.frame = psx_pad::PadFrame::new(bits, 0);
        pad
    }

    #[test]
    fn native_joypad_all_presets_drive_the_actual_actions() {
        // Independent PAL stores: thrust/view/fire, then r_brake_rot (left)
        // and l_brake_rot (right), at 80054570..800546b8.
        let native = [
            [0x4000, 0x1000, 0x2000, 0x0100, 0x0200],
            [0x4000, 0x1000, 0x8000, 0x0100, 0x0200],
            [0x4000, 0x0400, 0x0800, 0x0100, 0x0200],
            [0x8000, 0x2000, 0x4000, 0x0100, 0x0200],
            [0x4000, 0x1000, 0x2000, 0x0400, 0x0800],
            [0x4000, 0x1000, 0x8000, 0x0400, 0x0800],
            [0x1000, 0x8000, 0x2000, 0x0100, 0x0200],
            [0x2000, 0x8000, 0x1000, 0x0100, 0x0200],
        ];
        for (index, expected) in native.into_iter().enumerate() {
            for bit in 8..16 {
                let mask = 1 << bit;
                let input = read_layout(&edge(mask), index as u8 + 1);
                assert_eq!(
                    [
                        input.thrust,
                        input.view,
                        input.fire,
                        input.brake_left,
                        input.brake_right
                    ],
                    expected.map(|button| button == mask),
                    "preset {}, mask {mask:04x}",
                    index + 1
                );
                if mask == button::SQUARE && expected.contains(&mask) {
                    assert!(
                        !input.look_back,
                        "assigned Square must not also turn the camera"
                    );
                }
            }
        }
        assert!(read_layout(&edge(button::R2), MODERN).thrust);
        assert!(read_layout(&edge(button::L2), MODERN).fire);
        assert!(read_layout(&edge(button::L1), MODERN).brake_left);
        assert!(read_layout(&edge(button::R1), MODERN).brake_right);
    }

    #[test]
    fn native_joypad_stages_wraps_and_commits_only_on_select() {
        let _guard = progress::TEST_LOCK.lock().unwrap();
        let original = progress::controls();
        progress::set_controls(CLASSIC);
        let mut page = Selection::new(CLASSIC);
        assert!(matches!(
            page.step(&edge(button::LEFT)),
            SelectionStep::Changed
        ));
        assert_eq!(page.layout, 8);
        assert_eq!(progress::controls(), CLASSIC);
        for _ in 0..crate::rate::PAD_PRESET_COOLDOWN {
            assert!(matches!(
                page.step(&edge(button::RIGHT)),
                SelectionStep::None
            ));
        }
        assert!(matches!(
            page.step(&edge(button::RIGHT)),
            SelectionStep::Changed
        ));
        assert_eq!(page.layout, CLASSIC);
        assert!(matches!(
            page.step(&edge(button::TRIANGLE)),
            SelectionStep::Back
        ));
        assert_eq!(progress::controls(), CLASSIC);
        let mut page = Selection::new(8);
        assert!(matches!(
            page.step(&edge(button::CROSS)),
            SelectionStep::Confirm(8)
        ));
        assert_eq!(progress::controls(), 8);
        progress::set_controls(original);
    }
}
