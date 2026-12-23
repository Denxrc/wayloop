#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;

#[test]
fn test_normalize_y_invert() {
    // 1x2 image (top pixel black, bottom pixel white)
    // Row 0: [0, 0, 0, 255]
    // Row 1: [255, 255, 255, 255]
    let src = [0, 0, 0, 255, 255, 255, 255, 255];

    let normalized = normalize_to_rgba8(&src, 1, 2, 4, ShmPixelFormat::Abgr8888, true)
        .expect("Normalizing y_invert");

    // With y_invert, top row becomes white, bottom row becomes black
    assert_eq!(&normalized[0..4], &[255, 255, 255, 255]);
    assert_eq!(&normalized[4..8], &[0, 0, 0, 255]);
}

#[test]
fn test_normalize_with_stride_padding() {
    // 1x1 image with stride = 8 (4 bytes pixel + 4 bytes padding)
    let src = [1, 2, 3, 4, 99, 99, 99, 99];
    let normalized = normalize_to_rgba8(&src, 1, 1, 8, ShmPixelFormat::Abgr8888, false)
        .expect("Normalizing with stride");

    assert_eq!(normalized, [1, 2, 3, 4]);
}

#[test]
fn test_encode_to_png() {
    // 1x1 red pixel
    let rgba = [255, 0, 0, 255];
    let png = encode_to_png(&rgba, 1, 1).expect("PNG encoding");

    // Verify PNG magic header: 0x89 'P' 'N' 'G' '\r' '\n' 0x1A '\n'
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));

    let decoded = image::load_from_memory(&png)
        .expect("PNG round-trip decode")
        .to_rgba8();
    assert_eq!(decoded.dimensions(), (1, 1));
    assert_eq!(decoded.as_raw().as_slice(), &[255, 0, 0, 255]);
}

#[test]
fn test_normalize_all_six_pixel_formats() {
    // Expected RGBA8 output: R=10, G=20, B=30, A=40 (or 255 for X-variants)
    let argb = [30, 20, 10, 40];
    assert_eq!(
        normalize_to_rgba8(&argb, 1, 1, 4, ShmPixelFormat::Argb8888, false).expect("Argb8888"),
        [10, 20, 30, 40]
    );
    assert_eq!(
        normalize_to_rgba8(&argb, 1, 1, 4, ShmPixelFormat::Xrgb8888, false).expect("Xrgb8888"),
        [10, 20, 30, 255]
    );

    let abgr = [10, 20, 30, 40];
    assert_eq!(
        normalize_to_rgba8(&abgr, 1, 1, 4, ShmPixelFormat::Abgr8888, false).expect("Abgr8888"),
        [10, 20, 30, 40]
    );
    assert_eq!(
        normalize_to_rgba8(&abgr, 1, 1, 4, ShmPixelFormat::Xbgr8888, false).expect("Xbgr8888"),
        [10, 20, 30, 255]
    );

    // Little-Endian RGBA8888: bytes [A, B, G, R]
    let rgba_le = [40, 30, 20, 10];
    assert_eq!(
        normalize_to_rgba8(&rgba_le, 1, 1, 4, ShmPixelFormat::Rgba8888, false).expect("Rgba8888"),
        [10, 20, 30, 40]
    );

    // Little-Endian BGRA8888: bytes [A, R, G, B]
    let bgra_le = [40, 10, 20, 30];
    assert_eq!(
        normalize_to_rgba8(&bgra_le, 1, 1, 4, ShmPixelFormat::Bgra8888, false).expect("Bgra8888"),
        [10, 20, 30, 40]
    );
}

