//! Pure-Rust CPU text renderer powered by `fontdue` with static Regular+Medium font lookup,
//! kerning, gamma-aware blending, and a bounded glyph cache for crisp QHD/HiDPI output.

use fontdue::{Font, FontSettings, Metrics};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tiny_skia::Pixmap;
use tracing::{debug, warn};

/// Maximum recursion depth and file count when scanning fallback system font directories.
const MAX_SCAN_DEPTH: usize = 3;
const MAX_SCAN_FILES: usize = 80;
/// Maximum number of rasterized glyph bitmaps kept in memory.
const MAX_CACHED_GLYPHS: usize = 1024;

/// Curated fast-path static sans-serif font files (variable fonts are intentionally excluded
/// because `fontdue` rasterizes their un-instanced default Thin master).
const CURATED_FONT_PATHS: &[&str] = &[
    "/usr/share/fonts/open-sans/OpenSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/inter/Inter.ttc",
    "/usr/share/fonts/liberation-fonts/LiberationSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
];

type GlyphKey = (bool, char, u16);

/// Lightweight CPU font renderer used for capsule tooltips, optional labels, and settings sheet.
///
/// Gracefully degrades to a no-op if no usable system font is installed so the overlay always opens.
pub struct TextRenderer {
    regular: Option<Font>,
    medium: Option<Font>,
    glyph_cache: RefCell<HashMap<GlyphKey, (Metrics, Vec<u8>)>>,
}

impl std::fmt::Debug for TextRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextRenderer")
            .field("regular_loaded", &self.regular.is_some())
            .field("medium_loaded", &self.medium.is_some())
            .field("cached_glyphs", &self.glyph_cache.borrow().len())
            .finish()
    }
}

impl TextRenderer {
    /// Creates an empty no-op renderer (used in headless tests or when fonts are unavailable).
    pub fn empty() -> Self {
        Self {
            regular: None,
            medium: None,
            glyph_cache: RefCell::new(HashMap::new()),
        }
    }

    /// Discovers and loads static Regular + Medium system fonts preferring `preferred_family`
    /// and Latin + Cyrillic coverage.
    pub fn load_system_font(preferred_family: &str) -> Self {
        let regular = load_regular_face(preferred_family);
        let medium = if regular.is_some() {
            load_medium_face(preferred_family)
        } else {
            None
        };
        if regular.is_none() {
            warn!("No usable static Latin/Cyrillic sans-serif font found; text HUD will be blank");
        }
        Self {
            regular,
            medium,
            glyph_cache: RefCell::new(HashMap::new()),
        }
    }

    /// Returns whether a usable font face was loaded.
    pub fn is_loaded(&self) -> bool {
        self.regular.is_some()
    }

    /// Returns the number of cached glyph bitmaps currently stored.
    #[cfg(test)]
    pub(crate) fn cached_glyph_count(&self) -> usize {
        self.glyph_cache.borrow().len()
    }

    /// Measures single-line Regular text dimensions `(width, height)` in pixels at size `px`.
    pub fn measure_text(&self, text: &str, px: f32) -> (f32, f32) {
        self.measure_text_inner(text, px, false)
    }

    /// Measures single-line Medium text dimensions `(width, height)` in pixels at size `px`.
    pub fn measure_text_medium(&self, text: &str, px: f32) -> (f32, f32) {
        self.measure_text_inner(text, px, true)
    }

    /// Renders single-line Regular text anchored at top-left `(x, y)`.
    pub fn draw_text(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        text: &str,
        px: f32,
        rgba: (u8, u8, u8, u8),
    ) {
        self.draw_text_inner(pixmap, x, y, text, px, rgba, false);
    }

    /// Renders single-line Medium text anchored at top-left `(x, y)` (falls back to Regular).
    pub fn draw_text_medium(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        text: &str,
        px: f32,
        rgba: (u8, u8, u8, u8),
    ) {
        self.draw_text_inner(pixmap, x, y, text, px, rgba, true);
    }

    fn pick_font(&self, use_medium: bool) -> (bool, Option<&Font>) {
        if use_medium && let Some(med) = self.medium.as_ref() {
            (true, Some(med))
        } else {
            (false, self.regular.as_ref())
        }
    }

