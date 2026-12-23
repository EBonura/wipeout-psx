//! Original common CAMnS/SHPnS spline positions, cooked from the user's CD.
//! The game keeps these world-unit points; the native linear callbacks
//! do not evaluate the two spline control handles.
use crate::{iso::Disc, objects};

pub fn source(disc: &mut Disc) -> Result<String, String> {
    let mut out = String::from("// Derived from the user's original extro PRMs; do not edit.\n");
    for (name, prefix) in [("CAMERA", "CAM"), ("SHIP", "SHP")] {
        out.push_str(&format!("pub const {name}: [&[[i32; 3]]; 7] = [\n"));
        for number in 1..=7 {
            let path = format!("WIPEOUT/COMMON/{prefix}{number}S.PRM");
            let points = objects::spline_positions(&disc.read(&path)?)
                .map_err(|e| format!("{path}: {e}"))?;
            out.push_str("    &[\n");
            for [x,y,z] in points { out.push_str(&format!("        [{x}, {y}, {z}],\n")); }
            out.push_str("    ],\n");
        }
        out.push_str("];\n");
    }
    Ok(out)
}
