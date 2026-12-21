use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub fn dist(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

/// Extract outer boundary point lists for each 8-connected foreground (>0) component in `bitmap`.
/// For convex-hull and min-area-rect geometry (DB text detection and card contours), all outer
/// boundary pixels of each component yield the exact same convex hull as Suzuki-Abe contours.
pub fn find_component_boundaries(bitmap: &[u8], w: usize, h: usize) -> Vec<Vec<(i32, i32)>> {
    let mut visited = vec![0u8; w * h];
    let mut stack: Vec<(i32, i32)> = Vec::new();
    let mut contours = Vec::new();

    for sy in 0..h {
        for sx in 0..w {
            let sidx = sy * w + sx;
            if bitmap[sidx] == 0 || visited[sidx] != 0 {
                continue;
            }
            visited[sidx] = 1;
            stack.clear();
            stack.push((sx as i32, sy as i32));
            let mut boundary = Vec::new();

            while let Some((x, y)) = stack.pop() {
                let mut is_border = x == 0 || y == 0 || x as usize + 1 == w || y as usize + 1 == h;
                for dy in -1..=1 {
                    let ny = y + dy;
                    if ny < 0 || ny >= h as i32 {
                        continue;
                    }
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x + dx;
                        if nx < 0 || nx >= w as i32 {
                            continue;
                        }
                        let nidx = ny as usize * w + nx as usize;
                        if bitmap[nidx] == 0 {
                            if dx == 0 || dy == 0 {
                                is_border = true;
                            }
                        } else if visited[nidx] == 0 {
                            visited[nidx] = 1;
                            stack.push((nx, ny));
                        }
                    }
                }
                if is_border {
                    boundary.push((x, y));
                }
            }
            if boundary.len() >= 3 {
                contours.push(boundary);
            }
        }
    }
    contours
}

/// Andrew's monotone chain 2D convex hull in counter-clockwise order (no duplicate closing point).
pub fn convex_hull(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut pts: Vec<(f32, f32)> = points.to_vec();
    pts.sort_by(|a, b| {
        a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1))
    });
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6);
    if pts.len() <= 2 {
        return pts;
    }

    let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| -> f64 {
        (a.0 as f64 - o.0 as f64) * (b.1 as f64 - o.1 as f64)
            - (a.1 as f64 - o.1 as f64) * (b.0 as f64 - o.0 as f64)
    };

    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Minimum-area enclosing rectangle (rotating calipers on convex hull).
/// Returns `(corners_4, width, height)`.
pub fn min_area_rect(points: &[(f32, f32)]) -> ([Point; 4], f32, f32) {
    let hull = convex_hull(points);
    if hull.is_empty() {
        return ([Point::new(0.0, 0.0); 4], 0.0, 0.0);
    }
    if hull.len() == 1 {
        let p = Point::new(hull[0].0, hull[0].1);
        return ([p; 4], 0.0, 0.0);
    }
    if hull.len() == 2 {
        let p0 = Point::new(hull[0].0, hull[0].1);
        let p1 = Point::new(hull[1].0, hull[1].1);
        return ([p0, p1, p1, p0], p0.dist(p1), 0.0);
    }

    let mut best_area = f64::INFINITY;
    let mut best_rect = [Point::new(0.0, 0.0); 4];
    let mut best_w = 0.0f32;
    let mut best_h = 0.0f32;

    let n = hull.len();
    for i in 0..n {
        let a = hull[i];
        let b = hull[(i + 1) % n];
        let ex = (b.0 - a.0) as f64;
        let ey = (b.1 - a.1) as f64;
        let len = (ex * ex + ey * ey).sqrt();
        if len < 1e-9 {
            continue;
        }
        let ux = ex / len;
        let uy = ey / len;
        let vx = -uy;
        let vy = ux;

        let mut min_u = f64::INFINITY;
        let mut max_u = f64::NEG_INFINITY;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;

        for &(px, py) in &hull {
            let px = px as f64;
            let py = py as f64;
            let u = px * ux + py * uy;
            let v = px * vx + py * vy;
            if u < min_u { min_u = u; }
            if u > max_u { max_u = u; }
            if v < min_v { min_v = v; }
            if v > max_v { max_v = v; }
        }
        let w = max_u - min_u;
        let h = max_v - min_v;
        let area = w * h;
        if area < best_area {
            best_area = area;
            best_w = w as f32;
            best_h = h as f32;
            let to_xy = |u: f64, v: f64| Point::new((u * ux + v * vx) as f32, (u * uy + v * vy) as f32);
            best_rect = [
                to_xy(min_u, min_v),
                to_xy(max_u, min_v),
                to_xy(max_u, max_v),
                to_xy(min_u, max_v),
            ];
        }
    }
    (best_rect, best_w, best_h)
}