#[test]
fn test_normalize_stride_and_buffer_too_small_and_fast_path() {
    // Stride smaller than minimum row size (width * 4) must fail.
    assert!(matches!(
        normalize_to_rgba8(&[0; 16], 2, 1, 4, ShmPixelFormat::Abgr8888, false),
        Err(CaptureError::WaylandProtocol(_))
    ));

    // Source buffer shorter than height * stride must fail with BufferTooSmall.
    assert!(matches!(
        normalize_to_rgba8(&[0; 4], 2, 1, 8, ShmPixelFormat::Abgr8888, false),
        Err(CaptureError::BufferTooSmall {
            expected: 8,
            actual: 4
        })
    ));

    // Abgr8888 fast-path with trailing bytes slices to exact out_len.
    let fast_src = [10, 20, 30, 255, 99, 88, 77, 66];
    let fast_out = normalize_to_rgba8(&fast_src, 1, 1, 4, ShmPixelFormat::Abgr8888, false)
        .expect("Abgr8888 fast-path");
    assert_eq!(fast_out, [10, 20, 30, 255]);

    // Undersized buffer for PNG encoding must fail with BufferTooSmall.
    assert!(matches!(
        encode_to_png(&[0; 4], 2, 2),
        Err(CaptureError::BufferTooSmall {
            expected: 16,
            actual: 4
        })
    ));

    // Unsupported format conversion and OutputTransform mapping.
    assert!(matches!(
        ShmPixelFormat::try_from(WlFormat::Xbgr2101010),
        Err(CaptureError::UnsupportedFormat(_))
    ));
    assert_eq!(
        OutputTransform::from(WlTransform::_90),
        OutputTransform::Rotate90
    );
    assert_eq!(
        OutputTransform::from(WlTransform::Flipped270),
        OutputTransform::Flipped270
    );
}

#[test]
fn test_normalize_and_encode_reject_zero_and_overflow() {
    assert!(matches!(
        normalize_to_rgba8(&[0; 16], 0, 1, 4, ShmPixelFormat::Abgr8888, false),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        normalize_to_rgba8(&[0; 16], 1, 0, 4, ShmPixelFormat::Abgr8888, false),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        normalize_to_rgba8(
            &[0; 16],
            u32::MAX,
            u32::MAX,
            u32::MAX,
            ShmPixelFormat::Abgr8888,
            false
        ),
        Err(CaptureError::WaylandProtocol(_))
    ));

    assert!(matches!(
        encode_to_png(&[0; 16], 0, 1),
        Err(CaptureError::Encoding(_))
    ));
    assert!(matches!(
        encode_to_png(&[0; 16], u32::MAX, u32::MAX),
        Err(CaptureError::Encoding(_))
    ));
}

#[test]
fn test_apply_output_transform_all_eight_variants() {
    // 3x2 non-square RGBA8 image with 6 distinct pixels labeled p0..p5:
    // Row 0: p0 p1 p2
    // Row 1: p3 p4 p5
    let p = |id: u8| [id, id + 10, id + 20, 255];
    let src: Vec<u8> = [p(0), p(1), p(2), p(3), p(4), p(5)]
        .into_iter()
        .flatten()
        .collect();

    let pack = |pixels: &[[u8; 4]]| -> Vec<u8> { pixels.iter().copied().flatten().collect() };

    // Normal: 3x2
    let (out, w, h) = apply_output_transform(&src, 3, 2, OutputTransform::Normal).expect("Normal");
    assert_eq!((w, h), (3, 2));
    assert_eq!(out, pack(&[p(0), p(1), p(2), p(3), p(4), p(5)]));

    // Rotate90: (dx, dy) = (1 - sy, sx) -> 2x3
    // Row 0: p3 p0 | Row 1: p4 p1 | Row 2: p5 p2
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Rotate90).expect("Rotate90");
    assert_eq!((w, h), (2, 3));
    assert_eq!(out, pack(&[p(3), p(0), p(4), p(1), p(5), p(2)]));

    // Rotate180: (dx, dy) = (2 - sx, 1 - sy) -> 3x2
    // Row 0: p5 p4 p3 | Row 1: p2 p1 p0
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Rotate180).expect("Rotate180");
    assert_eq!((w, h), (3, 2));
    assert_eq!(out, pack(&[p(5), p(4), p(3), p(2), p(1), p(0)]));

    // Rotate270: (dx, dy) = (sy, 2 - sx) -> 2x3
    // Row 0: p2 p5 | Row 1: p1 p4 | Row 2: p0 p3
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Rotate270).expect("Rotate270");
    assert_eq!((w, h), (2, 3));
    assert_eq!(out, pack(&[p(2), p(5), p(1), p(4), p(0), p(3)]));

    // Flipped: (dx, dy) = (2 - sx, sy) -> 3x2
    // Row 0: p2 p1 p0 | Row 1: p5 p4 p3
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Flipped).expect("Flipped");
    assert_eq!((w, h), (3, 2));
    assert_eq!(out, pack(&[p(2), p(1), p(0), p(5), p(4), p(3)]));

    // Flipped90: (dx, dy) = (sy, sx) -> 2x3
    // Row 0: p0 p3 | Row 1: p1 p4 | Row 2: p2 p5
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Flipped90).expect("Flipped90");
    assert_eq!((w, h), (2, 3));
    assert_eq!(out, pack(&[p(0), p(3), p(1), p(4), p(2), p(5)]));

    // Flipped180: (dx, dy) = (sx, 1 - sy) -> 3x2
    // Row 0: p3 p4 p5 | Row 1: p0 p1 p2
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Flipped180).expect("Flipped180");
    assert_eq!((w, h), (3, 2));
    assert_eq!(out, pack(&[p(3), p(4), p(5), p(0), p(1), p(2)]));

    // Flipped270: (dx, dy) = (1 - sy, 2 - sx) -> 2x3
    // Row 0: p5 p2 | Row 1: p4 p1 | Row 2: p3 p0
    let (out, w, h) =
        apply_output_transform(&src, 3, 2, OutputTransform::Flipped270).expect("Flipped270");
    assert_eq!((w, h), (2, 3));
    assert_eq!(out, pack(&[p(5), p(2), p(4), p(1), p(3), p(0)]));
}

