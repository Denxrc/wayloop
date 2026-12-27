//! Unit tests for `wayloop_providers::preprocess`.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use image::{ImageFormat, Rgba, RgbaImage};
use std::io::Cursor;
use wayloop_core::GoogleLensConfig;

fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode test PNG");
    out
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn craft_ihdr_only_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::with_capacity(17);
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    let crc = crc32_ieee(&ihdr);
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(&ihdr);
    bytes.extend_from_slice(&crc.to_be_bytes());
    bytes
}

#[test]
fn test_downscales_large_png_to_jpeg_within_max_dimension() {
    let img = RgbaImage::from_pixel(2200, 1100, Rgba([40, 120, 200, 255]));
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        max_dimension: 1100,
        upload_format: "jpeg".to_string(),
        quality: 85,
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("preprocess must succeed");
    assert_eq!(prepared.width, 1100);
    assert_eq!(prepared.height, 550);
    assert_eq!(prepared.mime, "image/jpeg");
    assert_eq!(prepared.filename, "wayloop.jpg");
    assert!(prepared.bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
}

#[test]
fn test_does_not_upscale_small_image() {
    let img = RgbaImage::from_pixel(200, 100, Rgba([10, 20, 30, 255]));
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig::default();

    let prepared = prepare_image_for_search(&png, &cfg).expect("preprocess must succeed");
    assert_eq!(prepared.width, 200);
    assert_eq!(prepared.height, 100);
}

#[test]
fn test_extreme_aspect_ratio_clamps_to_at_least_1px() {
    let img = RgbaImage::from_pixel(2000, 2, Rgba([200, 100, 50, 255]));
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        max_dimension: 1100,
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("extreme ratio must not panic");
    assert_eq!(prepared.width, 1100);
    assert!(prepared.height >= 1);
}

#[test]
fn test_alpha_flattens_onto_white_for_jpeg() {
    let mut img = RgbaImage::new(32, 32);
    for (x, _y, px) in img.enumerate_pixels_mut() {
        if x < 16 {
            *px = Rgba([0, 0, 0, 0]);
        } else {
            *px = Rgba([255, 0, 0, 128]);
        }
    }
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        upload_format: "jpeg".to_string(),
        quality: 95,
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("preprocess alpha");
    let decoded = image::load_from_memory_with_format(&prepared.bytes, ImageFormat::Jpeg)
        .expect("decode JPEG")
        .to_rgb8();

    let transparent_px = decoded.get_pixel(4, 16);
    assert!(transparent_px[0] >= 245);
    assert!(transparent_px[1] >= 245);
    assert!(transparent_px[2] >= 245);

    let blended_px = decoded.get_pixel(26, 16);
    assert!(blended_px[0] >= 230);
    assert!(blended_px[1] >= 95 && blended_px[1] <= 165);
    assert!(blended_px[2] >= 95 && blended_px[2] <= 165);
}

#[test]
fn test_png_upload_format_preserves_png() {
    let img = RgbaImage::from_pixel(64, 48, Rgba([10, 200, 100, 128]));
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        upload_format: "png".to_string(),
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("png format");
    assert_eq!(prepared.mime, "image/png");
    assert_eq!(prepared.filename, "wayloop.png");
    assert!(wayloop_core::is_valid_png_header(&prepared.bytes));
}

#[test]
fn test_unknown_upload_format_falls_back_to_jpeg() {
    let img = RgbaImage::from_pixel(32, 32, Rgba([50, 80, 120, 255]));
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        upload_format: "avif-typo".to_string(),
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("fallback to jpeg");
    assert_eq!(prepared.mime, "image/jpeg");
    assert!(prepared.bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
}

#[test]
fn test_rejects_invalid_png_magic_and_empty_input() {
    let cfg = GoogleLensConfig::default();
    assert!(matches!(
        prepare_image_for_search(&[], &cfg),
        Err(ProviderError::InvalidImage(_))
    ));
    assert!(matches!(
        prepare_image_for_search(b"not a png image at all", &cfg),
        Err(ProviderError::InvalidImage(_))
    ));
}

#[test]
fn test_rejects_decompression_bomb_header_over_64mp() {
    let bomb = craft_ihdr_only_png(10_000, 10_000);
    let cfg = GoogleLensConfig::default();
    let err = prepare_image_for_search(&bomb, &cfg).expect_err("must reject >64MP PNG");
    assert!(matches!(err, ProviderError::InvalidImage(_)));
}

#[test]
fn test_jpeg_alpha_flatten_before_resize_avoids_dark_halo() {
    let mut img = RgbaImage::new(400, 400);
    for (x, _y, px) in img.enumerate_pixels_mut() {
        if x < 200 {
            *px = Rgba([255, 255, 255, 255]);
        } else {
            *px = Rgba([0, 0, 0, 0]);
        }
    }
    let png = encode_rgba_png(&img);
    let cfg = GoogleLensConfig {
        max_dimension: 100,
        upload_format: "jpeg".to_string(),
        quality: 100,
        ..GoogleLensConfig::default()
    };

    let prepared = prepare_image_for_search(&png, &cfg).expect("preprocess seam image");
    assert_eq!(prepared.width, 100);
    assert_eq!(prepared.height, 100);

    let decoded = image::load_from_memory_with_format(&prepared.bytes, ImageFormat::Jpeg)
        .expect("decode JPEG")
        .to_rgb8();

    for x in 45..55 {
        let px = decoded.get_pixel(x, 50);
        assert!(
            px[0] >= 250 && px[1] >= 250 && px[2] >= 250,
            "unexpected dark halo at x={x}: {px:?}"
        );
    }
}

#[test]
fn test_opaque_rgb8_fast_path_matches_rgba8_flatten() {
    let mut rgb = image::RgbImage::new(40, 30);
    let mut rgba = RgbaImage::new(40, 30);
    for y in 0..30 {
        for x in 0..40 {
            let r = (x * 6) as u8;
            let g = (y * 8) as u8;
            let b = ((x + y) * 3) as u8;
            rgb.put_pixel(x, y, image::Rgb([r, g, b]));
            rgba.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    let mut rgb_png = Vec::new();
    rgb.write_to(&mut std::io::Cursor::new(&mut rgb_png), ImageFormat::Png)
        .expect("encode RGB8 PNG");
    let rgba_png = encode_rgba_png(&rgba);

    let cfg = GoogleLensConfig {
        max_dimension: 64,
        upload_format: "jpeg".to_string(),
        quality: 90,
        ..GoogleLensConfig::default()
    };

    let prep_rgb = prepare_image_for_search(&rgb_png, &cfg).expect("prep rgb8");
    let prep_rgba = prepare_image_for_search(&rgba_png, &cfg).expect("prep rgba8");
    assert_eq!(prep_rgb, prep_rgba);

    // Also verify mul_div255 matches exact integer division across all 256 alpha values.
    for a in 0u16..=255 {
        let inv_a = 255 - a;
        for c in [0u16, 1, 37, 128, 200, 255] {
            let exact = ((c * a + 255 * inv_a + 127) / 255) as u8;
            let fast = mul_div255(c, a, inv_a);
            assert!(
                exact.abs_diff(fast) <= 1,
                "a={a} c={c}: exact={exact} fast={fast}"
            );
        }
    }
}
