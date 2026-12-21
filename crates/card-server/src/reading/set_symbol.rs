//! Pre-modern set-symbol ("collection shield") tiebreaker and border classifier.
//! Faithful 1:1 Rust port of `src/card_scanner/core/set_symbol.py`.

use card_cv::img::{resize_area_rgb, ImgRgb};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

pub const DESCRIPTOR: &str = "shield_gray_v1";
pub const MANIFEST_NAME: &str = "shields_manifest.json";
pub const PATCH_W: usize = 32;
pub const PATCH_H: usize = 24;
pub const PATCH_BYTES: usize = PATCH_W * PATCH_H; // 768
const REF_W: usize = 488;
const REF_H: usize = 680;
const SEARCH_PAD_Y: f64 = 0.030;
const SEARCH_PAD_X: f64 = 0.035;
const GRAY_WEIGHT: f32 = 0.30;
const EDGE_WEIGHT: f32 = 0.70;

pub const NO_SYMBOL_SETS: &[&str] = &[
    "lea", "leb", "2ed", "3ed", "4ed", "5ed", "ced", "cei", "fbb", "4bb", "sum", "itp", "rqs",
    "s00", "30a",
];

/// Extract the canonical 32x24 grayscale set-symbol ("shield") patch for a pre-modern card
/// (`frame` in `1993`, `1997`, `2003`) matching `set_symbol.extract_shield`.
pub fn extract_shield_patch(rgb: &ImgRgb, frame: &str) -> Option<Vec<u8>> {
    let box_f = shield_box(frame)?;
    let norm = if rgb.w == REF_W && rgb.h == REF_H {
        rgb.clone()
    } else {
        resize_area_rgb(rgb, REF_W, REF_H)
    };
    let crop = crop_rgb(&norm, box_f)?;
    let gray = rgb_to_gray(&crop);
    Some(resize_area_gray(&gray, crop.w, crop.h, PATCH_W, PATCH_H))
}

fn shield_box(frame: &str) -> Option<(f64, f64, f64, f64)> {
    match frame {
        "1993" | "1997" => Some((0.548, 0.602, 0.822, 0.908)),
        "2003" => Some((0.562, 0.624, 0.822, 0.935)),
        _ => None,
    }
}

