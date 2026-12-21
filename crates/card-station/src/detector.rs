use crate::corner_net::CornerNet;
use card_cv::geom::{
    convex_hull, find_component_boundaries, min_area_rect, order_card_corners, polygon_area, Point,
};
use card_cv::img::{
    canny_edges, gaussian_blur_5x5, morph_close, resize_area_rgb,
    warp_perspective_linear_replicate, ImgRgb,
};

pub const CARD_ASPECT_RATIO: f32 = 88.0 / 63.0;
const WORK_SIZE: usize = 640;
/// The most a capture's full-resolution corner may move from the tracked one, of the card's diagonal
const CAPTURE_REFINE_MAX_SHIFT: f32 = 0.03;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Detection {
    pub bbox: (usize, usize, usize, usize),
    pub corners: [Point; 4],
    pub score: f32,
    /// True when the card extends outside the camera frame (e.g. half-dropped / hanging on tray wall).
    pub clipped: bool,
}

pub struct ObjectDetector {
    pub allow_landscape: bool,
    pub neural: Option<CornerNet>,
}

#[allow(dead_code)]
pub fn side_area(c: &[Point; 4]) -> f32 {
    c[0].dist(c[1]) * c[0].dist(c[3])
}

pub fn is_rectangular(c: &[Point; 4], side_tol: f32, angle_tol_deg: f32) -> bool {
    let top = c[0].dist(c[1]);
    let bot = c[3].dist(c[2]);
    let left = c[0].dist(c[3]);
    let right = c[1].dist(c[2]);
    if (top - bot).abs() > side_tol * top.max(bot) {
        return false;
    }
    if (left - right).abs() > side_tol * left.max(right) {
        return false;
    }
    let triples = [
        (c[0], c[3], c[1]),
        (c[1], c[0], c[2]),
        (c[2], c[1], c[3]),
        (c[3], c[2], c[0]),
    ];
    for (corner, before, after) in triples {
        let ux = before.x - corner.x;
        let uy = before.y - corner.y;
        let vx = after.x - corner.x;
        let vy = after.y - corner.y;
        let denom = ((ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt()) + 1e-9;
        let cos = ((ux * vx + uy * vy) / denom).clamp(-1.0, 1.0);
        let deg = cos.acos().to_degrees();
        if (deg - 90.0).abs() > angle_tol_deg {
            return false;
        }
    }
    true
}

fn is_whole_picture(c: &[Point; 4], w: usize, h: usize) -> bool {
    let margin = 3.0f32;
    let min_x = c.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
    let max_x = c.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
    let min_y = c.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    let max_y = c.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
    min_x <= margin && min_y <= margin && max_x >= w as f32 - 1.0 - margin && max_y >= h as f32 - 1.0 - margin
}

pub fn bbox_from_corners(c: &[Point; 4], w: usize, h: usize) -> (usize, usize, usize, usize) {
    let min_x = c.iter().map(|p| p.x).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
    let min_y = c.iter().map(|p| p.y).fold(f32::INFINITY, f32::min).floor().max(0.0) as usize;
    let max_x = (c.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max).ceil() as usize).min(w);
    let max_y = (c.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max).ceil() as usize).min(h);
    (min_x, min_y, max_x, max_y)
}

/// Perspective-corrected card warp (portrait 630x880 or sized to actual pixel density).
pub fn warp_card(rgb: &ImgRgb, corners: [Point; 4]) -> Option<ImgRgb> {
    let c = order_card_corners(corners);
    let w = c[0].dist(c[1]).max(c[3].dist(c[2])).round() as usize;
    let h = c[0].dist(c[3]).max(c[1].dist(c[2])).round() as usize;
    if w < 32 || h < 32 {
        return None;
    }
    let mut warped = warp_perspective_linear_replicate(rgb, c, w, h);
    if warped.w > warped.h {
        warped = warped.rotate_cw(90);
    }
    Some(warped)
}

impl ObjectDetector {
    pub fn new(allow_landscape: bool, neural: Option<CornerNet>) -> Self {
        Self {
            allow_landscape,
            neural,
        }
    }