    fn measure_text_inner(&self, text: &str, px: f32, use_medium: bool) -> (f32, f32) {
        let (_, Some(font)) = self.pick_font(use_medium) else {
            return (0.0, 0.0);
        };
        let safe_px = px.max(1.0);
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev
                && let Some(kern) = font.horizontal_kern(p, ch, safe_px)
            {
                width += kern;
            }
            width += font.metrics(ch, safe_px).advance_width;
            prev = Some(ch);
        }
        let height = font
            .horizontal_line_metrics(safe_px)
            .map(|m| m.ascent - m.descent)
            .unwrap_or(safe_px);
        (width, height)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_inner(
        &self,
        pixmap: &mut Pixmap,
        x: f32,
        y: f32,
        text: &str,
        px: f32,
        rgba: (u8, u8, u8, u8),
        use_medium: bool,
    ) {
        let (is_medium, Some(font)) = self.pick_font(use_medium) else {
            return;
        };
        let safe_px = px.max(1.0);
        let px_key = (safe_px * 4.0).round().clamp(4.0, u16::MAX as f32) as u16;
        let ascent = font
            .horizontal_line_metrics(safe_px)
            .map(|m| m.ascent)
            .unwrap_or(safe_px * 0.8);
        let baseline_y = (y + ascent).round();

        let buf_w = pixmap.width() as i32;
        let buf_h = pixmap.height() as i32;
        let dst = pixmap.data_mut();
        let (sr, sg, sb, sa) = rgba;
        let sa16 = u16::from(sa);
        if sa16 == 0 {
            return;
        }

        // Light text on dark Material You surfaces benefits from slightly fuller stem coverage.
        let luma = 0.2126 * f32::from(sr) + 0.7152 * f32::from(sg) + 0.0722 * f32::from(sb);
        let gamma = if luma > 135.0 { 0.78 } else { 0.92 };

        let mut cache = self.glyph_cache.borrow_mut();
        let mut pen_x = x;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev
                && let Some(kern) = font.horizontal_kern(p, ch, safe_px)
            {
                pen_x += kern;
            }
            let key = (is_medium, ch, px_key);
            if !cache.contains_key(&key) {
                if cache.len() >= MAX_CACHED_GLYPHS {
                    cache.clear();
                }
                let raster = font.rasterize(ch, safe_px);
                cache.insert(key, raster);
            }
            let Some((metrics, bitmap)) = cache.get(&key) else {
                prev = Some(ch);
                continue;
            };

            let gx0 = (pen_x + metrics.xmin as f32).round() as i32;
            let gy0 = (baseline_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;

            for row in 0..metrics.height {
                let dy = gy0 + row as i32;
                if dy < 0 || dy >= buf_h {
                    continue;
                }
                let src_row = row * metrics.width;
                let dst_row = (dy as usize) * (buf_w as usize) * 4;
                for col in 0..metrics.width {
                    let dx = gx0 + col as i32;
                    if dx < 0 || dx >= buf_w {
                        continue;
                    }
                    let raw_cov = bitmap[src_row + col];
                    if raw_cov == 0 {
                        continue;
                    }
                    let boosted = ((f32::from(raw_cov) / 255.0).powf(gamma) * 255.0).round() as u16;
                    let eff_a = (boosted * sa16 + 127) / 255;
                    if eff_a == 0 {
                        continue;
                    }
                    let inv_a = 255 - eff_a;
                    let idx = dst_row + (dx as usize) * 4;
                    let ps_r = (u16::from(sr) * eff_a + 127) / 255;
                    let ps_g = (u16::from(sg) * eff_a + 127) / 255;
                    let ps_b = (u16::from(sb) * eff_a + 127) / 255;

                    dst[idx] = (ps_r + (u16::from(dst[idx]) * inv_a + 127) / 255).min(255) as u8;
                    dst[idx + 1] =
                        (ps_g + (u16::from(dst[idx + 1]) * inv_a + 127) / 255).min(255) as u8;
                    dst[idx + 2] =
                        (ps_b + (u16::from(dst[idx + 2]) * inv_a + 127) / 255).min(255) as u8;
                    dst[idx + 3] =
                        (eff_a + (u16::from(dst[idx + 3]) * inv_a + 127) / 255).min(255) as u8;
                }
            }

            pen_x += metrics.advance_width;
            prev = Some(ch);
        }
    }
}

fn load_regular_face(preferred_family: &str) -> Option<Font> {
    let trimmed = preferred_family.trim();
    if !trimmed.is_empty() {
        let pat = format!("{trimmed}:style=Regular:variable=false");
        if let Some((path, idx)) = resolve_via_fontconfig(&pat)
            && let Some(font) = try_load_font_file(&path, idx)
            && supports_cyrillic(&font)
        {
            debug!(path = ?path, index = idx, "Loaded preferred static Regular font via fontconfig");
            return Some(font);
        }
    }
    if let Some((path, idx)) = resolve_via_fontconfig("sans-serif:style=Regular:variable=false")
        && let Some(font) = try_load_font_file(&path, idx)
        && supports_cyrillic(&font)
    {
        debug!(path = ?path, index = idx, "Loaded fallback static Regular font via fontconfig");
        return Some(font);
    }

    let preferred_norm: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();

    let mut latin_fallback: Option<(Font, PathBuf)> = None;
    let mut candidates: Vec<PathBuf> = CURATED_FONT_PATHS.iter().map(PathBuf::from).collect();
    if !preferred_norm.is_empty() {
        candidates.sort_by_key(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if name.contains(&preferred_norm) { 0 } else { 1 }
        });
    }

    for path in &candidates {
        if is_variable_font_path(path) {
            continue;
        }
        if let Some(font) = try_load_font_file(path, 0) {
            if supports_cyrillic(&font) {
                debug!(path = ?path, "Loaded static font with Latin + Cyrillic support");
                return Some(font);
            }
            if supports_latin(&font) && latin_fallback.is_none() {
                latin_fallback = Some((font, path.clone()));
            }
        }
    }

    let mut roots = vec![PathBuf::from("/usr/share/fonts")];
    if let Ok(home) = std::env::var("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/fonts"));
    }

    let mut files = Vec::new();
    for root in roots {
        collect_font_files(&root, 0, &mut files);
        if files.len() >= MAX_SCAN_FILES {
            break;
        }
    }

    for path in files {
        if let Some(font) = try_load_font_file(&path, 0) {
            if supports_cyrillic(&font) {
                debug!(path = ?path, "Loaded discovered static font with Cyrillic support");
                return Some(font);
            }
            if supports_latin(&font) && latin_fallback.is_none() {
                latin_fallback = Some((font, path));
            }
        }
    }

    if let Some((font, path)) = latin_fallback {
        warn!(path = ?path, "Using Latin-only fallback font; Cyrillic glyphs may be missing");
        return Some(font);
    }
    None
}