fn rgb_to_gray(rgb: &ImgRgb) -> Vec<u8> {
    rgb.data
        .chunks_exact(3)
        .map(|p| {
            // OpenCV RGB2GRAY coefficients: 0.299 R + 0.587 G + 0.114 B
            (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round().clamp(0.0, 255.0)
                as u8
        })
        .collect()
}

fn crop_rgb(rgb: &ImgRgb, box_f: (f64, f64, f64, f64)) -> Option<ImgRgb> {
    let h = rgb.h;
    let w = rgb.w;
    let y0 = ((h as f64 * box_f.0) as isize).max(0) as usize;
    let y1 = ((h as f64 * box_f.1) as isize).min(h as isize).max(0) as usize;
    let x0 = ((w as f64 * box_f.2) as isize).max(0) as usize;
    let x1 = ((w as f64 * box_f.3) as isize).min(w as isize).max(0) as usize;
    if y1 <= y0 || x1 <= x0 {
        return None;
    }
    let cw = x1 - x0;
    let ch = y1 - y0;
    let mut data = vec![0u8; cw * ch * 3];
    for y in 0..ch {
        let src = ((y0 + y) * w + x0) * 3;
        let dst = y * cw * 3;
        data[dst..dst + cw * 3].copy_from_slice(&rgb.data[src..src + cw * 3]);
    }
    Some(ImgRgb::from_raw(cw, ch, data))
}

fn resize_area_gray(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    // Reuse area resizer via RGB wrapper (tiny 32x24 patches, negligible cost)
    let mut rgb = Vec::with_capacity(sw * sh * 3);
    for &g in src {
        rgb.push(g);
        rgb.push(g);
        rgb.push(g);
    }
    let resized = resize_area_rgb(&ImgRgb::from_raw(sw, sh, rgb), dw, dh);
    resized.data.chunks_exact(3).map(|p| p[0]).collect()
}

#[inline]
fn at_reflect(buf: &[f32], w: usize, h: usize, x: isize, y: isize) -> f32 {
    let cx = x.clamp(0, (w as isize) - 1) as usize;
    let cy = y.clamp(0, (h as isize) - 1) as usize;
    buf[cy * w + cx]
}

/// 3x3 Gaussian blur (sigma ~0.8, OpenCV kernel [1,2,1]/4) + 3x3 Sobel gradient magnitude.
fn gray_and_edge(gray_u8: &[u8], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let gray: Vec<f32> = gray_u8.iter().map(|&v| v as f32).collect();
    let mut smooth = vec![0.0f32; w * h];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let v = at_reflect(&gray, w, h, x - 1, y - 1)
                + 2.0 * at_reflect(&gray, w, h, x, y - 1)
                + at_reflect(&gray, w, h, x + 1, y - 1)
                + 2.0 * at_reflect(&gray, w, h, x - 1, y)
                + 4.0 * at_reflect(&gray, w, h, x, y)
                + 2.0 * at_reflect(&gray, w, h, x + 1, y)
                + at_reflect(&gray, w, h, x - 1, y + 1)
                + 2.0 * at_reflect(&gray, w, h, x, y + 1)
                + at_reflect(&gray, w, h, x + 1, y + 1);
            smooth[(y as usize) * w + (x as usize)] = v * (1.0 / 16.0);
        }
    }
    let mut edge = vec![0.0f32; w * h];
    for y in 0..h as isize {
        for x in 0..w as isize {
            let tl = at_reflect(&smooth, w, h, x - 1, y - 1);
            let tc = at_reflect(&smooth, w, h, x, y - 1);
            let tr = at_reflect(&smooth, w, h, x + 1, y - 1);
            let ml = at_reflect(&smooth, w, h, x - 1, y);
            let mr = at_reflect(&smooth, w, h, x + 1, y);
            let bl = at_reflect(&smooth, w, h, x - 1, y + 1);
            let bc = at_reflect(&smooth, w, h, x, y + 1);
            let br = at_reflect(&smooth, w, h, x + 1, y + 1);
            let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
            let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
            edge[(y as usize) * w + (x as usize)] = (gx * gx + gy * gy).sqrt();
        }
    }
    (gray, edge)
}

fn std_dev(a: &[f32]) -> f32 {
    if a.is_empty() {
        return 0.0;
    }
    let n = a.len() as f32;
    let mean = a.iter().sum::<f32>() / n;
    let var = a.iter().map(|&x| (x - mean) * (x - mean)).sum::<f32>() / n;
    var.sqrt()
}

