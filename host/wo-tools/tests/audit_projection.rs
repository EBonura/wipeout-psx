//! test_audit_projection.py.

use wo_tools::audit_projection::{audit, magnification, polygons, Placement};

fn image(clut: i64) -> Placement {
    Placement {
        source: "test".into(),
        fields: [
            ("entry", 0),
            ("clut", clut),
            ("tpage", 5),
            ("u", 0),
            ("v", 0),
            ("width", 32),
            ("height", 32),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect(),
    }
}

fn record(fields: &[&str]) -> Vec<String> {
    fields.iter().map(|f| f.to_string()).collect()
}

#[test]
fn anisotropic_and_rotated_projection() {
    assert_eq!(
        magnification(&[(0, 0), (64, 0), (0, 32)], &[(0, 0), (32, 0), (0, 32)]),
        Some(2.0)
    );
    let rotated =
        magnification(&[(0, 0), (32, 32), (-32, 32)], &[(0, 0), (32, 0), (0, 32)]).unwrap();
    assert!((rotated - 2f64.sqrt()).abs() < 1e-7);
    assert_eq!(
        magnification(&[(0, 0), (0, 0), (0, 32)], &[(0, 0), (32, 0), (0, 32)]),
        None
    );
}

#[test]
fn gouraud_quad_palette_page_and_vertices() {
    let packet = [
        0x3c80_8080,
        0,
        0x7800_0000,
        0,
        0x20,
        0x5001f,
        0,
        0x20_0000,
        0x1f00,
        0,
        0x20_0020,
        0x1f1f,
    ];
    let (xy, uv, clut, tpage) = polygons(0x3c, &packet, 0).unwrap().unwrap();
    assert_eq!((clut, tpage), (0x7800, 5));
    assert_eq!(xy, vec![(0, 0), (32, 0), (0, 32), (32, 32)]);
    assert_eq!(uv, vec![(0, 0), (31, 0), (0, 31), (31, 31)]);
}

#[test]
fn join_and_draw_offset_clipping() {
    let packet = record(&[
        "0", "24", "24808080", "00000000", "78000000", "00000040", "0005001f", "00400000",
        "00001f00",
    ]);
    let result = audit(std::slice::from_ref(&packet), &[image(0x7800)]).unwrap();
    assert_eq!(
        result
            .get("summary")
            .unwrap()
            .get("magnified_images")
            .unwrap()
            .as_int(),
        Some(1)
    );
    let images = match result.get("images").unwrap() {
        wo_tools::json::Value::Array(items) => items.clone(),
        _ => panic!("images"),
    };
    assert!(images[0].get("maximum_scale").unwrap().as_f64().unwrap() > 2.0);
    let clipped = audit(
        &[
            record(&["0", "E3", "E3000000"]),
            record(&["1", "E4", "E4007C1F"]),
            record(&["2", "E5", "E5000064"]),
            packet.clone(),
        ],
        &[image(0x7800)],
    )
    .unwrap();
    assert_eq!(
        clipped
            .get("summary")
            .unwrap()
            .get("textured_triangles")
            .unwrap()
            .as_int(),
        Some(0)
    );
    let unmatched = audit(&[packet], &[image(1)]).unwrap();
    assert_eq!(
        unmatched
            .get("summary")
            .unwrap()
            .get("unmatched_triangles")
            .unwrap()
            .as_int(),
        Some(1)
    );
}

#[test]
fn native_rectangle_and_malformed_packet() {
    let (xy, uv, _, _) = polygons(0x64, &[0x6480_8080, 0, 0x7800_0000, 0x0020_0020], 5)
        .unwrap()
        .unwrap();
    assert_eq!(magnification(&xy[..3], &uv[..3]), Some(1.0));
    assert!(polygons(0x24, &[0], 0).is_err());
    let polygon = record(&[
        "0", "24", "24808080", "00000000", "78000000", "0000001f", "0005001f", "001f0000",
        "00001f00",
    ]);
    let rectangle = record(&["1", "64", "64808080", "00000000", "78000000", "00200020"]);
    let result = audit(&[polygon, rectangle], &[image(0x7800)]).unwrap();
    let wo_tools::json::Value::Array(images) = result.get("images").unwrap() else {
        panic!("images")
    };
    assert_eq!(images[0].get("triangles").unwrap().as_int(), Some(3));
    assert!(audit(&[record(&["0", "E2", "E2000001"])], &[image(0x7800)]).is_err());
}
