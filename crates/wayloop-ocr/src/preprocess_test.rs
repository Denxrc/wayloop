#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use crate::error::OcrError;
use image::{ImageEncoder, Rgba, RgbaImage};
use rten_tensor::Layout;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_ihdr_only_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    out.extend_from_slice(&13_u32.to_be_bytes());
    let mut ihdr = Vec::with_capacity(17);
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    let checksum = crc32(&ihdr);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&checksum.to_be_bytes());
    out
}

fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
    let mut buf = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    buf
}

#[test]
fn test_decode_png_rejects_corrupt_and_empty_bytes() {
    assert!(matches!(
        decode_png_bounded(&[]),
        Err(OcrError::InvalidImage(_))
    ));
    assert!(matches!(
        decode_png_bounded(b"not-a-valid-png"),
        Err(OcrError::InvalidImage(_))
    ));

    let valid = encode_rgba_png(&RgbaImage::from_pixel(4, 3, Rgba([10, 20, 30, 255])));
    let truncated = &valid[..valid.len() / 2];
    assert!(matches!(
        decode_png_bounded(truncated),
        Err(OcrError::InvalidImage(_))
    ));

    let decoded = decode_png_bounded(&valid).unwrap();
    assert_eq!(decoded.dimensions(), (4, 3));
}