/// Exact `cv2.TM_CCOEFF_NORMED` evaluated jointly on gray + edge planes at each `(ox, oy)`.
fn match_ge(
    w_gray: &[f32],
    w_edge: &[f32],
    ww: usize,
    wh: usize,
    t_gray: &[f32],
    t_edge: &[f32],
    tw: usize,
    th: usize,
) -> f64 {
    if ww < tw || wh < th || tw == 0 || th == 0 {
        return 0.0;
    }
    if std_dev(t_gray) < 1e-4 || std_dev(t_edge) < 1e-4 || std_dev(w_gray) < 1e-4 || std_dev(w_edge) < 1e-4 {
        return 0.0;
    }
    let tn = (tw * th) as f32;
    let tg_mean = t_gray.iter().sum::<f32>() / tn;
    let te_mean = t_edge.iter().sum::<f32>() / tn;
    let tg_zero: Vec<f32> = t_gray.iter().map(|&v| v - tg_mean).collect();
    let te_zero: Vec<f32> = t_edge.iter().map(|&v| v - te_mean).collect();
    let tg_norm = tg_zero.iter().map(|&v| v * v).sum::<f32>().sqrt();
    let te_norm = te_zero.iter().map(|&v| v * v).sum::<f32>().sqrt();
    if tg_norm < 1e-6 || te_norm < 1e-6 {
        return 0.0;
    }

    let mut best = f32::NEG_INFINITY;
    for oy in 0..=(wh - th) {
        for ox in 0..=(ww - tw) {
            let mut wg_sum = 0.0f32;
            let mut we_sum = 0.0f32;
            for ty in 0..th {
                let row = (oy + ty) * ww + ox;
                for tx in 0..tw {
                    wg_sum += w_gray[row + tx];
                    we_sum += w_edge[row + tx];
                }
            }
            let wg_mean = wg_sum / tn;
            let we_mean = we_sum / tn;
            let mut g_dot = 0.0f32;
            let mut g_sq = 0.0f32;
            let mut e_dot = 0.0f32;
            let mut e_sq = 0.0f32;
            for ty in 0..th {
                let wrow = (oy + ty) * ww + ox;
                let trow = ty * tw;
                for tx in 0..tw {
                    let dg = w_gray[wrow + tx] - wg_mean;
                    let de = w_edge[wrow + tx] - we_mean;
                    g_dot += dg * tg_zero[trow + tx];
                    g_sq += dg * dg;
                    e_dot += de * te_zero[trow + tx];
                    e_sq += de * de;
                }
            }
            let rg = if g_sq > 1e-10 { g_dot / (g_sq.sqrt() * tg_norm) } else { 0.0 };
            let re = if e_sq > 1e-10 { e_dot / (e_sq.sqrt() * te_norm) } else { 0.0 };
            let comb = GRAY_WEIGHT * rg + EDGE_WEIGHT * re;
            if comb.is_finite() && comb > best {
                best = comb;
            }
        }
    }
    if best.is_finite() { best as f64 } else { 0.0 }
}

fn pad_replicate(buf: &[f32], w: usize, h: usize, pad: usize) -> (Vec<f32>, usize, usize) {
    let nw = w + 2 * pad;
    let nh = h + 2 * pad;
    let mut out = vec![0.0f32; nw * nh];
    for y in 0..nh {
        let sy = y.saturating_sub(pad).min(h - 1);
        for x in 0..nw {
            let sx = x.saturating_sub(pad).min(w - 1);
            out[y * nw + x] = buf[sy * w + sx];
        }
    }
    (out, nw, nh)
}

/// Reference-to-reference shield similarity (trims 4px border, +-2px shift tolerance).
pub fn template_pair_similarity(patch_a: &[u8], patch_b: &[u8]) -> f64 {
    if patch_a.len() != PATCH_BYTES || patch_b.len() != PATCH_BYTES {
        return 1.0;
    }
    let trim = 4usize;
    let tw = PATCH_W - 2 * trim;
    let th = PATCH_H - 2 * trim;
    let mut a_sub = Vec::with_capacity(tw * th);
    let mut b_sub = Vec::with_capacity(tw * th);
    for y in trim..(PATCH_H - trim) {
        let off = y * PATCH_W;
        a_sub.extend_from_slice(&patch_a[off + trim..off + PATCH_W - trim]);
        b_sub.extend_from_slice(&patch_b[off + trim..off + PATCH_W - trim]);
    }
    let (ag, ae) = gray_and_edge(&a_sub, tw, th);
    let (bg, be) = gray_and_edge(&b_sub, tw, th);
    let (ag_p, pw, ph) = pad_replicate(&ag, tw, th, 2);
    let (ae_p, _, _) = pad_replicate(&ae, tw, th, 2);
    match_ge(&ag_p, &ae_p, pw, ph, &bg, &be, tw, th)
}

