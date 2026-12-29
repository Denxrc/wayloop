//! Text assembly and mixed-script homoglyph normalization for OCR output.

/// Joins non-empty spans within each line with `" "` and non-empty lines with `"\n"`.
#[must_use]
pub fn assemble_text(lines: &[Vec<String>]) -> String {
    let mut assembled_lines = Vec::new();
    for line in lines {
        let joined = line
            .iter()
            .map(|span| span.trim())
            .filter(|span| !span.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !joined.is_empty() {
            assembled_lines.push(joined);
        }
    }
    assembled_lines.join("\n")
}

fn is_cyrillic(ch: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&ch)
}

fn cyrillic_to_latin(ch: char) -> Option<char> {
    match ch {
        'А' => Some('A'),
        'В' => Some('B'),
        'Е' => Some('E'),
        'К' => Some('K'),
        'М' => Some('M'),
        'Н' => Some('H'),
        'О' => Some('O'),
        'Р' => Some('P'),
        'С' => Some('C'),
        'Т' => Some('T'),
        'У' => Some('Y'),
        'Х' => Some('X'),
        'І' => Some('I'),
        'а' => Some('a'),
        'е' => Some('e'),
        'о' => Some('o'),
        'р' => Some('p'),
        'с' => Some('c'),
        'у' => Some('y'),
        'х' => Some('x'),
        'і' => Some('i'),
        _ => None,
    }
}

fn latin_to_cyrillic(ch: char) -> Option<char> {
    match ch {
        'A' => Some('А'),
        'B' => Some('В'),
        'E' => Some('Е'),
        'K' => Some('К'),
        'M' => Some('М'),
        'H' => Some('Н'),
        'O' => Some('О'),
        'P' => Some('Р'),
        'C' => Some('С'),
        'T' => Some('Т'),
        'Y' => Some('У'),
        'X' => Some('Х'),
        'I' => Some('І'),
        'a' => Some('а'),
        'e' => Some('е'),
        'o' => Some('о'),
        'p' => Some('р'),
        'c' => Some('с'),
        'y' => Some('у'),
        'x' => Some('х'),
        'i' => Some('і'),
        _ => None,
    }
}

fn flush_alphabetic_segment(seg: &mut Vec<char>, out: &mut String) {
    let has_latin = seg.iter().any(|&c| c.is_ascii_alphabetic());
    let has_cyrillic = seg.iter().any(|&c| is_cyrillic(c));

    if !(has_latin && has_cyrillic) {
        for ch in seg.drain(..) {
            out.push(ch);
        }
        return;
    }

    let exclusive_latin = seg
        .iter()
        .filter(|&&c| c.is_ascii_alphabetic() && latin_to_cyrillic(c).is_none())
        .count();
    let exclusive_cyrillic = seg
        .iter()
        .filter(|&&c| is_cyrillic(c) && cyrillic_to_latin(c).is_none())
        .count();

    if exclusive_latin > 0 && exclusive_cyrillic == 0 {
        for ch in seg.iter_mut() {
            if let Some(lat) = cyrillic_to_latin(*ch) {
                *ch = lat;
            }
        }
        // Only rewrite `[a-z]I[a-z]` -> `l` inside mixed-script segments normalized to Latin
        // so pure ASCII identifiers (`getId`, `useInterval`) and acronyms (`AI`, `IO`) stay intact.
        for idx in 1..seg.len().saturating_sub(1) {
            let prev_lower = seg.get(idx - 1).is_some_and(char::is_ascii_lowercase);
            let is_cap_i = seg.get(idx) == Some(&'I');
            let next_lower = seg.get(idx + 1).is_some_and(char::is_ascii_lowercase);
            if prev_lower
                && is_cap_i
                && next_lower
                && let Some(slot) = seg.get_mut(idx)
            {
                *slot = 'l';
            }
        }
        for ch in seg.drain(..) {
            out.push(ch);
        }
    } else if exclusive_cyrillic > 0 && exclusive_latin == 0 {
        for ch in seg.drain(..) {
            out.push(latin_to_cyrillic(ch).unwrap_or(ch));
        }
    } else {
        for ch in seg.drain(..) {
            out.push(ch);
        }
    }
}

/// Normalizes visually identical Cyrillic/Latin lookalikes inside mixed-script alphabetic
/// sub-segments while preserving whitespace, punctuation, and pure-script tokens verbatim.
#[must_use]
pub fn normalize_mixed_script_homoglyphs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut seg = Vec::new();

    for ch in text.chars() {
        if ch.is_alphabetic() {
            seg.push(ch);
        } else {
            if !seg.is_empty() {
                flush_alphabetic_segment(&mut seg, &mut out);
            }
            out.push(ch);
        }
    }

    if !seg.is_empty() {
        flush_alphabetic_segment(&mut seg, &mut out);
    }

    out
}

#[cfg(test)]
#[path = "postprocess_test.rs"]
mod tests;