/// PaddleOCR `get_mini_boxes`: min-area rect ordered TL, TR, BR, BL + shorter side.
pub fn mini_box(points: &[(f32, f32)]) -> ([Point; 4], f32) {
    let (rect, w, h) = min_area_rect(points);
    let mut pts = rect.to_vec();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x));
    let (i1, i4) = if pts[1].y > pts[0].y { (0, 1) } else { (1, 0) };
    let (i2, i3) = if pts[3].y > pts[2].y { (2, 3) } else { (3, 2) };
    ([pts[i1], pts[i2], pts[i3], pts[i4]], w.min(h))
}

/// Shoelace polygon area (always non-negative).
pub fn polygon_area(pts: &[Point]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let n = pts.len();
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += (a.x as f64) * (b.y as f64) - (b.x as f64) * (a.y as f64);
    }
    0.5 * sum.abs()
}

/// Closed polygon perimeter.
pub fn polygon_perimeter(pts: &[Point]) -> f64 {
    if pts.len() < 2 {
        return 0.0;
    }
    let n = pts.len();
    let mut p = 0.0f64;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let dx = (b.x - a.x) as f64;
        let dy = (b.y - a.y) as f64;
        p += (dx * dx + dy * dy).sqrt();
    }
    p
}

/// Order 4 points clockwise starting from top-left (matches `ppocr_reference.order_clockwise`).
pub fn order_clockwise(pts: [Point; 4]) -> [Point; 4] {
    let mut by_x = pts.to_vec();
    by_x.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut left = [by_x[0], by_x[1]];
    let mut right = [by_x[2], by_x[3]];
    if left[0].y > left[1].y {
        left.swap(0, 1);
    }
    if right[0].y > right[1].y {
        right.swap(0, 1);
    }
    [left[0], right[0], right[1], left[1]]
}

/// Order 4 card corners clockwise as `[TL, TR, BR, BL]`.
/// Sorts by polar angle around the centroid so 4 distinct vertices are always preserved
/// (including near 45° tilt where independent `x+y` / `y-x` extrema collide on the same corner).
pub fn order_card_corners(pts: [Point; 4]) -> [Point; 4] {
    let cx = 0.25 * (pts[0].x + pts[1].x + pts[2].x + pts[3].x);
    let cy = 0.25 * (pts[0].y + pts[1].y + pts[2].y + pts[3].y);
    let mut ring = pts;
    // In image coordinates (+x right, +y down), ascending atan2(y - cy, x - cx) is clockwise.
    ring.sort_by(|a, b| {
        let aa = (a.y - cy).atan2(a.x - cx);
        let ba = (b.y - cy).atan2(b.x - cx);
        aa.total_cmp(&ba)
    });
    let mut start = 0usize;
    let mut best_sum = f32::INFINITY;
    for (i, p) in ring.iter().enumerate() {
        let s = p.x + p.y;
        if s < best_sum || ((s - best_sum).abs() < 1e-4 && p.y < ring[start].y) {
            best_sum = s;
            start = i;
        }
    }
    [
        ring[start],
        ring[(start + 1) % 4],
        ring[(start + 2) % 4],
        ring[(start + 3) % 4],
    ]
}

/// PaddleOCR `sorted_boxes` reading order (y then x, swapping neighbours within `band` px).
pub fn reading_order(mut quads: Vec<[Point; 4]>, band: f32) -> Vec<[Point; 4]> {
    quads.sort_by(|a, b| {
        a[0].y.total_cmp(&b[0].y).then_with(|| a[0].x.total_cmp(&b[0].x))
    });
    if quads.len() < 2 {
        return quads;
    }
    for i in 0..(quads.len() - 1) {
        let mut j = i as isize;
        while j >= 0 {
            let ju = j as usize;
            if (quads[ju + 1][0].y - quads[ju][0].y).abs() < band && quads[ju + 1][0].x < quads[ju][0].x {
                quads.swap(ju, ju + 1);
                j -= 1;
            } else {
                break;
            }
        }
    }
    quads
}