#[test]
fn test_decode_png_rejects_decompression_bomb_header() {
    let bomb_header = build_ihdr_only_png(10_000, 10_000);
    let err = decode_png_bounded(&bomb_header).unwrap_err();
    assert!(
        matches!(err, OcrError::InvalidImage(_)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn test_median_border_rgb_opaque_partial_and_transparent() {
    let mut img = RgbaImage::from_pixel(6, 6, Rgba([0, 0, 0, 255]));
    for y in 0..6 {
        for x in 0..6 {
            if x == 0 || y == 0 || x == 5 || y == 5 {
                img.put_pixel(x, y, Rgba([10, 20, 30, 255]));
            }
        }
    }
    img.put_pixel(0, 0, Rgba([250, 250, 250, 255]));
    assert_eq!(median_border_rgb(&img), [10, 20, 30]);

    let mut transparent_border = RgbaImage::from_pixel(6, 6, Rgba([0, 0, 0, 0]));
    for y in 2..4 {
        for x in 2..4 {
            transparent_border.put_pixel(x, y, Rgba([40, 50, 60, 255]));
        }
    }
    transparent_border.put_pixel(1, 1, Rgba([250, 250, 250, 100]));
    assert_eq!(median_border_rgb(&transparent_border), [40, 50, 60]);

    let fully_transparent = RgbaImage::from_pixel(4, 4, Rgba([200, 100, 50, 0]));
    assert_eq!(median_border_rgb(&fully_transparent), [0x1E, 0x1E, 0x2E]);
}

#[test]
fn test_flatten_rgba_composites_onto_bg() {
    let mut img = RgbaImage::new(3, 1);
    img.put_pixel(0, 0, Rgba([200, 100, 50, 0]));
    img.put_pixel(1, 0, Rgba([200, 100, 50, 255]));
    img.put_pixel(2, 0, Rgba([200, 0, 100, 128]));

    let bg = [10, 20, 30];
    let rgb = flatten_rgba_to_rgb(&img, bg);
    assert_eq!(rgb.get_pixel(0, 0).0, [10, 20, 30]);
    assert_eq!(rgb.get_pixel(1, 0).0, [200, 100, 50]);
    let blended = rgb.get_pixel(2, 0).0;
    assert!(
        (104..=106).contains(&blended[0]),
        "blended R={}",
        blended[0]
    );
    assert!((9..=11).contains(&blended[1]), "blended G={}", blended[1]);
    assert!((64..=66).contains(&blended[2]), "blended B={}", blended[2]);
}

#[test]
fn test_pad_rgb_adds_border() {
    let src = image::RgbImage::from_pixel(10, 6, image::Rgb([11, 22, 33]));
    let padded = pad_rgb(&src, DET_BORDER_PAD, [200, 210, 220]);
    assert_eq!(
        padded.dimensions(),
        (10 + 2 * DET_BORDER_PAD, 6 + 2 * DET_BORDER_PAD)
    );
    assert_eq!(padded.get_pixel(0, 0).0, [200, 210, 220]);
    assert_eq!(
        padded.get_pixel(DET_BORDER_PAD, DET_BORDER_PAD).0,
        [11, 22, 33]
    );
    assert_eq!(
        padded.get_pixel(padded.width() - 1, padded.height() - 1).0,
        [200, 210, 220]
    );
}

#[test]
fn test_prepare_det_tensor_bgr_imagenet_and_multiples_of_32() {
    let red_crop = image::RgbImage::from_pixel(30, 20, image::Rgb([255, 0, 0]));
    let tensor = prepare_det_tensor(&red_crop, 1536);
    let shape = tensor.shape();
    assert_eq!(shape[0], 1);
    assert_eq!(shape[1], 3);
    assert!(
        shape[2] >= 96 && shape[2].is_multiple_of(32),
        "h={}",
        shape[2]
    );
    assert!(
        shape[3] >= 96 && shape[3].is_multiple_of(32),
        "w={}",
        shape[3]
    );

    let expected_b = (0.0_f32 - 0.485) / 0.229;
    let expected_g = (0.0_f32 - 0.456) / 0.224;
    let expected_r = (1.0_f32 - 0.406) / 0.225;

    assert!((tensor[[0, 0, 0, 0]] - expected_b).abs() < 1e-5);
    assert!((tensor[[0, 1, 0, 0]] - expected_g).abs() < 1e-5);
    assert!((tensor[[0, 2, 0, 0]] - expected_r).abs() < 1e-5);

    let large = image::RgbImage::from_pixel(2000, 1000, image::Rgb([0, 0, 0]));
    let downscaled = prepare_det_tensor(&large, 640);
    let ds = downscaled.shape();
    assert!(ds[2] <= 640 && ds[3] <= 640);
    assert!(ds[2].is_multiple_of(32) && ds[3].is_multiple_of(32));
}

#[test]
fn test_prepare_rec_tensor_right_pads_normalized_zeros() {
    let black = image::RgbImage::from_pixel(40, 20, image::Rgb([0, 0, 0]));
    let (tensor, resized_w) = prepare_rec_tensor(&black);
    assert_eq!(resized_w, 96);
    assert_eq!(
        tensor.shape(),
        [
            1,
            3,
            REC_INPUT_HEIGHT as usize,
            REC_MIN_INPUT_WIDTH as usize
        ]
    );

    for c in 0..3 {
        for y in 0..REC_INPUT_HEIGHT as usize {
            for x in 0..resized_w as usize {
                assert!(
                    (tensor[[0, c, y, x]] - (-1.0_f32)).abs() < 1e-6,
                    "expected -1.0 at [{c}, {y}, {x}], got {}",
                    tensor[[0, c, y, x]]
                );
            }
            for x in (resized_w as usize)..(REC_MIN_INPUT_WIDTH as usize) {
                assert_eq!(
                    tensor[[0, c, y, x]],
                    0.0_f32,
                    "right-padding at [{c}, {y}, {x}] must be 0.0_f32"
                );
            }
        }
    }

    let ultra_wide = image::RgbImage::from_pixel(5000, 10, image::Rgb([255, 255, 255]));
    let (wide_tensor, wide_resized) = prepare_rec_tensor(&ultra_wide);
    assert_eq!(wide_resized, REC_MAX_INPUT_WIDTH);
    assert_eq!(
        wide_tensor.shape(),
        [
            1,
            3,
            REC_INPUT_HEIGHT as usize,
            REC_MAX_INPUT_WIDTH as usize
        ]
    );
}
