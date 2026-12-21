use crate::cards_db::{CardInfo, CardsDb};
use card_ocr::{find_bundle, OcrLine, PpOcrEngine};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct ParsedCardText {
    pub name: String,
    pub collector_number: String,
    pub set_code: String,
    pub foil: String,
    pub is_token: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IdentifyResult {
    pub matched: Option<CardInfo>,
    pub match_kind: Option<String>,
    pub ocr: Option<ParsedCardText>,
    pub provider: String,
    pub elapsed_ms: u64,
}

/// Shared in-process PP-OCRv6 engine (lazily loaded on first capture; CPU or WebGPU GPU).
pub struct InProcessOcr {
    engine: Mutex<Option<Result<PpOcrEngine, String>>>,
    provider_pref: String,
}

impl InProcessOcr {
    pub fn new(provider_pref: impl Into<String>) -> Self {
        Self {
            engine: Mutex::new(None),
            provider_pref: provider_pref.into(),
        }
    }

    pub fn read_lines_rgb(
        &self,
        rgb: &card_cv::img::ImgRgb,
    ) -> Result<(Vec<OcrLine>, String), String> {
        let mut guard = self.engine.lock().unwrap();
        if guard.is_none() {
            let loaded = match find_bundle(None) {
                Some(bundle) => PpOcrEngine::load(&bundle, 4, &self.provider_pref)
                    .map_err(|e| e.to_string()),
                None => Err("PP-OCRv6 model bundle not found".to_string()),
            };
            if let Ok(ref eng) = loaded {
                tracing::info!("In-process card-ocr ready ({})", eng.provider);
            } else if let Err(ref e) = loaded {
                tracing::warn!("In-process card-ocr unavailable: {e}");
            }
            *guard = Some(loaded);
        }
        match guard.as_mut().unwrap() {
            Ok(eng) => {
                let prov = eng.provider.clone();
                let lines = eng.read_lines(rgb).map_err(|e| e.to_string())?;
                Ok((lines, prov))
            }
            Err(e) => Err(e.clone()),
        }
    }

    pub fn identify_jpeg(&self, jpeg_bytes: &[u8], cards_db: &CardsDb) -> Result<IdentifyResult, String> {
        let t0 = Instant::now();
        let dyn_img = image::load_from_memory(jpeg_bytes)
            .map_err(|e| format!("invalid image: {e}"))?;
        let rgb_img = dyn_img.to_rgb8();
        let w = rgb_img.width() as usize;
        let h = rgb_img.height() as usize;
        let rgb = card_cv::img::ImgRgb::from_raw(w, h, rgb_img.into_raw());
        let (lines, provider) = self.read_lines_rgb(&rgb)?;

        let parsed = parse_magic(&lines, w as f32, h as f32);
        let (matched, match_kind) = if let Some(ref p) = parsed {
            let lookup_set = if p.is_token && !p.set_code.is_empty() {
                format!("T{}", p.set_code)
            } else {
                p.set_code.clone()
            };
            if !lookup_set.is_empty() && !p.collector_number.is_empty() {
                if let Some(card) = cards_db.get_by_set_number(&lookup_set, &p.collector_number) {
                    (Some(card), Some("set_number".to_string()))
                } else if !p.name.is_empty() {
                    let hits = cards_db.search(&p.name, Some(&lookup_set), 5);
                    if let Some(c) = hits.into_iter().next() {
                        (Some(c), Some("name_set".to_string()))
                    } else {
                        let hits = cards_db.search(&p.name, None, 5);
                        (hits.into_iter().next(), Some("name".to_string()))
                    }
                } else {
                    (None, None)
                }
            } else if !p.name.is_empty() {
                let hits = cards_db.search(&p.name, None, 5);
                let first = hits.into_iter().next();
                let kind = first.as_ref().map(|_| "name".to_string());
                (first, kind)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        Ok(IdentifyResult {
            matched,
            match_kind,
            ocr: parsed,
            provider,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        })
    }
}

const LANGUAGES: &[&str] = &[
    "EN", "DE", "FR", "IT", "ES", "SP", "PT", "JP", "JA", "KO", "KR", "RU", "CS", "CT", "ZHS",
    "ZHT", "PH",
];

fn fix_digit_lookalikes(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let keep_suffix = (4..=5).contains(&chars.len()) && chars.last().is_some_and(|c| c.is_ascii_lowercase());
    let limit = if keep_suffix { chars.len() - 1 } else { chars.len() };
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        if i < limit {
            out.push(match c {
                'O' | 'o' | 'D' => '0',
                'B' => '8',
                'I' | 'l' => '1',
                'S' => '5',
                'Z' => '2',
                other => other,
            });
        } else {
            out.push(c);
        }
    }
    out
}

fn is_digit_lookalike(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, 'O' | 'o' | 'D' | 'B' | 'I' | 'l' | 'S' | 'Z')
}

fn parse_collector_number(text: &str) -> Option<(String, bool)> {
    let t = text.trim();
    let bytes = t.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    // Pattern 1: "U 0208", "M0128", "T 0001"
    if bytes[0].is_ascii_uppercase() {
        let is_token = bytes[0] == b'T';
        let mut rest = t[1..].trim_start();
        if let Some(stripped) = rest.strip_prefix('.') {
            rest = stripped.trim_start();
        }
        let tok = rest.split_whitespace().next().unwrap_or("");
        if (3..=5).contains(&tok.len()) {
            let core = if (4..=5).contains(&tok.len()) && tok.ends_with(|c: char| c.is_ascii_lowercase()) {
                &tok[..tok.len() - 1]
            } else {
                tok
            };
            if core.chars().all(is_digit_lookalike)
                && core.chars().filter(|c| c.is_ascii_digit()).count() >= 2
            {
                return Some((fix_digit_lookalikes(tok), is_token));
            }
        }
    }

    // Pattern 2: 3-5 digits alone at start ("0208", "042", "208", "0233a")
    let first = t.split_whitespace().next().unwrap_or("");
    if (3..=5).contains(&first.len()) {
        let core = if (4..=5).contains(&first.len()) && first.ends_with(|c: char| c.is_ascii_lowercase()) {
            &first[..first.len() - 1]
        } else {
            first
        };
        if core.chars().all(is_digit_lookalike)
            && core.chars().filter(|c| c.is_ascii_digit()).count() >= 2
        {
            return Some((fix_digit_lookalikes(first), false));
        }
    }

    // Pattern 3: Older / pre-2023 cards "123/281", "12/60", "O42/281"
    if let Some((left, right)) = first.split_once('/') {
        let right_clean = right.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        if (1..=4).contains(&left.len())
            && left.chars().all(is_digit_lookalike)
            && left.chars().any(|c| c.is_ascii_digit())
            && (2..=4).contains(&right_clean.len())
            && right_clean.chars().all(is_digit_lookalike)
            && right_clean.chars().filter(|c| c.is_ascii_digit()).count() >= 2
        {
            return Some((fix_digit_lookalikes(left), false));
        }
    }

    None
}

/// OCR lookalike substitutions for repairing a single garbled character in a 3-4 letter set code.
pub(crate) fn set_code_lookalikes(c: char) -> &'static [char] {
    match c.to_ascii_lowercase() {
        '0' => &['o', 'd', 'q'],
        'o' => &['0', 'd', 'q', 'c'],
        'd' => &['o', '0', 'b'],
        'h' => &['m', 'n', 'b'],
        'm' => &['h', 'n'],
        'r' => &['b', 'p', 'k'],
        'b' => &['r', 's', '8', 'd', 'h'],
        's' => &['b', '5', '8'],
        '5' => &['s'],
        '8' => &['b', 's'],
        '1' => &['i', 'l', 't'],
        'i' => &['1', 'l', 't'],
        'l' => &['1', 'i'],
        '2' => &['z'],
        'z' => &['2'],
        '6' => &['g'],
        'g' => &['6', 'c'],
        'c' => &['g', 'o'],
        'u' => &['v'],
        'v' => &['u'],
        'p' => &['f', 'r'],
        'f' => &['p', 'e'],
        _ => &[],
    }
}