    /// `outline_when_sure`: also the outline search (the network's fallback, about 13 ms a frame)
    /// when the network is sure there is no card. The live preview alone leaves it out: a
    /// scanning run and a capture always look both ways.
    pub fn detect_with(&self, rgb: &ImgRgb, previous: Option<[Point; 4]>, outline_when_sure: bool) -> Option<Detection> {
        if let Some(ref net) = self.neural {
            let found = net.find(rgb, previous);
            if !outline_when_sure && found.is_some_and(|(_, score)| score < crate::corner_net::STAGE1_SKIP_REFINE) {
                return None;
            }
            if let Some((corners, score)) = found {
                if let Some((ordered, clipped)) = self.plausible_neural_checked(corners, score, rgb) {
                    return Some(Detection {
                        bbox: bbox_from_corners(&ordered, rgb.w, rgb.h),
                        corners: ordered,
                        score,
                        clipped,
                    });
                }
            }
        }
        self.detect_outline(rgb)
    }

    /// The network's corners, ordered, when they are a card: sure enough (score 0.5), convex,
    /// near-rectangular under perspective (rejects 1-corner hallucinations), a card's shape
    /// (within 25%), upright unless landscape is allowed, and not the whole picture.
    /// Returns `(ordered, clipped)` where `clipped = true` if any corner extends more than 3%
    /// outside the frame (up to 20% — catches half-dropped cards hanging off the tray edge).
    fn plausible_neural_checked(&self, corners: [Point; 4], score: f32, rgb: &ImgRgb) -> Option<([Point; 4], bool)> {
        if score < 0.5 || corners.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return None;
        }
        let ordered = order_card_corners(corners);
        // Must be strictly convex (all 4 edge cross products same sign)
        let mut sign = 0.0f32;
        for i in 0..4 {
            let a = ordered[i];
            let b = ordered[(i + 1) % 4];
            let c = ordered[(i + 2) % 4];
            let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            if cross.abs() < 1e-3 {
                return None;
            }
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return None;
            }
        }
        let w = 0.5 * (ordered[0].dist(ordered[1]) + ordered[3].dist(ordered[2]));
        let h = 0.5 * (ordered[0].dist(ordered[3]) + ordered[1].dist(ordered[2]));
        if w.min(h) <= 16.0 {
            return None;
        }
        let ratio = w.max(h) / w.min(h);
        let landscape_ok = self.allow_landscape || h >= w;
        let max_pad_x = rgb.w as f32 * 0.20;
        let max_pad_y = rgb.h as f32 * 0.20;
        let near_frame = ordered.iter().all(|p| {
            p.x >= -max_pad_x
                && p.x <= rgb.w as f32 + max_pad_x
                && p.y >= -max_pad_y
                && p.y <= rgb.h as f32 + max_pad_y
        });
        if !(landscape_ok
            && near_frame
            && (ratio - CARD_ASPECT_RATIO).abs() / CARD_ASPECT_RATIO < 0.25
            && is_rectangular(&ordered, 0.25, 22.0)
            && !is_whole_picture(&ordered, rgb.w, rgb.h))
        {
            return None;
        }
        let tight_pad_x = rgb.w as f32 * 0.03;
        let tight_pad_y = rgb.h as f32 * 0.03;
        let fully_in_bounds = ordered.iter().all(|p| {
            p.x >= -tight_pad_x
                && p.x <= rgb.w as f32 + tight_pad_x
                && p.y >= -tight_pad_y
                && p.y <= rgb.h as f32 + tight_pad_y
        });
        Some((ordered, !fully_in_bounds))
    }

    fn plausible_neural(&self, corners: [Point; 4], score: f32, rgb: &ImgRgb) -> Option<[Point; 4]> {
        let (ordered, clipped) = self.plausible_neural_checked(corners, score, rgb)?;
        (!clipped).then_some(ordered)
    }

    /// The card's corners measured again on the full-resolution capture frame, when live tracking ran
    /// at half resolution (legacy `_refine_capture_corners`): one corner-network window around them.
    /// Kept only when the network is sure, the result is a card, and no corner moved more than 3% of
    /// the card's diagonal; otherwise the tracked corners stand. Measured 2026-12-19 on six live
    /// frames: picture similarity 0.624 -> 0.639 on average, the lead higher in five of six.
    pub fn refine_for_capture(&self, frame: &ImgRgb, corners: [Point; 4]) -> [Point; 4] {
        let Some(ref net) = self.neural else {
            return corners;
        };
        let (refined, score) = net.refine_corners(frame, corners);
        let Some(refined) = self.plausible_neural(refined, score, frame) else {
            return corners;
        };
        let tracked = order_card_corners(corners);
        let diag = tracked[0].dist(tracked[2]);
        let moved = refined.iter().zip(&tracked).map(|(a, b)| a.dist(*b)).fold(0.0f32, f32::max);
        if diag <= 0.0 || moved / diag > CAPTURE_REFINE_MAX_SHIFT {
            return corners;
        }
        refined
    }

    fn detect_outline(&self, rgb: &ImgRgb) -> Option<Detection> {
        let max_side = rgb.w.max(rgb.h);
        let scale = if max_side > WORK_SIZE {
            WORK_SIZE as f32 / max_side as f32
        } else {
            1.0
        };
        let work = if scale < 1.0 {
            resize_area_rgb(
                rgb,
                ((rgb.w as f32 * scale).round() as usize).max(32),
                ((rgb.h as f32 * scale).round() as usize).max(32),
            )
        } else {
            rgb.clone()
        };

        let gray = work.to_gray();
        let blurred = gaussian_blur_5x5(&gray);
        // Adaptive Canny thresholds based on median intensity
        let mut sorted = blurred.data.clone();
        let mid = sorted.len() / 2;
        let (_, med_ref, _) = sorted.select_nth_unstable(mid);
        let med = (*med_ref as f32).max(20.0);
        let low = (0.33 * med).max(15.0);
        let high = (0.9 * med).max(45.0);
        let edges = canny_edges(&blurred, low, high);
        let closed = morph_close(&edges, 4);

        let min_area = (work.w * work.h) as f32 * 0.05;
        let max_area = (work.w * work.h) as f32 * 0.92;
        let contours = find_component_boundaries(&closed.data, closed.w, closed.h);

        let mut best: Option<(f32, [Point; 4])> = None;
        for c in contours {
            let pts: Vec<(f32, f32)> = c.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
            let hull = convex_hull(&pts);
            if hull.len() < 4 {
                continue;
            }
            let (rect, rw, rh) = min_area_rect(&hull);
            if rw.min(rh) < 30.0 {
                continue;
            }
            let ordered = order_card_corners(rect);
            let side_w = ordered[0].dist(ordered[1]);
            let side_h = ordered[0].dist(ordered[3]);
            if side_w > side_h && !self.allow_landscape {
                continue;
            }
            let area = side_w * side_h;
            if area < min_area || area > max_area {
                continue;
            }
            let ratio = side_w.max(side_h) / side_w.min(side_h).max(1.0);
            if (ratio - CARD_ASPECT_RATIO).abs() / CARD_ASPECT_RATIO > 0.18 {
                continue;
            }
            let hull_pts: Vec<Point> = hull.iter().map(|&(x, y)| Point::new(x, y)).collect();
            let fill = polygon_area(&hull_pts) as f32 / area;
            if fill < 0.88 {
                continue;
            }
            if is_whole_picture(&ordered, work.w, work.h) || !is_rectangular(&ordered, 0.06, 5.0) {
                continue;
            }
            if best.as_ref().is_none_or(|(ba, _)| area > *ba) {
                best = Some((area, ordered));
            }
        }

        let (_, small_corners) = best?;
        let inv = 1.0 / scale;
        let mut full_corners = [Point::new(0.0, 0.0); 4];
        for (i, p) in small_corners.iter().enumerate() {
            full_corners[i] = Point::new(
                (p.x * inv).clamp(0.0, rgb.w as f32 - 1.0),
                (p.y * inv).clamp(0.0, rgb.h as f32 - 1.0),
            );
        }
        Some(Detection {
            bbox: bbox_from_corners(&full_corners, rgb.w, rgb.h),
            corners: full_corners,
            score: 0.9,
            clipped: false,
        })
    }
}