/// Outer border color classification: `"white"`, `"black"`, `"gold"`, or `"unknown"`.
pub fn classify_border(rgb: &ImgRgb) -> &'static str {
    if rgb.w < 32 || rgb.h < 32 {
        return "unknown";
    }
    let norm = if rgb.w == REF_W && rgb.h == REF_H {
        rgb.clone()
    } else {
        resize_area_rgb(rgb, REF_W, REF_H)
    };
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    for box_f in [
        (0.012, 0.026, 0.15, 0.85),
        (0.15, 0.85, 0.014, 0.030),
        (0.15, 0.85, 0.970, 0.986),
    ] {
        if let Some(strip) = crop_rgb(&norm, box_f) {
            for px in strip.data.chunks_exact(3) {
                rs.push(px[0]);
                gs.push(px[1]);
                bs.push(px[2]);
            }
        }
    }
    if rs.is_empty() {
        return "unknown";
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let r = rs[rs.len() / 2] as f64;
    let g = gs[gs.len() / 2] as f64;
    let b = bs[bs.len() / 2] as f64;
    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    let peak = r.max(g).max(b);
    let sat = (peak - r.min(g).min(b)) / peak.max(1.0);

    let p95 = if let Some(inner) = crop_rgb(&norm, (0.10, 0.90, 0.10, 0.90)) {
        let mut gray = rgb_to_gray(&inner);
        gray.sort_unstable();
        let idx = ((gray.len() - 1) as f64 * 0.95).round() as usize;
        gray[idx] as f64
    } else {
        200.0
    };
    let rel_lum = lum / p95.max(40.0);
    if rel_lum >= 0.78 && sat < 0.22 {
        return "white";
    }
    if rel_lum <= 0.32 && sat < 0.35 {
        return "black";
    }
    if (0.35..=0.85).contains(&rel_lum) && r > g && g > b && (r - b) > 30.0 && sat >= 0.28 {
        return "gold";
    }
    "unknown"
}

/// Extract full-width bottom 14% strip for pre-modern `N/NNN` OCR, enlarged when height < 1000 px.
pub fn bottom_strip_of(card_rgb: &ImgRgb) -> Option<ImgRgb> {
    let strip = crop_rgb(card_rgb, (0.86, 1.0, 0.0, 1.0))?;
    let scale = (1000.0 / card_rgb.h as f64).max(1.0);
    if scale <= 1.001 {
        Some(strip)
    } else {
        let dw = ((strip.w as f64 * scale).round() as usize).max(1);
        let dh = ((strip.h as f64 * scale).round() as usize).max(1);
        Some(card_cv::img::resize_bilinear_rgb(&strip, dw, dh))
    }
}

fn is_digit_lookalike(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'O' | b'o' | b'D' | b'I' | b'l' | b'S' | b'B' | b'Z')
}

fn fix_digit_lookalikes(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'O' | 'o' | 'D' => '0',
            'I' | 'l' => '1',
            'S' => '5',
            'B' => '8',
            'Z' => '2',
            other => other,
        })
        .collect()
}

/// Extract pre-modern `N/NNN` collector number from OCR lines of the bottom strip.
pub fn parse_premodern_bottom_number(lines: &[card_ocr::OcrLine]) -> String {
    for l in lines {
        let t = l.text.trim();
        let bytes = t.as_bytes();
        for i in 0..bytes.len() {
            if bytes[i] == b'/' {
                let mut l_start = i;
                while l_start > 0 && bytes[l_start - 1].is_ascii_whitespace() {
                    l_start -= 1;
                }
                let l_end = l_start;
                while l_start > 0 && is_digit_lookalike(bytes[l_start - 1]) {
                    l_start -= 1;
                }
                let mut r_start = i + 1;
                while r_start < bytes.len() && bytes[r_start].is_ascii_whitespace() {
                    r_start += 1;
                }
                let mut r_end = r_start;
                while r_end < bytes.len() && is_digit_lookalike(bytes[r_end]) {
                    r_end += 1;
                }
                let l_len = l_end - l_start;
                let r_len = r_end - r_start;
                if (1..=3).contains(&l_len) && (2..=4).contains(&r_len) {
                    let left_str = &t[l_start..l_end];
                    let right_str = &t[r_start..r_end];
                    let left_ok = (l_start == 0 || !bytes[l_start - 1].is_ascii_alphanumeric())
                        && left_str.chars().any(|c| c.is_ascii_digit());
                    let right_ok = (r_end == bytes.len() || !bytes[r_end].is_ascii_alphanumeric())
                        && right_str.chars().filter(|c| c.is_ascii_digit()).count() >= 2;
                    if left_ok && right_ok {
                        return fix_digit_lookalikes(left_str);
                    }
                }
            }
        }
    }
    String::new()
}