/// True when `a` and `b` are same-length set codes differing in 1 OCR-lookalike character.
pub(crate) fn is_set_code_ocr_neighbor(a: &str, b: &str) -> bool {
    let a = a.to_ascii_lowercase();
    let b = b.to_ascii_lowercase();
    if a.len() != b.len() || a == b {
        return false;
    }
    let mut diffs = 0usize;
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca != cb {
            diffs += 1;
            if diffs > 1 || !set_code_lookalikes(ca).contains(&cb) {
                return false;
            }
        }
    }
    diffs == 1
}

/// Repair a raw set code using known Scryfall set codes when it is not itself a valid set.
fn repair_set_code(raw: &str, known_sets: Option<&HashSet<String>>) -> String {
    let low = raw.to_ascii_lowercase();
    let Some(known) = known_sets else {
        return low;
    };
    if known.is_empty() || known.contains(&low) {
        return low;
    }
    let chars: Vec<char> = low.chars().collect();
    let mut matches: Vec<String> = Vec::new();
    for i in 0..chars.len() {
        for &alt in set_code_lookalikes(chars[i]) {
            let mut cand = chars.clone();
            cand[i] = alt;
            let s: String = cand.into_iter().collect();
            if known.contains(&s) && !matches.contains(&s) {
                matches.push(s);
            }
        }
    }
    if matches.len() == 1 {
        matches.pop().unwrap()
    } else {
        low
    }
}