/// Scanline polygon fill mean over a float probability map (matches `ppocr_reference.box_score_fast`).
pub fn box_score_fast(prob: &[f32], w: usize, h: usize, quad: &[Point; 4]) -> f32 {
    let mut xmin = f32::INFINITY;
    let mut xmax = f32::NEG_INFINITY;
    let mut ymin = f32::INFINITY;
    let mut ymax = f32::NEG_INFINITY;
    for p in quad {
        xmin = xmin.min(p.x);
        xmax = xmax.max(p.x);
        ymin = ymin.min(p.y);
        ymax = ymax.max(p.y);
    }
    let xmin = (xmin.floor() as isize).clamp(0, w as isize - 1) as usize;
    let xmax = (xmax.ceil() as isize).clamp(0, w as isize - 1) as usize;
    let ymin = (ymin.floor() as isize).clamp(0, h as isize - 1) as usize;
    let ymax = (ymax.ceil() as isize).clamp(0, h as isize - 1) as usize;

    // Integer-truncated vertices (as OpenCV fillPoly receives astype(int32))
    let poly: [(f64, f64); 4] = [
        (quad[0].x as i32 as f64, quad[0].y as i32 as f64),
        (quad[1].x as i32 as f64, quad[1].y as i32 as f64),
        (quad[2].x as i32 as f64, quad[2].y as i32 as f64),
        (quad[3].x as i32 as f64, quad[3].y as i32 as f64),
    ];

    let mut sum = 0.0f64;
    let mut count = 0usize;
    let mut xs = Vec::with_capacity(4);

    for y in ymin..=ymax {
        let yf = y as f64 + 0.0001;
        xs.clear();
        for i in 0..4 {
            let (x1, y1) = poly[i];
            let (x2, y2) = poly[(i + 1) % 4];
            if (y1 <= yf && y2 > yf) || (y2 <= yf && y1 > yf) {
                let x = x1 + (yf - y1) * (x2 - x1) / (y2 - y1);
                xs.push(x);
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        for pair in xs.chunks_exact(2) {
            let x_start = (pair[0].ceil() as isize).clamp(xmin as isize, xmax as isize) as usize;
            let x_end = (pair[1].floor() as isize).clamp(xmin as isize, xmax as isize) as usize;
            if x_start <= x_end {
                let row_off = y * w;
                for x in x_start..=x_end {
                    sum += prob[row_off + x] as f64;
                    count += 1;
                }
            }
        }
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f64) as f32
    }
}

const ARC_TOLERANCE: f64 = 0.25;

#[inline]
fn clipper_round(v: f64) -> i32 {
    if v < 0.0 {
        (v - 0.5) as i32
    } else {
        (v + 0.5) as i32
    }
}

/// Exact port of Clipper 6.4.2's `ClipperOffset` with `JT_ROUND` on one closed polygon
/// (matching `ppocr_reference.clipper_offset_round`).
pub fn clipper_offset_round(points: &[Point], delta: f64) -> Vec<(i32, i32)> {
    let mut path: Vec<(i32, i32)> = Vec::with_capacity(points.len());
    for p in points {
        let pt = (p.x as i32, p.y as i32);
        if path.last() != Some(&pt) {
            path.push(pt);
        }
    }
    if path.len() > 1 && path.first() == path.last() {
        path.pop();
    }
    if path.len() < 3 || delta <= 0.0 {
        return path;
    }

    let n = path.len();
    let mut area = 0.0f64;
    for i in 0..n {
        let (x1, y1) = path[(i + n - 1) % n];
        let (x2, y2) = path[i];
        area += (x1 as f64 + x2 as f64) * (y1 as f64 - y2 as f64);
    }
    if area * -0.5 < 0.0 {
        path.reverse();
    }

    let mut steps = std::f64::consts::PI / (1.0 - ARC_TOLERANCE / delta.abs()).clamp(-1.0, 1.0).acos();
    if steps > delta.abs() * std::f64::consts::PI {
        steps = delta.abs() * std::f64::consts::PI;
    }
    let sin = (2.0 * std::f64::consts::PI / steps).sin();
    let cos = (2.0 * std::f64::consts::PI / steps).cos();
    let steps_per_rad = steps / (2.0 * std::f64::consts::PI);

    let mut normals = Vec::with_capacity(n);
    for j in 0..n {
        let (x1, y1) = path[j];
        let (x2, y2) = path[(j + 1) % n];
        let dx = (x2 - x1) as f64;
        let dy = (y2 - y1) as f64;
        if dx == 0.0 && dy == 0.0 {
            normals.push((0.0, 0.0));
        } else {
            let f = 1.0 / (dx * dx + dy * dy).sqrt();
            normals.push((dy * f, -dx * f));
        }
    }

    let mut out = Vec::new();
    let mut k = n - 1;
    for j in 0..n {
        let (sx, sy) = path[j];
        let nk = normals[k];
        let nj = normals[j];
        let mut sin_a = nk.0 * nj.1 - nj.0 * nk.1;
        if (sin_a * delta).abs() < 1.0 {
            let cos_a = nk.0 * nj.0 + nj.1 * nk.1;
            if cos_a > 0.0 {
                out.push((
                    clipper_round(sx as f64 + nk.0 * delta),
                    clipper_round(sy as f64 + nk.1 * delta),
                ));
                k = j;
                continue;
            }
        } else if sin_a > 1.0 {
            sin_a = 1.0;
        } else if sin_a < -1.0 {
            sin_a = -1.0;
        }

        if sin_a * delta < 0.0 {
            out.push((
                clipper_round(sx as f64 + nk.0 * delta),
                clipper_round(sy as f64 + nk.1 * delta),
            ));
            out.push((sx, sy));
            out.push((
                clipper_round(sx as f64 + nj.0 * delta),
                clipper_round(sy as f64 + nj.1 * delta),
            ));
        } else {
            let a = sin_a.atan2(nk.0 * nj.0 + nk.1 * nj.1);
            let count = clipper_round(steps_per_rad * a.abs()).max(1);
            let mut x = nk.0;
            let mut yy = nk.1;
            for _ in 0..count {
                out.push((
                    clipper_round(sx as f64 + x * delta),
                    clipper_round(sy as f64 + yy * delta),
                ));
                let x2 = x;
                x = x * cos - sin * yy;
                yy = x2 * sin + yy * cos;
            }
            out.push((
                clipper_round(sx as f64 + nj.0 * delta),
                clipper_round(sy as f64 + nj.1 * delta),
            ));
        }
        k = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_area_rect_axis_aligned() {
        let pts = [(10.0, 20.0), (50.0, 20.0), (50.0, 40.0), (10.0, 40.0)];
        let (box4, short) = mini_box(&pts);
        assert!((short - 20.0).abs() < 1e-3);
        assert!((box4[0].x - 10.0).abs() < 1e-3);
        assert!((box4[2].x - 50.0).abs() < 1e-3);
    }

    #[test]
    fn clipper_offset_expands_quad() {
        let quad = [
            Point::new(10.0, 10.0),
            Point::new(50.0, 10.0),
            Point::new(50.0, 20.0),
            Point::new(10.0, 20.0),
        ];
        let grown = clipper_offset_round(&quad, 5.0);
        assert!(grown.len() >= 8);
        let min_x = grown.iter().map(|p| p.0).min().unwrap();
        let max_x = grown.iter().map(|p| p.0).max().unwrap();
        assert_eq!(min_x, 5);
        assert_eq!(max_x, 55);
    }

    #[test]
    fn order_card_corners_stays_distinct_at_all_angles() {
        let (hw, hh) = (31.5f32, 44.0f32);
        let (cx, cy) = (300.0f32, 300.0f32);
        let base = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)];
        for deg in [0.0f32, 15.0, 30.0, 44.0, 45.0, 46.0, 60.0, 90.0] {
            let rad = deg.to_radians();
            let (s, c) = rad.sin_cos();
            let rotated: [Point; 4] = std::array::from_fn(|i| {
                let (x, y) = base[i];
                Point::new(cx + x * c - y * s, cy + x * s + y * c)
            });
            // Shuffle order to simulate unsorted corners
            let shuffled = [rotated[2], rotated[0], rotated[3], rotated[1]];
            let ordered = order_card_corners(shuffled);
            // All 4 edges must have non-zero length (no collapsed duplicate vertex)
            for i in 0..4 {
                let len = ordered[i].dist(ordered[(i + 1) % 4]);
                assert!(len > 60.0, "deg={deg}: collapsed edge {i} len={len}: {ordered:?}");
            }
            // Must be strictly clockwise (positive shoelace area in image coordinates)
            let mut signed = 0.0f32;
            for i in 0..4 {
                let a = ordered[i];
                let b = ordered[(i + 1) % 4];
                signed += (b.x - a.x) * (b.y + a.y);
            }
            assert!(signed < 0.0, "deg={deg}: expected clockwise in image coords, got signed={signed}");
        }
    }
}
