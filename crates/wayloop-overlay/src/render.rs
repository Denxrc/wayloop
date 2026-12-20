//! CPU rendering helpers, pixel conversion, output matching, and HiDPI buffer math.

use crate::error::{OverlayError, OverlayResult};
use tiny_skia::{BlendMode, Color, IntSize, Paint, Pixmap, Rect, Transform};
use wayland_client::protocol::wl_shm;
use wayloop_capture::CapturedOutput;

/// Target `wl_shm` pixel format for presenting `tiny-skia` premultiplied buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmTargetFormat {
    /// Little-endian bytes `[R, G, B, A]` — matches `tiny-skia` layout directly without swizzling.
    Abgr8888,
    /// Little-endian bytes `[B, G, R, A]` — universally required by the Wayland specification.
    Argb8888,
}

impl ShmTargetFormat {
    /// Returns the corresponding `wl_shm::Format` protocol enum value.
    pub fn wl_format(self) -> wl_shm::Format {
        match self {
            Self::Abgr8888 => wl_shm::Format::Abgr8888,
            Self::Argb8888 => wl_shm::Format::Argb8888,
        }
    }
}

/// Selects the optimal `wl_shm` format, preferring zero-swizzle `Abgr8888` when advertised.
pub fn select_shm_format(advertised: &[wl_shm::Format]) -> ShmTargetFormat {
    if advertised.contains(&wl_shm::Format::Abgr8888) {
        ShmTargetFormat::Abgr8888
    } else {
        ShmTargetFormat::Argb8888
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` hex color strings into `(r, g, b, a)`.
pub fn parse_hex_rgba(hex: &str) -> Option<(u8, u8, u8, u8)> {
    let digits = hex.strip_prefix('#')?;
    match digits.len() {
        6 => {
            let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
            Some((r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
            let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
            let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
            let a = u8::from_str_radix(&digits[6..8], 16).ok()?;
            Some((r, g, b, a))
        }
        _ => None,
    }
}

/// Clamps dimming opacity safely into `[0.0, 1.0]`, treating non-finite inputs as `0.0`.
fn sanitize_dim_opacity(dim_opacity: f32) -> f32 {
    if dim_opacity.is_finite() {
        dim_opacity.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Converts straight RGBA8 pixels to premultiplied RGBA8 and applies a black dimming scrim once.
pub fn bake_dimmed_pixmap(
    rgba: &[u8],
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<Pixmap> {
    if width == 0 || height == 0 {
        return Err(OverlayError::Render(
            "Pixmap dimensions must be non-zero".to_string(),
        ));
    }

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| OverlayError::Render("Pixmap byte size overflow".to_string()))?;
    if rgba.len() < expected_len {
        return Err(OverlayError::Render(format!(
            "Source RGBA buffer too small: expected {} bytes, got {}",
            expected_len,
            rgba.len()
        )));
    }

    let mut premul = vec![0u8; expected_len];
    let (src_chunks, _) = rgba[..expected_len].as_chunks::<4>();
    let (dst_chunks, _) = premul.as_chunks_mut::<4>();

    for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
        let a = src_px[3];
        if a == 255 {
            *dst_px = *src_px;
        } else if a == 0 {
            *dst_px = [0, 0, 0, 0];
        } else {
            let alpha = u16::from(a);
            dst_px[0] = ((u16::from(src_px[0]) * alpha + 127) / 255) as u8;
            dst_px[1] = ((u16::from(src_px[1]) * alpha + 127) / 255) as u8;
            dst_px[2] = ((u16::from(src_px[2]) * alpha + 127) / 255) as u8;
            dst_px[3] = a;
        }
    }

    let size = IntSize::from_wh(width, height)
        .ok_or_else(|| OverlayError::Render("Invalid pixmap dimensions".to_string()))?;
    let mut pixmap = Pixmap::from_vec(premul, size)
        .ok_or_else(|| OverlayError::Render("Failed to construct tiny-skia Pixmap".to_string()))?;

    let opacity = sanitize_dim_opacity(dim_opacity);
    if opacity > 0.0
        && let Some(rect) = Rect::from_xywh(0.0, 0.0, width as f32, height as f32)
    {
        let mut paint = Paint {
            blend_mode: BlendMode::SourceOver,
            anti_alias: false,
            ..Paint::default()
        };
        paint.set_color(Color::from_rgba(0.0, 0.0, 0.0, opacity).unwrap_or(Color::BLACK));
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }

    Ok(pixmap)
}

/// Creates a solid dimmed fallback pixmap (used when an output was hotplugged after capture).
pub fn bake_solid_dimmed_pixmap(
    width: u32,
    height: u32,
    dim_opacity: f32,
) -> OverlayResult<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| OverlayError::Render("Failed to allocate fallback Pixmap".to_string()))?;
    let opacity = sanitize_dim_opacity(dim_opacity);
    if let Some(color) = Color::from_rgba(0.0, 0.0, 0.0, opacity) {
        pixmap.fill(color);
    }
    Ok(pixmap)
}

/// Copies a `tiny-skia` premultiplied RGBA8 pixmap into a `wl_shm` buffer slice.
pub fn blit_pixmap_to_shm(
    pixmap: &Pixmap,
    dst: &mut [u8],
    format: ShmTargetFormat,
) -> OverlayResult<()> {
    let src = pixmap.data();
    if dst.len() < src.len() {
        return Err(OverlayError::Render(format!(
            "SHM destination buffer too small: expected {} bytes, got {}",
            src.len(),
            dst.len()
        )));
    }

    match format {
        ShmTargetFormat::Abgr8888 => {
            dst[..src.len()].copy_from_slice(src);
        }
        ShmTargetFormat::Argb8888 => {
            let (src_chunks, _) = src.as_chunks::<4>();
            let (dst_chunks, _) = dst[..src.len()].as_chunks_mut::<4>();
            for (src_px, dst_px) in src_chunks.iter().zip(dst_chunks.iter_mut()) {
                // RGBA -> BGRA (little-endian Argb8888).
                *dst_px = [src_px[2], src_px[1], src_px[0], src_px[3]];
            }
        }
    }

    Ok(())
}

/// Matches a Wayland layer-shell output to its pre-captured frame.
/// Priority: connector name -> logical desktop position -> discovery index.
pub fn match_captured_output<'a>(
    outputs: &'a [CapturedOutput],
    output_name: Option<&str>,
    logical_pos: Option<(i32, i32)>,
    index: usize,
) -> Option<&'a CapturedOutput> {
    if let Some(name) = output_name
        && let Some(found) = outputs
            .iter()
            .find(|o| o.output_name.as_deref() == Some(name))
    {
        return Some(found);
    }

    if let Some(pos) = logical_pos
        && let Some(found) = outputs.iter().find(|o| o.logical_position == pos)
    {
        return Some(found);
    }

    outputs.get(index)
}

/// Computes target physical buffer dimensions for a surface respecting `wp_viewporter`.
pub fn compute_buffer_dimensions(
    logical_w: u32,
    logical_h: u32,
    scale_120: Option<u32>,
    integer_scale: i32,
    captured_dims: Option<(u32, u32)>,
    has_viewporter: bool,
) -> (u32, u32) {
    let safe_int_scale = u32::try_from(integer_scale.max(1)).unwrap_or(1);

    if has_viewporter {
        if let Some((cw, ch)) = captured_dims
            && cw > 0
            && ch > 0
        {
            return (cw, ch);
        }

        if let Some(s120) = scale_120
            && s120 > 0
        {
            let bw = ((u64::from(logical_w) * u64::from(s120) + 60) / 120).max(1);
            let bh = ((u64::from(logical_h) * u64::from(s120) + 60) / 120).max(1);
            return (
                u32::try_from(bw).unwrap_or(logical_w.max(1)),
                u32::try_from(bh).unwrap_or(logical_h.max(1)),
            );
        }
    }

    (
        logical_w.saturating_mul(safe_int_scale).max(1),
        logical_h.saturating_mul(safe_int_scale).max(1),
    )
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use wayloop_capture::{CapturedFrame, OutputTransform};

    fn make_output(
        name: Option<&str>,
        global_name: u32,
        pos: (i32, i32),
        w: u32,
        h: u32,
    ) -> CapturedOutput {
        CapturedOutput {
            output_name: name.map(str::to_string),
            global_name,
            logical_position: pos,
            logical_size: Some((w as i32, h as i32)),
            scale_factor: 1,
            transform: OutputTransform::Normal,
            frame: CapturedFrame::new(vec![0u8; (w * h * 4) as usize], w, h),
        }
    }

    #[test]
    fn test_select_shm_format_prefers_abgr8888_and_falls_back_to_argb8888() {
        assert_eq!(
            select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Abgr8888]),
            ShmTargetFormat::Abgr8888
        );
        assert_eq!(
            select_shm_format(&[wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888]),
            ShmTargetFormat::Argb8888
        );
        assert_eq!(select_shm_format(&[]), ShmTargetFormat::Argb8888);
    }

    #[test]
    fn test_parse_hex_rgba_valid_and_invalid() {
        assert_eq!(parse_hex_rgba("#181825"), Some((0x18, 0x18, 0x25, 0xFF)));
        assert_eq!(parse_hex_rgba("#38BDF8E6"), Some((0x38, 0xBD, 0xF8, 0xE6)));
        assert_eq!(parse_hex_rgba("181825"), None);
        assert_eq!(parse_hex_rgba("#12345"), None);
        assert_eq!(parse_hex_rgba("#ZZZZZZ"), None);
    }

    #[test]
    fn test_bake_dimmed_pixmap_opacity_bounds_and_invalid_inputs() {
        let white = [255, 255, 255, 255];

        // Zero dimming keeps pixel untouched.
        let untouched = bake_dimmed_pixmap(&white, 1, 1, 0.0).expect("0.0 opacity");
        assert_eq!(untouched.data(), &[255, 255, 255, 255]);

        // NaN is sanitized to 0.0.
        let nan_dim = bake_dimmed_pixmap(&white, 1, 1, f32::NAN).expect("NaN opacity");
        assert_eq!(nan_dim.data(), &[255, 255, 255, 255]);

        // 1.0 (or >1.0 clamped) turns opaque white into black.
        let full_dim = bake_dimmed_pixmap(&white, 1, 1, 2.5).expect("clamped 1.0 opacity");
        assert_eq!(full_dim.data(), &[0, 0, 0, 255]);

        // 0.5 halves luminance approximately.
        let half_dim = bake_dimmed_pixmap(&white, 1, 1, 0.5).expect("0.5 opacity");
        assert!(half_dim.data()[0] > 120 && half_dim.data()[0] < 135);
        assert_eq!(half_dim.data()[3], 255);

        // Invalid dimensions and undersized buffer fail cleanly.
        assert!(bake_dimmed_pixmap(&white, 0, 1, 0.4).is_err());
        assert!(bake_dimmed_pixmap(&white, 1, 0, 0.4).is_err());
        assert!(bake_dimmed_pixmap(&[0, 0], 1, 1, 0.4).is_err());
    }

    #[test]
    fn test_blit_pixmap_to_shm_abgr_and_argb_and_undersized_dst() {
        let src_rgba = [10, 20, 30, 255];
        let pixmap = bake_dimmed_pixmap(&src_rgba, 1, 1, 0.0).expect("1x1 pixmap");

        let mut abgr_dst = [0u8; 4];
        blit_pixmap_to_shm(&pixmap, &mut abgr_dst, ShmTargetFormat::Abgr8888).expect("abgr blit");
        assert_eq!(abgr_dst, [10, 20, 30, 255]);

        let mut argb_dst = [0u8; 4];
        blit_pixmap_to_shm(&pixmap, &mut argb_dst, ShmTargetFormat::Argb8888).expect("argb blit");
        assert_eq!(argb_dst, [30, 20, 10, 255]);

        let mut too_small = [0u8; 3];
        assert!(blit_pixmap_to_shm(&pixmap, &mut too_small, ShmTargetFormat::Abgr8888).is_err());
    }

    #[test]
    fn test_match_captured_output_priority_name_pos_index() {
        let outputs = vec![
            make_output(Some("DP-1"), 1, (0, 0), 2560, 1440),
            make_output(Some("HDMI-A-1"), 2, (2560, 0), 1920, 1080),
        ];

        // Priority 1: exact name wins over position and index.
        let by_name = match_captured_output(&outputs, Some("HDMI-A-1"), Some((0, 0)), 0)
            .expect("match by name");
        assert_eq!(by_name.output_name.as_deref(), Some("HDMI-A-1"));

        // Priority 2: logical position wins over index when name does not match.
        let by_pos = match_captured_output(&outputs, Some("UNKNOWN"), Some((2560, 0)), 0)
            .expect("match by pos");
        assert_eq!(by_pos.output_name.as_deref(), Some("HDMI-A-1"));

        // Priority 3: index fallback when neither name nor position matches.
        let by_idx =
            match_captured_output(&outputs, None, Some((9999, 0)), 1).expect("match by index");
        assert_eq!(by_idx.output_name.as_deref(), Some("HDMI-A-1"));

        // Out-of-bounds fallback returns None.
        assert!(match_captured_output(&outputs, None, Some((9999, 0)), 5).is_none());
    }

    #[test]
    fn test_compute_buffer_dimensions_with_and_without_viewporter() {
        // Viewporter prefers native captured dimensions for 1:1 sharpness.
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), true),
            (1920, 1080)
        );

        // Viewporter without captured dims uses fractional scale (150/120 = 1.25).
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, None, true),
            (1920, 1080)
        );

        // Without viewporter, integer scale is enforced (ignoring captured/fractional dims).
        assert_eq!(
            compute_buffer_dimensions(1536, 864, Some(150), 2, Some((1920, 1080)), false),
            (3072, 1728)
        );

        // Never returns zero dimensions.
        assert_eq!(
            compute_buffer_dimensions(0, 0, None, 0, None, false),
            (1, 1)
        );
    }
}
