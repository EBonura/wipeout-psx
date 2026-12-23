use super::*;
use psx_pad::PadFrame;
fn input(bits: u16) -> Pad { let mut p=Pad::new();p.frame=PadFrame::new(bits,0);p }
#[test]
fn native_score_released_horizontal_input_still_obeys_native_five_callback_delay() {
    let mut e=Entry::new(120);
    e.step(&input(button::RIGHT));assert_eq!(e.at,1);
    e.step(&input(0));e.step(&input(button::RIGHT));assert_eq!(e.at,1);
    e.step(&input(0));e.step(&input(0));
    e.step(&input(button::RIGHT));assert_eq!(e.at,2);
}
#[test]
fn native_score_empty_delete_keeps_the_native_delete_selection() {
    let mut e=Entry::new(120);e.at=DEL;
    assert_eq!(e.step(&input(button::CROSS)),(None,false));
    assert_eq!(e.at,DEL);assert_eq!(e.letters,0);
}
#[test]
fn native_score_end_defers_actual_table_insertion_and_gates_confirmation() {
    let mut e=Entry::new(120);e.name=*b"ABC";e.letters=3;e.at=END;
    assert_eq!(e.step(&input(button::CROSS)),(None,false));
    assert_eq!(e.step(&input(0)),(Some((*b"ABC",120)),false));
    e.row=Some(0);
    assert_eq!(e.step(&input(button::CROSS)),(None,false));
    assert_eq!(e.step(&input(button::CROSS)),(None,true));
}
#[test]
fn native_score_completed_entry_does_not_confirm_before_native_count_gate() {
    let mut e=Entry::new(120);e.row=Some(0);
    for _ in 0..3 { assert_eq!(e.step(&input(button::CROSS)),(None,false)); }
    assert_eq!(e.step(&input(button::CROSS)),(None,true));
}