/// Extract the latest copyright year (`1993..=2014`) from bottom-strip OCR lines (e.g. `©1993-2011` -> `2011`).
pub fn parse_copyright_year(lines: &[card_ocr::OcrLine]) -> Option<u16> {
    let mut best: Option<u16> = None;
    for l in lines {
        let s = l.text.as_bytes();
        if s.len() < 4 {
            continue;
        }
        for i in 0..=s.len() - 4 {
            let chunk = &s[i..i + 4];
            if !chunk.iter().all(|&b| is_digit_lookalike(b)) {
                continue;
            }
            if chunk.iter().filter(|b| b.is_ascii_digit()).count() < 3 {
                continue;
            }
            let left_ok = i == 0 || !s[i - 1].is_ascii_alphanumeric();
            let right_ok = i + 4 == s.len() || !s[i + 4].is_ascii_alphanumeric();
            if !left_ok || !right_ok {
                continue;
            }
            let fixed = fix_digit_lookalikes(&l.text[i..i + 4]);
            if let Ok(year) = fixed.parse::<u16>() {
                if (1993..=2014).contains(&year) {
                    best = Some(best.map_or(year, |b| b.max(year)));
                }
            }
        }
    }
    best
}

/// Upscaled crop of the set-symbol box for Core Set OCR (`M10`..`M14`, `8ED`/`9ED`/`10E`).
pub fn core_set_symbol_crop(card_rgb: &ImgRgb, frame: &str) -> Option<ImgRgb> {
    let (y0, y1, x0, x1) = shield_box(frame)?;
    let pad_y = 0.012;
    let pad_x = 0.015;
    let crop = crop_rgb(
        card_rgb,
        (
            (y0 - pad_y).max(0.0),
            (y1 + pad_y).min(1.0),
            (x0 - pad_x).max(0.0),
            (x1 + pad_x).min(1.0),
        ),
    )?;
    let target_h = 96usize;
    if crop.h >= target_h {
        Some(crop)
    } else {
        let scale = target_h as f64 / crop.h.max(1) as f64;
        let dw = ((crop.w as f64 * scale).round() as usize).max(1);
        Some(card_cv::img::resize_bilinear_rgb(&crop, dw, target_h))
    }
}

/// Parse a Core Set code (`m10`..`m14`, `10e`, `9ed`, `8ed`) from set-symbol OCR lines.
pub fn parse_core_set_code(lines: &[card_ocr::OcrLine]) -> Option<String> {
    const CORE_SETS: &[&str] = &["m10", "m11", "m12", "m13", "m14", "10e", "9ed", "8ed"];
    for l in lines {
        let cleaned: String = l
            .text
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if cleaned.len() < 3 || cleaned.len() > 4 {
            continue;
        }
        // Normalize common OCR lookalikes for M10-M14 (e.g. "mi2" -> "m12", "m1o" -> "m10")
        let mut chars: Vec<char> = cleaned.chars().collect();
        if chars.len() == 3 {
            if chars[0] == 'm' {
                chars[1] = match chars[1] {
                    'i' | 'l' => '1',
                    other => other,
                };
                chars[2] = match chars[2] {
                    'o' | 'd' => '0',
                    'i' | 'l' => '1',
                    'z' => '2',
                    's' => '5',
                    other => other,
                };
            } else if chars[2] == 'e' && chars[0..2] == ['i', 'o'] {
                chars[0] = '1';
                chars[1] = '0';
            }
            let cand: String = chars.into_iter().collect();
            if CORE_SETS.contains(&cand.as_str()) {
                return Some(cand);
            }
        }
    }
    None
}