fn load_medium_face(preferred_family: &str) -> Option<Font> {
    let trimmed = preferred_family.trim();
    if !trimmed.is_empty() {
        let pat = format!("{trimmed}:weight=medium:variable=false");
        if let Some((path, idx)) = resolve_via_fontconfig(&pat)
            && let Some(font) = try_load_font_file(&path, idx)
            && supports_cyrillic(&font)
        {
            debug!(path = ?path, index = idx, "Loaded preferred static Medium font via fontconfig");
            return Some(font);
        }
    }
    if let Some((path, idx)) = resolve_via_fontconfig("sans-serif:weight=medium:variable=false")
        && let Some(font) = try_load_font_file(&path, idx)
        && supports_cyrillic(&font)
    {
        debug!(path = ?path, index = idx, "Loaded fallback static Medium font via fontconfig");
        return Some(font);
    }
    None
}

fn resolve_via_fontconfig(pattern: &str) -> Option<(PathBuf, u32)> {
    let output = Command::new("fc-match")
        .args(["-f", "%{file}\t%{index}\n", pattern])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8(output.stdout).ok()?;
    let trimmed = line.trim();
    let (file_str, idx_str) = trimmed.split_once('\t')?;
    let path = PathBuf::from(file_str);
    if !path.is_file() || is_variable_font_path(&path) {
        return None;
    }
    let index = idx_str.trim().parse::<u32>().ok().unwrap_or(0);
    Some((path, index))
}

fn is_variable_font_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().contains("variable"))
}

fn try_load_font_file(path: &Path, collection_index: u32) -> Option<Font> {
    if !path.is_file() || is_variable_font_path(path) {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let settings = FontSettings {
        collection_index,
        scale: 40.0,
        load_substitutions: false,
    };
    Font::from_bytes(bytes, settings).ok()
}

fn supports_latin(font: &Font) -> bool {
    font.lookup_glyph_index('A') != 0 && font.lookup_glyph_index('a') != 0
}

fn supports_cyrillic(font: &Font) -> bool {
    supports_latin(font) && font.lookup_glyph_index('Я') != 0 && font.lookup_glyph_index('а') != 0
}

fn collect_font_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCAN_FILES {
            break;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_font_files(&path, depth + 1, out);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.contains("variable")
            || name.contains("bold")
            || name.contains("italic")
            || name.contains("oblique")
            || name.contains("emoji")
            || name.contains("symbol")
            || name.contains("nerd")
        {
            continue;
        }
        out.push(path);
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn test_text_renderer_measure_and_draw_smoke() {
        let renderer = TextRenderer::load_system_font("Inter");
        let mut pixmap = Pixmap::new(260, 80).expect("allocate pixmap");
        let (w, h) = renderer.measure_text("Привет Wayloop", 14.0);
        renderer.draw_text(
            &mut pixmap,
            8.0,
            8.0,
            "Привет Wayloop",
            14.0,
            (255, 255, 255, 255),
        );
        let (mw, mh) = renderer.measure_text_medium("Заголовок", 12.0);
        renderer.draw_text_medium(
            &mut pixmap,
            8.0,
            36.0,
            "Заголовок",
            12.0,
            (168, 199, 250, 255),
        );
        if renderer.is_loaded() {
            assert!(w > 0.0 && h > 0.0);
            assert!(mw > 0.0 && mh > 0.0);
            assert!(pixmap.data().iter().any(|&b| b != 0));
            let count_after_first = renderer.cached_glyph_count();
            assert!(count_after_first > 0);
            // Second draw hits cache without duplicating entries.
            renderer.draw_text(
                &mut pixmap,
                8.0,
                8.0,
                "Привет Wayloop",
                14.0,
                (255, 255, 255, 255),
            );
            assert_eq!(renderer.cached_glyph_count(), count_after_first);
        }
    }

    #[test]
    fn test_variable_font_paths_excluded() {
        assert!(is_variable_font_path(Path::new(
            "/usr/share/fonts/inter/InterVariable.ttf"
        )));
        assert!(!is_variable_font_path(Path::new(
            "/usr/share/fonts/inter/Inter.ttc"
        )));
        assert!(!is_variable_font_path(Path::new(
            "/usr/share/fonts/open-sans/OpenSans-Regular.ttf"
        )));
    }
}
