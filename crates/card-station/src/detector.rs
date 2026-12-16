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

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Detection {
    pub bbox: (usize, usize, usize, usize),
    pub corners: [Point; 4],
    pub score: f32,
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

fn bbox_from_corners(c: &[Point; 4], w: usize, h: usize) -> (usize, usize, usize, usize) {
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

    pub fn detect(&self, rgb: &ImgRgb, previous: Option<[Point; 4]>) -> Option<Detection> {
        if let Some(ref net) = self.neural {
            if let Some((corners, score)) = net.find(rgb, previous) {
                if score >= 0.5 {
                    let ordered = order_card_corners(corners);
                    let w = ordered[0].dist(ordered[1]);
                    let h = ordered[0].dist(ordered[3]);
                    if w.min(h) > 16.0 {
                        let ratio = w.max(h) / w.min(h);
                        let landscape_ok = self.allow_landscape || h >= w;
                        if landscape_ok
                            && (ratio - CARD_ASPECT_RATIO).abs() / CARD_ASPECT_RATIO < 0.25
                            && !is_whole_picture(&ordered, rgb.w, rgb.h)
                        {
                            return Some(Detection {
                                bbox: bbox_from_corners(&ordered, rgb.w, rgb.h),
                                corners: ordered,
                                score,
                            });
                        }
                    }
                }
            }
        }
        self.detect_outline(rgb)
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
        })
    }
}
