use super::*;
fn runtime(canonical:u32)->u32 { if crate::rate::PAL {canonical*5/6}else{canonical} }
#[test]
fn native_score_ordinary_insert_preserves_independent_pilot_metadata() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut p=get();let t=&mut p.records[0][0][0];
    t.times=[300,600,900,1200,1500];t.names=[*b"AAA",*b"BBB",*b"CCC",*b"DDD",*b"EEE"];
    t.pilots=[1,2,3,4,5];t.positions=[9,8,7,6,5];set(p);
    assert_eq!(insert(0,0,0,*b"NEW",runtime(480),6),Some(1));
    let t=table(0,0,0);assert_eq!(t.times,[300,480,600,900,1200]);
    assert_eq!(t.names,[*b"AAA",*b"NEW",*b"BBB",*b"CCC",*b"DDD"]);
    assert_eq!(t.positions,[9,1,8,7,6]);assert_eq!(t.pilots,[1,2,3,4,5]);
}
#[test]
fn native_score_vacant_row_sets_pilot_without_shifting_other_rows() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut p=get();let t=&mut p.records[1][6][1];
    t.times=[600,900,1200,1500,1800];t.pilots=[-1,2,3,4,5];t.positions=[-1,1,2,3,4];set(p);
    assert_eq!(insert(1,6,1,*b"NEW",runtime(480),7),Some(0));
    let t=table(1,6,1);assert_eq!(t.times,[480,900,1200,1500,1800]);
    assert_eq!(t.pilots,[7,2,3,4,5]);assert_eq!(t.positions,[0,1,2,3,4]);
    assert_eq!(insert(1,6,1,*b"TIE",runtime(1800),0),None);
}
#[test]
fn native_score_lap_identity_changes_only_when_production_lap_beats_record() {
    let _guard = TEST_LOCK.lock().unwrap();
    let mut p=get();let t=&mut p.records[0][4][1];t.lap=300;t.lap_pilot=2;set(p);
    assert!(!lap(0,4,1,runtime(300),7));assert_eq!(table(0,4,1).lap_pilot,2);
    assert!(lap(0,4,1,runtime(240),6));
    assert_eq!(table(0,4,1).lap,240);assert_eq!(table(0,4,1).lap_pilot,6);
}