/// Detect the small white Planeswalker fork symbol in the bottom-left corner of The List (`plst`)
/// reprints on black-bordered cards.
///
/// - For pre-2015 frames (`1993`/`1997`/`2003`), non-List cards have only flat black border in
///   `x: 0.022..0.090, y: 0.925..0.978`, whereas List reprints print a bright white icon there.
/// - For `2015` frames, `set_line_left_frac` (the left x-fraction of the OCR'd set line in card
///   coordinates) shifts right past `0.088` on List cards and has the bright white icon right to
///   its left.
///
/// Returns `Some(true)` if the List symbol is clearly present, `Some(false)` if clearly absent,
/// or `None` if lighting/border makes it ambiguous.
pub fn has_list_planeswalker_symbol(
    card_rgb: &ImgRgb,
    frame: &str,
    set_line_left_frac: Option<f64>,
) -> Option<bool> {
    if card_rgb.w < 64 || card_rgb.h < 64 {
        return None;
    }
    let norm = if card_rgb.w == REF_W && card_rgb.h == REF_H {
        card_rgb.clone()
    } else {
        resize_area_rgb(card_rgb, REF_W, REF_H)
    };
    // Measure clean outer left border luminance away from bottom-left icon & frame
    let border_strip = crop_rgb(&norm, (0.45, 0.75, 0.008, 0.026))?;
    let mut blums: Vec<u8> = rgb_to_gray(&border_strip);
    if blums.is_empty() {
        return None;
    }
    blums.sort_unstable();
    let border_med = blums[blums.len() / 2] as f64;
    if border_med > 95.0 {
        // White/silver/gold border: contrast check does not apply cleanly
        return None;
    }

    let check_box = |box_f: (f64, f64, f64, f64)| -> Option<(f64, f64)> {
        let patch = crop_rgb(&norm, box_f)?;
        let n = (patch.w * patch.h).max(1) as f64;
        let mut bright = 0usize;
        let mut lums = Vec::with_capacity(patch.w * patch.h);
        for px in patch.data.chunks_exact(3) {
            let r = px[0] as f64;
            let g = px[1] as f64;
            let b = px[2] as f64;
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            let peak = r.max(g).max(b);
            let sat = (peak - r.min(g).min(b)) / peak.max(1.0);
            lums.push(lum);
            if lum > border_med + 50.0 && lum > 105.0 && sat < 0.35 {
                bright += 1;
            }
        }
        lums.sort_by(|a, b| a.total_cmp(b));
        let p99 = lums[((lums.len() - 1) as f64 * 0.99).round() as usize];
        Some((bright as f64 / n, p99))
    };

    if frame == "2015" {
        let left = set_line_left_frac?;
        if left > 0.088 {
            let x0 = (left - 0.058).max(0.020);
            let x1 = (left - 0.004).max(x0 + 0.015);
            let (frac, _p99) = check_box((0.910, 0.972, x0, x1))?;
            if frac >= 0.012 {
                return Some(true);
            }
            return None;
        }
        if left <= 0.080 {
            let x1 = (left - 0.004).max(0.025);
            let (frac, p99) = check_box((0.915, 0.975, 0.018, x1))?;
            if frac < 0.003 && p99 < border_med + 45.0 {
                return Some(false);
            }
        }
        None
    } else {
        let (frac, p99) = check_box((0.925, 0.978, 0.022, 0.090))?;
        if frac >= 0.012 {
            Some(true)
        } else if frac < 0.002 && p99 < border_med + 45.0 {
            Some(false)
        } else {
            None
        }
    }
}