#[cfg(test)]
fn parse_set_and_foil(text: &str) -> Option<(String, String)> {
    parse_set_and_foil_with_sets(text, None)
}

fn parse_set_and_foil_with_sets(text: &str, known_sets: Option<&HashSet<String>>) -> Option<(String, String)> {
    let t = text.trim();
    let chars: Vec<char> = t.chars().collect();
    if chars.len() < 4 {
        return None;
    }
    // First 3 or 4 chars are alphanumeric set code (first 2 uppercase/digit)
    for set_len in [3usize, 4] {
        if chars.len() < set_len + 2 {
            continue;
        }
        let set_part: String = chars[..set_len].iter().collect();
        if !set_part
            .chars()
            .take(2)
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            || !set_part.chars().all(|c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        let rest: String = chars[set_len..].iter().collect();
        let rest_trim = rest.trim_start();
        let mut rest_chars = rest_trim.chars();
        let Some(first_after) = rest_chars.next() else {
            continue;
        };

        let (marker, after_marker) = if !first_after.is_ascii_alphanumeric() && !first_after.is_whitespace() {
            (Some(first_after), rest_chars.as_str().trim_start())
        } else {
            (None, rest_trim)
        };

        let upper_after = after_marker.to_ascii_uppercase();
        let lang_match = LANGUAGES.iter().any(|&lang| {
            if let Some(tail) = upper_after.strip_prefix(lang) {
                tail.is_empty()
                    || tail.starts_with(char::is_whitespace)
                    || tail.starts_with(|c: char| !c.is_ascii_alphanumeric())
                    || (tail.len() >= 2 && tail.chars().take(2).all(|c| c.is_ascii_uppercase()))
            } else {
                false
            }
        });
        if lang_match {
            let mut foil = match marker {
                Some('*' | '★' | '☆') => "foil",
                Some('·' | '•' | '.' | '-') => "non-foil",
                _ => "unknown",
            };
            // On foil cards PP-OCR often reads the ★ between the 3-letter set code and EN as
            // 'w'/'x' (e.g. "MSHwEN", "FRAwEN"), producing a 4-char non-existent set code.
            if set_len == 4 && marker.is_none() {
                if let Some(known) = known_sets {
                    let low4 = set_part.to_ascii_lowercase();
                    let low3 = low4[..3].to_string();
                    let last = low4.as_bytes()[3] as char;
                    if !known.contains(&low4) && matches!(last, 'w' | 'x') {
                        let fixed3 = repair_set_code(&low3, Some(known));
                        if known.contains(&fixed3) {
                            return Some((fixed3.to_ascii_uppercase(), "foil".to_string()));
                        }
                    }
                }
            }
            let fixed = repair_set_code(&set_part, known_sets);
            if foil == "unknown" && marker.is_none() {
                foil = "unknown";
            }
            return Some((fixed.to_ascii_uppercase(), foil.to_string()));
        }
    }

    // Fallback when EN was blurred/glared away, if we know the catalog's valid set codes:
    // match `<KNOWN_SET> <marker>` (e.g. "LTR ★", "MSH •").
    if let Some(known) = known_sets {
        if !known.is_empty() {
            for set_len in [3usize, 4] {
                if chars.len() <= set_len {
                    continue;
                }
                let set_part: String = chars[..set_len].iter().collect();
                if !set_part.chars().all(|c| c.is_ascii_alphanumeric()) {
                    continue;
                }
                let low = set_part.to_ascii_lowercase();
                if !known.contains(&low) {
                    continue;
                }
                let rest: String = chars[set_len..].iter().collect();
                let first_after = rest.trim_start().chars().next();
                let foil = match first_after {
                    Some('*' | '★' | '☆') => Some("foil"),
                    Some('·' | '•') => Some("non-foil"),
                    _ => None,
                };
                if let Some(f) = foil {
                    return Some((low.to_ascii_uppercase(), f.to_string()));
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StripRead {
    /// Collector number with leading zeros stripped (`"0172"` -> `"172"`), or `""`.
    pub collector_number: String,
    /// Lowercase set code (prefixed with `'t'` when collector line starts with token `'T'`), or `""`.
    pub set_code: String,
    /// Foil symbol read on the set line: `"foil"`, `"non-foil"`, or `"unknown"`.
    pub symbol: String,
    /// Bounding quad of the set line in strip pixels (for `foil_marker::set_line_crop`).
    pub set_line_box: Option<[[f32; 2]; 4]>,
}

/// Faithful port of `card_ocr.parse_strip` + `foil_marker.set_line` + `foil_marker.symbol_read`
/// from the OCR lines of `foil_marker::strip_of(card_rgb)` (no vertical position filter needed).
pub fn parse_strip_lines(lines: &[OcrLine]) -> StripRead {
    parse_strip_lines_with_sets(lines, None)
}

/// Like [`parse_strip_lines`], with known Scryfall set codes for OCR set-code repair and
/// foil-star (`mshw` / `fraw`) disambiguation.
pub fn parse_strip_lines_with_sets(lines: &[OcrLine], known_sets: Option<&HashSet<String>>) -> StripRead {
    if lines.is_empty() {
        return StripRead {
            symbol: "unknown".into(),
            ..Default::default()
        };
    }
    let mut sorted: Vec<&OcrLine> = lines.iter().collect();
    sorted.sort_by(|a, b| {
        a.bbox[0][1]
            .partial_cmp(&b.bbox[0][1])
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut number = String::new();
    let mut set_code = String::new();
    let mut symbol = "unknown".to_string();
    let mut set_line_box = None;
    let mut is_token = false;

    for l in sorted {
        if number.is_empty() {
            if let Some((num, tok)) = parse_collector_number(&l.text) {
                number = num;
                is_token = tok;
                continue;
            }
        }
        if set_code.is_empty() {
            if let Some((sc, foil)) = parse_set_and_foil_with_sets(&l.text, known_sets) {
                set_code = sc.to_ascii_lowercase();
                symbol = foil;
                set_line_box = Some(l.bbox);
            }
        }
    }

    if is_token && !set_code.is_empty() {
        set_code = format!("t{set_code}");
    }
    let plain_num = if number.is_empty() {
        String::new()
    } else {
        let stripped = number.trim_start_matches('0');
        if stripped.is_empty() {
            "0".to_string()
        } else {
            stripped.to_string()
        }
    };

    StripRead {
        collector_number: plain_num,
        set_code,
        symbol,
        set_line_box,
    }
}

/// Merge horizontally adjacent OCR boxes on the same title baseline (e.g. a long card name split
/// into two boxes by PP-OCR), returning merged candidate lines sorted top-to-bottom.
pub fn merge_title_lines(lines: &[&OcrLine]) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    struct BoxInfo<'a> {
        text: &'a str,
        x0: f32,
        x1: f32,
        y_mid: f32,
        h: f32,
    }
    let mut items: Vec<BoxInfo<'_>> = lines
        .iter()
        .map(|l| {
            let x0 = l.bbox[0][0].min(l.bbox[3][0]);
            let x1 = l.bbox[1][0].max(l.bbox[2][0]);
            let y0 = l.bbox[0][1].min(l.bbox[1][1]);
            let y1 = l.bbox[2][1].max(l.bbox[3][1]);
            BoxInfo {
                text: l.text.trim(),
                x0,
                x1,
                y_mid: 0.5 * (y0 + y1),
                h: (y1 - y0).max(8.0),
            }
        })
        .filter(|b| !b.text.is_empty())
        .collect();
    items.sort_by(|a, b| a.y_mid.total_cmp(&b.y_mid).then_with(|| a.x0.total_cmp(&b.x0)));

    let mut rows: Vec<Vec<BoxInfo<'_>>> = Vec::new();
    for item in items {
        if let Some(row) = rows.iter_mut().find(|r| {
            let ry = r[0].y_mid;
            let rh = r[0].h.max(item.h);
            (item.y_mid - ry).abs() <= rh * 0.55
        }) {
            row.push(item);
        } else {
            rows.push(vec![item]);
        }
    }

    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        row.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let mut merged = String::new();
        let mut prev_x1 = None::<f32>;
        for b in row {
            if let Some(px1) = prev_x1 {
                // Skip far-right mana cost symbols detached from the title
                if b.x0 - px1 > b.h * 3.0 && b.text.len() <= 3 && !b.text.chars().all(|c| c.is_ascii_alphabetic()) {
                    continue;
                }
                merged.push(' ');
            }
            merged.push_str(b.text);
            prev_x1 = Some(b.x1);
        }
        let trimmed = merged.trim().to_string();
        if trimmed.len() >= 2 && trimmed.chars().any(|c| c.is_alphabetic()) {
            out.push(trimmed);
        }
    }
    out
}

/// Extract candidate card names from the dedicated top title-bar strip (`foil_marker::title_strip_of`).
pub fn parse_title_strip(lines: &[OcrLine], width: f32) -> Vec<String> {
    let refs: Vec<&OcrLine> = lines
        .iter()
        .filter(|l| {
            let left_x = l.bbox[0][0].min(l.bbox[3][0]) / width.max(1.0);
            left_x < 0.85
        })
        .collect();
    merge_title_lines(&refs)
}

/// Extract Magic card name, collector number, set code, and foil marker from PP-OCRv6 lines.
pub fn parse_magic(lines: &[OcrLine], width: f32, height: f32) -> Option<ParsedCardText> {
    parse_magic_with_sets(lines, width, height, None)
}

pub fn parse_magic_with_sets(
    lines: &[OcrLine],
    width: f32,
    height: f32,
    known_sets: Option<&HashSet<String>>,
) -> Option<ParsedCardText> {
    if lines.is_empty() || width <= 0.0 || height <= 0.0 {
        return None;
    }

    let top_lines: Vec<&OcrLine> = lines
        .iter()
        .filter(|l| {
            let top_y = l.bbox[0][1].min(l.bbox[1][1]) / height;
            let left_x = l.bbox[0][0].min(l.bbox[3][0]) / width;
            top_y < 0.22 && left_x < 0.72
        })
        .collect();

    let name = merge_title_lines(&top_lines)
        .into_iter()
        .next()
        .unwrap_or_default();

    let mut bottom_lines: Vec<&OcrLine> = lines
        .iter()
        .filter(|l| {
            let top_y = l.bbox[0][1].min(l.bbox[1][1]) / height;
            let left_x = l.bbox[0][0].min(l.bbox[3][0]) / width;
            top_y > 0.78 && left_x < 0.65
        })
        .collect();
    bottom_lines.sort_by(|a, b| a.bbox[0][1].partial_cmp(&b.bbox[0][1]).unwrap_or(std::cmp::Ordering::Equal));

    let mut collector_number = String::new();
    let mut set_code = String::new();
    let mut foil = "unknown".to_string();
    let mut is_token = false;

    for l in bottom_lines {
        if collector_number.is_empty() {
            if let Some((num, tok)) = parse_collector_number(&l.text) {
                collector_number = num;
                is_token = tok;
                continue;
            }
        }
        if set_code.is_empty() {
            if let Some((sc, f)) = parse_set_and_foil_with_sets(&l.text, known_sets) {
                set_code = sc;
                foil = f;
            }
        }
    }

    if name.is_empty() && (set_code.is_empty() || collector_number.is_empty()) {
        return None;
    }

    Some(ParsedCardText {
        name,
        collector_number,
        set_code,
        foil,
        is_token,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The set line's marker (legacy `card_ocr.py` STARS / DOTS): a dash is a blurred dot
    /// (166 of 538 saved captures of one camera read one, all but one regular).
    #[test]
    fn the_foil_marker_and_a_dash_read_as_a_dot() {
        let finish = |t: &str| parse_set_and_foil(t).map(|(set, f)| format!("{set} {f}"));
        assert_eq!(finish("LTR ★ EN").as_deref(), Some("LTR foil"));
        assert_eq!(finish("LTR * EN").as_deref(), Some("LTR foil"));
        assert_eq!(finish("LTR • EN").as_deref(), Some("LTR non-foil"));
        assert_eq!(finish("LTR - EN").as_deref(), Some("LTR non-foil"));
        assert_eq!(finish("LTR · EN").as_deref(), Some("LTR non-foil"));
        assert_eq!(finish("LTR EN").as_deref(), Some("LTR unknown"), "no marker read: not decided");
        assert_eq!(finish("LTR ~ EN").as_deref(), Some("LTR unknown"), "no other character counts");
    }

    #[test]
    fn parses_standard_magic_ocr_lines() {
        let lines = vec![
            OcrLine {
                text: "Gandalf's Sanction".into(),
                confidence: 0.99,
                bbox: [[80.0, 68.0], [440.0, 64.0], [440.0, 111.0], [80.0, 115.0]],
            },
            OcrLine {
                text: "U 0208".into(),
                confidence: 0.95,
                bbox: [[82.0, 1039.0], [166.0, 1036.0], [167.0, 1061.0], [83.0, 1064.0]],
            },
            OcrLine {
                text: "LTR•EN TATIANA VERYAYSKAYA".into(),
                confidence: 0.95,
                bbox: [[82.0, 1059.0], [388.0, 1057.0], [388.0, 1081.0], [82.0, 1083.0]],
            },
        ];
        let p = parse_magic(&lines, 800.0, 1120.0).unwrap();
        assert_eq!(p.name, "Gandalf's Sanction");
        assert_eq!(p.collector_number, "0208");
        assert_eq!(p.set_code, "LTR");
        assert_eq!(p.foil, "non-foil");
        assert!(!p.is_token);
    }

    #[test]
    fn parses_foil_star_and_token_prefix() {
        let lines = vec![
            OcrLine {
                text: "Treasure".into(),
                confidence: 0.98,
                bbox: [[80.0, 60.0], [300.0, 60.0], [300.0, 100.0], [80.0, 100.0]],
            },
            OcrLine {
                text: "T 0012".into(),
                confidence: 0.96,
                bbox: [[80.0, 1020.0], [170.0, 1020.0], [170.0, 1045.0], [80.0, 1045.0]],
            },
            OcrLine {
                text: "FRA★EN ARTIST".into(),
                confidence: 0.96,
                bbox: [[80.0, 1050.0], [320.0, 1050.0], [320.0, 1075.0], [80.0, 1075.0]],
            },
        ];
        let p = parse_magic(&lines, 800.0, 1120.0).unwrap();
        assert_eq!(p.name, "Treasure");
        assert_eq!(p.collector_number, "0012");
        assert_eq!(p.set_code, "FRA");
        assert_eq!(p.foil, "foil");
        assert!(p.is_token);
    }

    #[test]
    fn repairs_foil_star_w_and_set_code_lookalikes_and_merges_split_title() {
        let known: HashSet<String> = ["msh", "fra", "sld", "ltr", "hob"]
            .into_iter()
            .map(str::to_string)
            .collect();

        // Foil star ★ read as 'w' between 3-letter set code and EN
        let lines = vec![
            OcrLine { text: "0082".into(), confidence: 0.9, bbox: [[10.0, 10.0], [60.0, 10.0], [60.0, 30.0], [10.0, 30.0]] },
            OcrLine { text: "MSHwEN ARTIST".into(), confidence: 0.9, bbox: [[10.0, 40.0], [180.0, 40.0], [180.0, 60.0], [10.0, 60.0]] },
        ];
        let s = parse_strip_lines_with_sets(&lines, Some(&known));
        assert_eq!(s.set_code, "msh");
        assert_eq!(s.collector_number, "82");
        assert_eq!(s.symbol, "foil");

        // 1-char set misread ("SLO" -> "SLD")
        let lines = vec![
            OcrLine { text: "R 2204".into(), confidence: 0.9, bbox: [[10.0, 10.0], [70.0, 10.0], [70.0, 30.0], [10.0, 30.0]] },
            OcrLine { text: "SLO★EN".into(), confidence: 0.9, bbox: [[10.0, 40.0], [120.0, 40.0], [120.0, 60.0], [10.0, 60.0]] },
        ];
        let s = parse_strip_lines_with_sets(&lines, Some(&known));
        assert_eq!(s.set_code, "sld");
        assert_eq!(s.collector_number, "2204");
        assert_eq!(s.symbol, "foil");

        // Split title merged on same baseline + 3-digit collector number without rarity prefix
        let full = vec![
            OcrLine { text: "Urza,".into(), confidence: 0.95, bbox: [[60.0, 60.0], [150.0, 60.0], [150.0, 95.0], [60.0, 95.0]] },
            OcrLine { text: "Lord High Artificer".into(), confidence: 0.95, bbox: [[160.0, 62.0], [450.0, 62.0], [450.0, 96.0], [160.0, 96.0]] },
            OcrLine { text: "042".into(), confidence: 0.9, bbox: [[60.0, 980.0], [120.0, 980.0], [120.0, 1005.0], [60.0, 1005.0]] },
            OcrLine { text: "LTR•EN".into(), confidence: 0.9, bbox: [[60.0, 1010.0], [180.0, 1010.0], [180.0, 1035.0], [60.0, 1035.0]] },
        ];
        let p = parse_magic_with_sets(&full, 800.0, 1120.0, Some(&known)).unwrap();
        assert_eq!(p.name, "Urza, Lord High Artificer");
        assert_eq!(p.collector_number, "042");
        assert_eq!(p.set_code, "LTR");
    }
}
