#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_captured_frame_to_png() {
    // Create 2x2 test frame
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let frame = CapturedFrame::new(rgba, 2, 2);
    let png = frame.to_png().expect("Encoding to PNG must succeed");
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
}

#[test]
fn test_captured_frame_crop() {
    let rgba = vec![
        10, 0, 0, 255, 20, 0, 0, 255, // row 0
        30, 0, 0, 255, 40, 0, 0, 255, // row 1
    ];
    let frame = CapturedFrame::new(rgba, 2, 2);
    let cropped = frame
        .crop(&CropRect::new(1, 1, 1, 1))
        .expect("Cropping bottom-right pixel must succeed");
    assert_eq!(cropped.width, 1);
    assert_eq!(cropped.height, 1);
    assert_eq!(cropped.rgba, vec![40, 0, 0, 255]);
}
