//! Pure-Rust CPU text renderer powered by `fontdue` with static Regular+Medium font lookup,
//! kerning, gamma-aware blending, and a bounded glyph cache for crisp QHD/HiDPI output.

use fontdue::{Font, FontSettings, Metrics};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use tiny_skia::{Pixmap, PixmapMut};
use tracing::{debug, warn};

/// Precomputed gamma LUTs replacing per-pixel `f32::powf` calls during text blending.
static GAMMA_LIGHT_LUT: LazyLock<[u8; 256]> = LazyLock::new(|| build_gamma_lut(0.78));
static GAMMA_DARK_LUT: LazyLock<[u8; 256]> = LazyLock::new(|| build_gamma_lut(0.92));

fn build_gamma_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = ((i as f32 / 255.0).powf(gamma) * 255.0).round() as u8;
    }
    lut
}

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
        let (regular, medium) = load_regular_and_medium_faces(preferred_family);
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

    /// Truncates `text` with a trailing `…` in a single `O(N)` pass so it fits within `max_w`.
    pub fn truncate_text_fit(&self, text: &str, px: f32, max_w: f32, use_medium: bool) -> String {
        if max_w <= 0.0 {
            return String::new();
        }
        let (_, Some(font)) = self.pick_font(use_medium) else {
            return text.to_string();
        };
        let safe_px = px.max(1.0);
        let ellipsis_w = font.metrics('…', safe_px).advance_width;
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        let mut fit_byte_end = 0usize;
        let mut overflowed = false;

        for (byte_idx, ch) in text.char_indices() {
            let mut step = font.metrics(ch, safe_px).advance_width;
            if let Some(p) = prev
                && let Some(kern) = font.horizontal_kern(p, ch, safe_px)
            {
                step += kern;
            }
            let next_w = width + step;
            let ellipsis_kern = font.horizontal_kern(ch, '…', safe_px).unwrap_or(0.0);
            if next_w > max_w {
                overflowed = true;
                break;
            }
            width = next_w;
            if width + ellipsis_kern + ellipsis_w <= max_w {
                fit_byte_end = byte_idx + ch.len_utf8();
            }
            prev = Some(ch);
        }

        if !overflowed {
            return text.to_string();
        }
        let prefix = &text[..fit_byte_end];
        let mut out = String::with_capacity(prefix.len() + '…'.len_utf8());
        out.push_str(prefix);
        out.push('…');
        out
    }

    /// Keeps the rightmost characters of `text` fitting `max_w` with a leading `…` in `O(N)` time.
    pub fn tail_truncate_fit(&self, text: &str, px: f32, max_w: f32) -> String {
        if max_w <= 0.0 {
            return "…".to_string();
        }
        let (_, Some(font)) = self.pick_font(false) else {
            return text.to_string();
        };
        let safe_px = px.max(1.0);
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        if chars.is_empty() {
            return String::new();
        }
        let mut total_w = 0.0f32;
        let mut prev: Option<char> = None;
        for &(_, ch) in &chars {
            if let Some(p) = prev
                && let Some(kern) = font.horizontal_kern(p, ch, safe_px)
            {
                total_w += kern;
            }
            total_w += font.metrics(ch, safe_px).advance_width;
            prev = Some(ch);
        }
        if total_w <= max_w {
            return text.to_string();
        }

        let ellipsis_w = font.metrics('…', safe_px).advance_width;
        let mut suffix_w = 0.0f32;
        let mut start_byte = text.len();
        let mut next_ch: Option<char> = None;
        for &(byte_idx, ch) in chars.iter().rev() {
            let mut step = font.metrics(ch, safe_px).advance_width;
            if let Some(nc) = next_ch
                && let Some(kern) = font.horizontal_kern(ch, nc, safe_px)
            {
                step += kern;
            }
            let ell_kern = font.horizontal_kern('…', ch, safe_px).unwrap_or(0.0);
            if ellipsis_w + ell_kern + suffix_w + step > max_w {
                break;
            }
            suffix_w += step;
            start_byte = byte_idx;
            next_ch = Some(ch);
        }

        let suffix = &text[start_byte..];
        let mut out = String::with_capacity('…'.len_utf8() + suffix.len());
        out.push('…');
        out.push_str(suffix);
        out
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
        self.draw_text_mut(&mut pixmap.as_mut(), x, y, text, px, rgba);
    }

    /// Renders single-line Regular text directly into a borrowed [`PixmapMut`].
    pub fn draw_text_mut(
        &self,
        pixmap: &mut PixmapMut<'_>,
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
        self.draw_text_medium_mut(&mut pixmap.as_mut(), x, y, text, px, rgba);
    }

    /// Renders single-line Medium text directly into a borrowed [`PixmapMut`].
    pub fn draw_text_medium_mut(
        &self,
        pixmap: &mut PixmapMut<'_>,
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
        pixmap: &mut PixmapMut<'_>,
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
        let gamma_lut: &[u8; 256] = if luma > 135.0 {
            &GAMMA_LIGHT_LUT
        } else {
            &GAMMA_DARK_LUT
        };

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
                    let boosted = u16::from(gamma_lut[usize::from(raw_cov)]);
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

fn load_regular_and_medium_faces(preferred_family: &str) -> (Option<Font>, Option<Font>) {
    let trimmed = preferred_family.trim();
    let reg_patterns = build_fontconfig_patterns(trimmed, false);
    let med_patterns = build_fontconfig_patterns(trimmed, true);

    // Resolve Regular lazily: only spawn the fallback `fc-match sans-serif` if the preferred
    // pattern fails to resolve or lacks Cyrillic coverage.
    for reg_pat in &reg_patterns {
        let Some((reg_path, reg_idx)) = resolve_via_fontconfig(reg_pat) else {
            continue;
        };
        let Some(bytes) = read_static_font_bytes(&reg_path) else {
            continue;
        };
        let Some(reg_font) = parse_font_from_slice(&bytes, reg_idx) else {
            continue;
        };
        if !supports_cyrillic(&reg_font) {
            continue;
        }

        // Resolve Medium lazily; if it maps to the same font collection, reuse `bytes`.
        let mut med_font = None;
        for med_pat in &med_patterns {
            let Some((med_path, med_idx)) = resolve_via_fontconfig(med_pat) else {
                continue;
            };
            let candidate = if med_path == reg_path {
                parse_font_from_slice(&bytes, med_idx).filter(supports_cyrillic)
            } else {
                try_load_font_file(&med_path, med_idx).filter(supports_cyrillic)
            };
            if candidate.is_some() {
                med_font = candidate;
                break;
            }
        }
        drop(bytes);
        debug!(
            path = ?reg_path,
            regular_index = reg_idx,
            medium_loaded = med_font.is_some(),
            "Loaded Regular+Medium static font faces via lazy fontconfig"
        );
        return (Some(reg_font), med_font);
    }

    let regular = load_regular_face_fallback(trimmed);
    let medium = if regular.is_some() {
        load_medium_from_patterns(&med_patterns)
    } else {
        None
    };
    (regular, medium)
}

fn build_fontconfig_patterns(trimmed_family: &str, medium: bool) -> Vec<String> {
    let style = if medium {
        "weight=medium:variable=false"
    } else {
        "style=Regular:variable=false"
    };
    let mut out = Vec::with_capacity(2);
    if !trimmed_family.is_empty() {
        out.push(format!("{trimmed_family}:{style}"));
    }
    let fallback = format!("sans-serif:{style}");
    if !out.contains(&fallback) {
        out.push(fallback);
    }
    out
}

fn load_medium_from_patterns(patterns: &[String]) -> Option<Font> {
    for pat in patterns {
        if let Some((path, idx)) = resolve_via_fontconfig(pat)
            && let Some(font) = try_load_font_file(&path, idx)
            && supports_cyrillic(&font)
        {
            debug!(path = ?path, index = idx, "Loaded static Medium font via fontconfig");
            return Some(font);
        }
    }
    None
}

fn load_regular_face_fallback(trimmed: &str) -> Option<Font> {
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

fn read_static_font_bytes(path: &Path) -> Option<Vec<u8>> {
    if !path.is_file() || is_variable_font_path(path) {
        return None;
    }
    fs::read(path).ok()
}

fn parse_font_from_slice(bytes: &[u8], collection_index: u32) -> Option<Font> {
    let settings = FontSettings {
        collection_index,
        scale: 40.0,
        load_substitutions: false,
    };
    Font::from_bytes(bytes, settings).ok()
}

fn try_load_font_file(path: &Path, collection_index: u32) -> Option<Font> {
    let bytes = read_static_font_bytes(path)?;
    // Parse from a slice so the raw font file buffer is dropped immediately after font creation.
    let font = parse_font_from_slice(&bytes, collection_index);
    drop(bytes);
    font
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
#[path = "text_test.rs"]
mod tests;