#[test]
fn test_apply_output_transform_rejects_invalid_inputs() {
    assert!(matches!(
        apply_output_transform(&[0; 16], 0, 2, OutputTransform::Normal),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        apply_output_transform(&[0; 16], 2, 0, OutputTransform::Rotate90),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        apply_output_transform(&[0; 8], 2, 2, OutputTransform::Normal),
        Err(CaptureError::BufferTooSmall {
            expected: 16,
            actual: 8
        })
    ));
}

#[test]
fn test_crop_rgba8_valid_and_bounds() {
    // 3x2 image with pixels 0..6
    let p = |id: u8| [id, id * 2, id * 3, 255];
    let src: Vec<u8> = [p(0), p(1), p(2), p(3), p(4), p(5)]
        .into_iter()
        .flatten()
        .collect();

    // Valid sub-rect at (1, 0), size 2x2 -> [p1, p2, p4, p5]
    let (cropped, w, h) =
        crop_rgba8(&src, 3, 2, &CropRect::new(1, 0, 2, 2)).expect("valid sub-rect crop");
    assert_eq!((w, h), (2, 2));
    let expected: Vec<u8> = [p(1), p(2), p(4), p(5)].into_iter().flatten().collect();
    assert_eq!(cropped, expected);

    // Full-frame crop
    let (full, fw, fh) =
        crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 3, 2)).expect("full frame crop");
    assert_eq!((fw, fh), (3, 2));
    assert_eq!(full, src);

    // Zero crop dimensions
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 0, 1)),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(0, 0, 1, 0)),
        Err(CaptureError::WaylandProtocol(_))
    ));

    // Out-of-bounds rect
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(2, 0, 2, 1)),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(0, 1, 1, 2)),
        Err(CaptureError::WaylandProtocol(_))
    ));

    // u32 overflow
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(u32::MAX, 0, 1, 1)),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        crop_rgba8(&src, 3, 2, &CropRect::new(0, u32::MAX, 1, 1)),
        Err(CaptureError::WaylandProtocol(_))
    ));

    // Zero frame dims and undersized buffer
    assert!(matches!(
        crop_rgba8(&src, 0, 2, &CropRect::new(0, 0, 1, 1)),
        Err(CaptureError::WaylandProtocol(_))
    ));
    assert!(matches!(
        crop_rgba8(&[0; 4], 3, 2, &CropRect::new(0, 0, 1, 1)),
        Err(CaptureError::BufferTooSmall {
            expected: 24,
            actual: 4
        })
    ));
}
