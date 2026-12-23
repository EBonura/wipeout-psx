//! Image audit preserves native modes and validates declared dimensions
//! (test_audit_textures.py).

use wo_tools::audit_textures::{archive, tim_metadata};

fn tim(mode: u32, width: u16, height: u16, padding: usize) -> Vec<u8> {
    let mut palette = Vec::new();
    palette.extend(44u32.to_le_bytes());
    for half in [0u16, 480, 16, 1] {
        palette.extend(half.to_le_bytes());
    }
    palette.extend([0u8; 32]);
    let pixels = vec![0u8; width as usize * height as usize * 2 + padding];
    let mut data = Vec::new();
    data.extend(16u32.to_le_bytes());
    data.extend((mode | 8).to_le_bytes());
    data.extend(palette);
    data.extend((12 + pixels.len() as u32).to_le_bytes());
    for half in [320u16, 0, width, height] {
        data.extend(half.to_le_bytes());
    }
    data.extend(pixels);
    data
}

#[test]
fn native_width_and_fourfold_cost() {
    let result = tim_metadata(&tim(0, 8, 32, 0)).unwrap();
    assert_eq!(
        (
            result.width,
            result.height,
            result.bpp,
            result.pixel_bytes,
            result.doubled_pixel_bytes
        ),
        (32, 32, 4, 512, 2048)
    );
    assert!(result.doubled_fits_256_page);
    assert!(
        !tim_metadata(&tim(0, 40, 32, 0))
            .unwrap()
            .doubled_fits_256_page
    );
}

#[test]
fn padded_and_empty_retail_entries() {
    assert_eq!(tim_metadata(&tim(0, 3, 38, 20)).unwrap().pixel_bytes, 228);
    assert_eq!(tim_metadata(&tim(0, 0, 1, 0)).unwrap().width, 0);
}

#[test]
fn truncated_pixels_and_cmp_rejected() {
    let data = tim(0, 8, 32, 0);
    assert!(tim_metadata(&data[..data.len() - 2]).is_err());
    let mut cmp = Vec::new();
    cmp.extend(1u32.to_le_bytes());
    cmp.extend(4u32.to_le_bytes());
    cmp.push(0xff);
    assert!(archive(&cmp).is_err());
}