#[derive(Debug, Deserialize)]
struct ShieldsManifest {
    descriptor: String,
    width: usize,
    height: usize,
    count: usize,
    ids: String,
    patches: String,
    ids_sha256: String,
    patches_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

pub struct ShieldScoreResult {
    pub shields: HashMap<String, f64>,
    pub shield_pair_max: Option<f64>,
    pub no_symbol_in_pool: bool,
}

/// In-memory `shield_gray_v1` set-symbol reference patch index (~27 MB for 35k pre-modern printings).
pub struct ShieldIndex {
    row_by_id: HashMap<String, usize>,
    patches: Vec<u8>,
}

impl ShieldIndex {
    pub fn len(&self) -> usize {
        self.row_by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.row_by_id.is_empty()
    }

    pub fn load(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join(MANIFEST_NAME)).ok()?;
        let m: ShieldsManifest = serde_json::from_str(&text).ok()?;
        if m.descriptor != DESCRIPTOR || m.width != PATCH_W || m.height != PATCH_H {
            return None;
        }
        if Path::new(&m.ids).file_name()?.to_str()? != m.ids
            || Path::new(&m.patches).file_name()?.to_str()? != m.patches
        {
            return None;
        }
        let ids_bytes = std::fs::read(dir.join(&m.ids)).ok()?;
        let patches = std::fs::read(dir.join(&m.patches)).ok()?;
        if sha256_hex(&ids_bytes) != m.ids_sha256 || sha256_hex(&patches) != m.patches_sha256 {
            tracing::warn!("Shield index checksum mismatch in {}", dir.display());
            return None;
        }
        let ids: Vec<String> = String::from_utf8_lossy(&ids_bytes)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if ids.len() != m.count || patches.len() != ids.len() * PATCH_BYTES {
            return None;
        }
        let mut row_by_id = HashMap::with_capacity(ids.len());
        for (i, id) in ids.into_iter().enumerate() {
            row_by_id.insert(id, i);
        }
        tracing::info!("Loaded pre-modern shield index ({} printings)", row_by_id.len());
        Some(Self { row_by_id, patches })
    }

    pub fn patch_for(&self, id: &str) -> Option<&[u8]> {
        let &row = self.row_by_id.get(id)?;
        let off = row * PATCH_BYTES;
        Some(&self.patches[off..off + PATCH_BYTES])
    }

    pub fn contains(&self, id: &str) -> bool {
        self.row_by_id.contains_key(id)
    }

    /// Export raw 32x24 grayscale patches paired with printing IDs (for incremental rebuilds).
    pub fn export_entries(&self) -> Vec<(String, Vec<u8>)> {
        let mut out = vec![(String::new(), Vec::new()); self.row_by_id.len()];
        for (id, &row) in &self.row_by_id {
            let off = row * PATCH_BYTES;
            out[row] = (id.clone(), self.patches[off..off + PATCH_BYTES].to_vec());
        }
        out
    }