#[cfg(test)]
mod capture_refine_tests {
    use super::*;

    /// A made-up card seen from above: a black-bordered card (art box, text box) on a light stand
    fn frame_with_card(x0: usize, y0: usize, w: usize, h: usize) -> ImgRgb {
        let (fw, fh) = (1920usize, 1080usize);
        let mut img = ImgRgb::new(fw, fh);
        for y in 0..fh {
            for x in 0..fw {
                let i = (y * fw + x) * 3;
                let shade = 214 + ((x / 7 + y / 5) % 9) as u8;
                img.data[i..i + 3].copy_from_slice(&[shade, shade, shade.saturating_sub(4)]);
            }
        }
        let paint = |img: &mut ImgRgb, ax: usize, ay: usize, bx: usize, by: usize, rgb: [u8; 3]| {
            for y in ay..by {
                for x in ax..bx {
                    let i = (y * fw + x) * 3;
                    img.data[i..i + 3].copy_from_slice(&rgb);
                }
            }
        };
        paint(&mut img, x0, y0, x0 + w, y0 + h, [18, 18, 20]);
        let b = w * 4 / 100;
        paint(&mut img, x0 + b, y0 + b, x0 + w - b, y0 + h - b, [70, 110, 80]);
        paint(&mut img, x0 + 2 * b, y0 + h * 12 / 100, x0 + w - 2 * b, y0 + h * 55 / 100, [200, 150, 90]);
        paint(&mut img, x0 + 2 * b, y0 + h * 62 / 100, x0 + w - 2 * b, y0 + h * 90 / 100, [235, 230, 215]);
        img
    }