    pub fn score_candidates(
        &self,
        query_rgb: &ImgRgb,
        candidates: &[crate::reading::decide::PictureCandidate],
    ) -> ShieldScoreResult {
        let no_symbol = candidates
            .iter()
            .any(|c| NO_SYMBOL_SETS.contains(&c.set.to_ascii_lowercase().as_str()));
        if no_symbol || candidates.len() < 2 {
            return ShieldScoreResult {
                shields: HashMap::new(),
                shield_pair_max: None,
                no_symbol_in_pool: no_symbol,
            };
        }
        let frame = candidates[0].frame.as_str();
        let Some(box_f) = shield_box(frame) else {
            return ShieldScoreResult {
                shields: HashMap::new(),
                shield_pair_max: None,
                no_symbol_in_pool: false,
            };
        };
        if candidates.iter().any(|c| c.frame != frame) {
            return ShieldScoreResult {
                shields: HashMap::new(),
                shield_pair_max: None,
                no_symbol_in_pool: false,
            };
        }

        let mut patches: HashMap<&str, &[u8]> = HashMap::new();
        for c in candidates {
            let Some(p) = self.patch_for(&c.id) else {
                return ShieldScoreResult {
                    shields: HashMap::new(),
                    shield_pair_max: None,
                    no_symbol_in_pool: false,
                };
            };
            patches.insert(c.id.as_str(), p);
        }

        let norm = if query_rgb.w == REF_W && query_rgb.h == REF_H {
            query_rgb.clone()
        } else {
            resize_area_rgb(query_rgb, REF_W, REF_H)
        };
        let search_box = (
            box_f.0 - SEARCH_PAD_Y,
            box_f.1 + SEARCH_PAD_Y,
            box_f.2 - SEARCH_PAD_X,
            box_f.3 + SEARCH_PAD_X,
        );
        let Some(win_rgb) = crop_rgb(&norm, search_box) else {
            return ShieldScoreResult {
                shields: HashMap::new(),
                shield_pair_max: None,
                no_symbol_in_pool: false,
            };
        };
        let win_gray_u8 = rgb_to_gray(&win_rgb);
        let box_w = (box_f.3 - box_f.2) * REF_W as f64;
        let box_h = (box_f.1 - box_f.0) * REF_H as f64;
        let win_w = ((win_rgb.w as f64 * (PATCH_W as f64 / box_w)).round() as usize).max(PATCH_W + 2);
        let win_h = ((win_rgb.h as f64 * (PATCH_H as f64 / box_h)).round() as usize).max(PATCH_H + 2);
        let scaled = resize_area_gray(&win_gray_u8, win_rgb.w, win_rgb.h, win_w, win_h);
        let (w_gray, w_edge) = gray_and_edge(&scaled, win_w, win_h);

        let mut scores = HashMap::new();
        for c in candidates {
            let (t_gray, t_edge) = gray_and_edge(patches[c.id.as_str()], PATCH_W, PATCH_H);
            let s = match_ge(&w_gray, &w_edge, win_w, win_h, &t_gray, &t_edge, PATCH_W, PATCH_H);
            scores.insert(c.id.clone(), s);
        }

        let mut ranked: Vec<(&str, f64)> = scores.iter().map(|(k, &v)| (k.as_str(), v)).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        let best_id = ranked[0].0;
        let pair_max = ranked[1..]
            .iter()
            .map(|(other_id, _)| template_pair_similarity(patches[best_id], patches[*other_id]))
            .fold(f64::NEG_INFINITY, f64::max);

        ShieldScoreResult {
            shields: scores,
            shield_pair_max: pair_max.is_finite().then_some(pair_max),
            no_symbol_in_pool: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use card_ocr::OcrLine;

    fn line(text: &str) -> OcrLine {
        OcrLine { text: text.into(), confidence: 0.95, bbox: [[0.0; 2]; 4] }
    }

    #[test]
    fn parses_core_set_symbol_and_copyright_year_and_lookalike_number() {
        assert_eq!(parse_core_set_code(&[line("M12")]).as_deref(), Some("m12"));
        assert_eq!(parse_core_set_code(&[line("MI2")]).as_deref(), Some("m12"));
        assert_eq!(parse_core_set_code(&[line("M1O")]).as_deref(), Some("m10"));
        assert_eq!(parse_copyright_year(&[line("©1993-2011 Wizards of the Coast LLC 175/249")]), Some(2011));
        assert_eq!(parse_copyright_year(&[line("© 1995 Wizards of the Coast")]), Some(1995));
        assert_eq!(parse_premodern_bottom_number(&[line("175/249")]), "175");
        assert_eq!(parse_premodern_bottom_number(&[line("O42/28I")]), "042");
        assert_eq!(parse_premodern_bottom_number(&[line("12/60")]), "12");
    }
}