    fn worst_error(c: &[Point; 4], truth: &[Point; 4]) -> f32 {
        order_card_corners(*c).iter().zip(truth).map(|(a, b)| a.dist(*b)).fold(0.0, f32::max)
    }

    #[test]
    fn a_capture_measures_the_corners_again_at_full_resolution_within_bounds() {
        let top = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if card_cv::ort_loader::find_ort_dylib().is_none() {
            eprintln!("skipped: no ONNX runtime");
            return;
        }
        let det = ObjectDetector::new(false, Some(CornerNet::load("on", &top).expect("corner_net.onnx")));
        let (x0, y0, w, h) = (620usize, 125usize, 520usize, 727usize);
        let full = frame_with_card(x0, y0, w, h);
        let truth = [
            Point::new(x0 as f32, y0 as f32),
            Point::new((x0 + w) as f32, y0 as f32),
            Point::new((x0 + w) as f32, (y0 + h) as f32),
            Point::new(x0 as f32, (y0 + h) as f32),
        ];
        let found = det.detect_with(&full, None, true).expect("the made-up card is found");
        // A card the network sees is found by the preview's search too (no outline needed)
        assert!(det.detect_with(&full, None, false).is_some(), "the preview finds the card");
        assert!(worst_error(&found.corners, &truth) < 12.0, "found {:?}", found.corners);

        // Tracked corners a little off the network's own answer (half resolution's error): measured
        // again, back near it
        let net_says = order_card_corners(found.corners);
        let off: [Point; 4] = std::array::from_fn(|i| Point::new(net_says[i].x + 8.0, net_says[i].y - 6.0));
        let refined = det.refine_for_capture(&full, off);
        assert!(worst_error(&refined, &net_says) < 5.0, "refined {refined:?}, the network said {net_says:?}");

        // Tracked corners far from where the network puts the card (more than 3% of the diagonal):
        // the tracked ones stand, a capture is never cut from a jump
        let far: [Point; 4] = std::array::from_fn(|i| Point::new(net_says[i].x + 36.0, net_says[i].y));
        assert_eq!(worst_error(&det.refine_for_capture(&full, far), &far), 0.0);

        // No network: the tracked corners as they were
        let plain = ObjectDetector::new(false, None);
        assert_eq!(worst_error(&plain.refine_for_capture(&full, off), &off), 0.0);
    }

    #[test]
    fn half_dropped_card_extending_outside_frame_is_flagged_clipped() {
        let det = ObjectDetector::new(false, None);
        let frame = ImgRgb::new(544, 704);
        // Fully seated card inside the tray -> not clipped
        let seated = [
            Point::new(62.0, 64.0),
            Point::new(492.0, 64.0),
            Point::new(492.0, 652.0),
            Point::new(62.0, 652.0),
        ];
        let (_, clipped) = det
            .plausible_neural_checked(seated, 0.99, &frame)
            .expect("seated card should be plausible");
        assert!(!clipped);

        // Card hanging 12% past the right frame edge -> plausible geometry, but clipped=true
        let hanging = [
            Point::new(180.0, 64.0),
            Point::new(610.0, 64.0),
            Point::new(610.0, 652.0),
            Point::new(180.0, 652.0),
        ];
        let (_, clipped) = det
            .plausible_neural_checked(hanging, 0.99, &frame)
            .expect("hanging card should still be recognized as clipped");
        assert!(clipped);
        assert!(det.plausible_neural(hanging, 0.99, &frame).is_none());
    }
}
