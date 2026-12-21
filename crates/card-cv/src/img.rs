use crate::geom::Point;

#[derive(Debug, Clone)]
pub struct ImgRgb {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ImgGray {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

impl ImgRgb {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0u8; w * h * 3],
        }
    }

    pub fn from_raw(w: usize, h: usize, data: Vec<u8>) -> Self {
        debug_assert_eq!(data.len(), w * h * 3);
        Self { w, h, data }
    }

    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn pixel_clamped(&self, x: isize, y: isize) -> [u8; 3] {
        let cx = x.clamp(0, self.w as isize - 1) as usize;
        let cy = y.clamp(0, self.h as isize - 1) as usize;
        self.pixel(cx, cy)
    }

    pub fn to_gray(&self) -> ImgGray {
        let mut out = Vec::with_capacity(self.w * self.h);
        for px in self.data.chunks_exact(3) {
            // OpenCV RGB2GRAY coefficients: 0.299 R + 0.587 G + 0.114 B
            let g = (px[0] as u32 * 77 + px[1] as u32 * 150 + px[2] as u32 * 29 + 128) >> 8;
            out.push(g as u8);
        }
        ImgGray {
            w: self.w,
            h: self.h,
            data: out,
        }
    }

    pub fn crop(&self, x0: usize, y0: usize, cw: usize, ch: usize) -> Self {
        let x1 = (x0 + cw).min(self.w);
        let y1 = (y0 + ch).min(self.h);
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        let mut out = vec![0u8; rw * rh * 3];
        for y in 0..rh {
            let src_off = ((y0 + y) * self.w + x0) * 3;
            let dst_off = y * rw * 3;
            out[dst_off..dst_off + rw * 3].copy_from_slice(&self.data[src_off..src_off + rw * 3]);
        }
        Self {
            w: rw,
            h: rh,
            data: out,
        }
    }

    pub fn rotate_cw(&self, degrees: i32) -> Self {
        match degrees.rem_euclid(360) {
            90 => {
                let mut out = Self::new(self.h, self.w);
                for y in 0..self.h {
                    for x in 0..self.w {
                        let p = self.pixel(x, y);
                        let nx = self.h - 1 - y;
                        let ny = x;
                        let i = (ny * out.w + nx) * 3;
                        out.data[i..i + 3].copy_from_slice(&p);
                    }
                }
                out
            }
            180 => {
                let mut out = Self::new(self.w, self.h);
                for y in 0..self.h {
                    for x in 0..self.w {
                        let p = self.pixel(x, y);
                        let nx = self.w - 1 - x;
                        let ny = self.h - 1 - y;
                        let i = (ny * out.w + nx) * 3;
                        out.data[i..i + 3].copy_from_slice(&p);
                    }
                }
                out
            }
            270 => {
                let mut out = Self::new(self.h, self.w);
                for y in 0..self.h {
                    for x in 0..self.w {
                        let p = self.pixel(x, y);
                        let nx = y;
                        let ny = self.w - 1 - x;
                        let i = (ny * out.w + nx) * 3;
                        out.data[i..i + 3].copy_from_slice(&p);
                    }
                }
                out
            }
            _ => self.clone(),
        }
    }

    /// Fast integer 2x2 box downsample (4x fewer pixels, zero float math).
    pub fn downsample_2x(&self) -> Self {
        self.downsample_2x_region(0, 0, (self.w / 2).max(1), (self.h / 2).max(1))
    }

    /// `downsample_2x(...).crop(left, top, w, h)` without halving the part cropped away, nor the
    /// copy: the region is given in the halved picture's pixels (clamped to it)
    pub fn downsample_2x_region(&self, left: usize, top: usize, w: usize, h: usize) -> Self {
        if self.w == 0 || self.h == 0 {
            return ImgRgb::new(0, 0);
        }
        let left = left.min((self.w / 2).max(1));
        let top = top.min((self.h / 2).max(1));
        let dw = w.min((self.w / 2).max(1) - left);
        let dh = h.min((self.h / 2).max(1) - top);
        let mut out = vec![0u8; dw * dh * 3];
        let row_stride = self.w * 3;
        for y in 0..dh {
            let sy = top + y;
            let r0 = ((sy * 2).min(self.h - 1)) * row_stride;
            let r1 = (sy * 2 + 1).min(self.h - 1) * row_stride;
            let dst_row = y * dw * 3;
            for x in 0..dw {
                let sx = left + x;
                let x0 = ((sx * 2).min(self.w - 1)) * 3;
                let x1 = ((sx * 2 + 1).min(self.w - 1)) * 3;
                let di = dst_row + x * 3;
                for c in 0..3 {
                    let sum = self.data[r0 + x0 + c] as u32
                        + self.data[r0 + x1 + c] as u32
                        + self.data[r1 + x0 + c] as u32
                        + self.data[r1 + x1 + c] as u32
                        + 2;
                    out[di + c] = (sum >> 2) as u8;
                }
            }
        }
        Self {
            w: dw,
            h: dh,
            data: out,
        }
    }

    /// 90 degrees counter-clockwise (matches `np.rot90`).
    pub fn rot90_ccw(&self) -> Self {
        self.rotate_cw(270)
    }
}

/// Bilinear resize matching OpenCV's center-aligned `INTER_LINEAR`.
pub fn resize_bilinear_rgb(src: &ImgRgb, dst_w: usize, dst_h: usize) -> ImgRgb {
    if src.w == dst_w && src.h == dst_h {
        return src.clone();
    }
    let mut out = ImgRgb::new(dst_w, dst_h);
    let sx_ratio = src.w as f64 / dst_w as f64;
    let sy_ratio = src.h as f64 / dst_h as f64;

    for y in 0..dst_h {
        let sy = ((y as f64 + 0.5) * sy_ratio - 0.5).clamp(0.0, (src.h - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src.h - 1);
        let fy = sy - y0 as f64;
        let fy0 = 1.0 - fy;

        for x in 0..dst_w {
            let sx = ((x as f64 + 0.5) * sx_ratio - 0.5).clamp(0.0, (src.w - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src.w - 1);
            let fx = sx - x0 as f64;
            let fx0 = 1.0 - fx;

            let p00 = src.pixel(x0, y0);
            let p10 = src.pixel(x1, y0);
            let p01 = src.pixel(x0, y1);
            let p11 = src.pixel(x1, y1);

            let dst_i = (y * dst_w + x) * 3;
            for c in 0..3 {
                let top = p00[c] as f64 * fx0 + p10[c] as f64 * fx;
                let bot = p01[c] as f64 * fx0 + p11[c] as f64 * fx;
                let val = (top * fy0 + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                out.data[dst_i + c] = val;
            }
        }
    }
    out
}

/// Area-averaging resize (matches OpenCV `INTER_AREA` for downscaling, falls back to bilinear on upscale).
pub fn resize_area_rgb(src: &ImgRgb, dst_w: usize, dst_h: usize) -> ImgRgb {
    if src.w == dst_w && src.h == dst_h {
        return src.clone();
    }
    if dst_w * 2 == src.w && dst_h * 2 == src.h {
        return src.downsample_2x();
    }
    if dst_w >= src.w || dst_h >= src.h {
        return resize_bilinear_rgb(src, dst_w, dst_h);
    }
    let spans = |n: usize, scale: f32, max: usize| -> Vec<(isize, isize)> {
        (0..n)
            .map(|i| {
                let from = (i as f32 * scale) as usize;
                let to = (((i + 1) as f32 * scale).ceil() as usize).min(max);
                (from as isize, to as isize - 1)
            })
            .collect()
    };
    let xs = spans(dst_w, src.w as f32 / dst_w as f32, src.w);
    let ys = spans(dst_h, src.h as f32 / dst_h as f32, src.h);
    box_average(src, &xs, &ys)
}

/// Each output pixel (x, y) is the rounded mean of the source pixels in columns `xs[x]` and rows
/// `ys[y]` (first..=last; outside the picture: its edge pixel again). A source row's sums over the
/// columns are made once and shared by the output rows that overlap it.
fn box_average(src: &ImgRgb, xs: &[(isize, isize)], ys: &[(isize, isize)]) -> ImgRgb {
    let (dst_w, dst_h) = (xs.len(), ys.len());
    let mut out = ImgRgb::new(dst_w, dst_h);
    if src.w == 0 || src.h == 0 || dst_w == 0 {
        return out;
    }
    let (max_x, max_y) = (src.w as isize - 1, src.h as isize - 1);
    let count = |&(a, b): &(isize, isize)| (b - a + 1).max(0) as usize;
    // One slot per row a box can span: rows next to each other never share a slot
    let slots = ys.iter().map(count).max().unwrap_or(0).max(1);
    let mut held = vec![usize::MAX; slots];
    let mut sums = vec![0u32; slots * dst_w * 3];
    let mut acc = vec![0u32; dst_w * 3];
    for (y, yr) in ys.iter().enumerate() {
        acc.fill(0);
        for py in yr.0..=yr.1 {
            let row = py.clamp(0, max_y) as usize;
            let slot = row % slots;
            let line = &mut sums[slot * dst_w * 3..(slot + 1) * dst_w * 3];
            if held[slot] != row {
                held[slot] = row;
                let px = &src.data[row * src.w * 3..(row + 1) * src.w * 3];
                for (o, &(x0, x1)) in line.chunks_exact_mut(3).zip(xs) {
                    let mut t = [0u32; 3];
                    if x0 >= 0 && x1 <= max_x && x0 <= x1 {
                        for p in px[x0 as usize * 3..(x1 as usize + 1) * 3].chunks_exact(3) {
                            t[0] += p[0] as u32;
                            t[1] += p[1] as u32;
                            t[2] += p[2] as u32;
                        }
                    } else {
                        for x in x0..=x1 {
                            let i = x.clamp(0, max_x) as usize * 3;
                            t[0] += px[i] as u32;
                            t[1] += px[i + 1] as u32;
                            t[2] += px[i + 2] as u32;
                        }
                    }
                    o.copy_from_slice(&t);
                }
            }
            for (a, v) in acc.iter_mut().zip(line.iter()) {
                *a += *v;
            }
        }
        let rows = count(yr);
        let dst = &mut out.data[y * dst_w * 3..(y + 1) * dst_w * 3];
        for ((d, a), xr) in dst.chunks_exact_mut(3).zip(acc.chunks_exact(3)).zip(xs) {
            let cnt = (rows * count(xr)) as u32;
            if cnt > 0 {
                for c in 0..3 {
                    d[c] = ((a[c] + cnt / 2) / cnt) as u8;
                }
            }
        }
    }
    out
}

/// Solve 3x3 homography `H` mapping `src[i] -> dst[i]` (exact 8x8 Gaussian elimination with partial pivoting).
pub fn get_perspective_transform(src: [Point; 4], dst: [Point; 4]) -> Option<[f64; 9]> {
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let sx = src[i].x as f64;
        let sy = src[i].y as f64;
        let dx = dst[i].x as f64;
        let dy = dst[i].y as f64;
        a[i * 2] = [sx, sy, 1.0, 0.0, 0.0, 0.0, -dx * sx, -dx * sy, dx];
        a[i * 2 + 1] = [0.0, 0.0, 0.0, sx, sy, 1.0, -dy * sx, -dy * sy, dy];
    }
    for col in 0..8 {
        let mut pivot = col;
        let mut max_v = a[col][col].abs();
        for row in (col + 1)..8 {
            if a[row][col].abs() > max_v {
                max_v = a[row][col].abs();
                pivot = row;
            }
        }
        if max_v < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for c in col..9 {
            a[col][c] /= div;
        }
        for row in 0..8 {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if factor.abs() < 1e-15 {
                continue;
            }
            for c in col..9 {
                a[row][c] -= factor * a[col][c];
            }
        }
    }
    Some([
        a[0][8], a[1][8], a[2][8],
        a[3][8], a[4][8], a[5][8],
        a[6][8], a[7][8], 1.0,
    ])
}

#[inline]
fn cubic_weights(t: f64) -> [f64; 4] {
    // OpenCV INTER_CUBIC Keys kernel with A = -0.75
    const A: f64 = -0.75;
    let c0 = ((A * (t + 1.0) - 5.0 * A) * (t + 1.0) + 8.0 * A) * (t + 1.0) - 4.0 * A;
    let c1 = ((A + 2.0) * t - (A + 3.0)) * t * t + 1.0;
    let c2 = ((A + 2.0) * (1.0 - t) - (A + 3.0)) * (1.0 - t) * (1.0 - t) + 1.0;
    let c3 = 1.0 - c0 - c1 - c2;
    [c0, c1, c2, c3]
}

/// Perspective warp from `src_quad` to `(dst_w, dst_h)` using bicubic interpolation and replicate border.
pub fn warp_perspective_cubic_replicate(
    src: &ImgRgb,
    src_quad: [Point; 4],
    dst_w: usize,
    dst_h: usize,
) -> ImgRgb {
    let dst_quad = [
        Point::new(0.0, 0.0),
        Point::new(dst_w as f32, 0.0),
        Point::new(dst_w as f32, dst_h as f32),
        Point::new(0.0, dst_h as f32),
    ];
    // Compute inverse homography directly: dst -> src
    let Some(h_inv) = get_perspective_transform(dst_quad, src_quad) else {
        return ImgRgb::new(dst_w, dst_h);
    };
    let mut out = ImgRgb::new(dst_w, dst_h);

    for y in 0..dst_h {
        let yf = y as f64;
        for x in 0..dst_w {
            let xf = x as f64;
            let denom = h_inv[6] * xf + h_inv[7] * yf + h_inv[8];
            if denom.abs() < 1e-12 {
                continue;
            }
            let sx = (h_inv[0] * xf + h_inv[1] * yf + h_inv[2]) / denom;
            let sy = (h_inv[3] * xf + h_inv[4] * yf + h_inv[5]) / denom;

            let ix = sx.floor() as isize;
            let iy = sy.floor() as isize;
            let wx = cubic_weights(sx - ix as f64);
            let wy = cubic_weights(sy - iy as f64);

            let mut acc = [0.0f64; 3];
            for (ky, &w_y) in wy.iter().enumerate() {
                let py = iy + ky as isize - 1;
                for (kx, &w_x) in wx.iter().enumerate() {
                    let px = ix + kx as isize - 1;
                    let w = w_x * w_y;
                    let p = src.pixel_clamped(px, py);
                    acc[0] += p[0] as f64 * w;
                    acc[1] += p[1] as f64 * w;
                    acc[2] += p[2] as f64 * w;
                }
            }
            let dst_i = (y * dst_w + x) * 3;
            for c in 0..3 {
                out.data[dst_i + c] = (acc[c] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Perspective warp using bilinear interpolation and replicate border (fast card warp).
pub fn warp_perspective_linear_replicate(
    src: &ImgRgb,
    src_quad: [Point; 4],
    dst_w: usize,
    dst_h: usize,
) -> ImgRgb {
    let dst_quad = [
        Point::new(0.0, 0.0),
        Point::new((dst_w - 1) as f32, 0.0),
        Point::new((dst_w - 1) as f32, (dst_h - 1) as f32),
        Point::new(0.0, (dst_h - 1) as f32),
    ];
    let Some(h_inv) = get_perspective_transform(dst_quad, src_quad) else {
        return ImgRgb::new(dst_w, dst_h);
    };
    let mut out = ImgRgb::new(dst_w, dst_h);
    for y in 0..dst_h {
        let yf = y as f64;
        for x in 0..dst_w {
            let xf = x as f64;
            let denom = h_inv[6] * xf + h_inv[7] * yf + h_inv[8];
            if denom.abs() < 1e-12 {
                continue;
            }
            let sx = (h_inv[0] * xf + h_inv[1] * yf + h_inv[2]) / denom;
            let sy = (h_inv[3] * xf + h_inv[4] * yf + h_inv[5]) / denom;
            let ix = sx.floor() as isize;
            let iy = sy.floor() as isize;
            let fx = sx - ix as f64;
            let fy = sy - iy as f64;
            let p00 = src.pixel_clamped(ix, iy);
            let p10 = src.pixel_clamped(ix + 1, iy);
            let p01 = src.pixel_clamped(ix, iy + 1);
            let p11 = src.pixel_clamped(ix + 1, iy + 1);
            let dst_i = (y * dst_w + x) * 3;
            for c in 0..3 {
                let top = p00[c] as f64 * (1.0 - fx) + p10[c] as f64 * fx;
                let bot = p01[c] as f64 * (1.0 - fx) + p11[c] as f64 * fx;
                out.data[dst_i + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Scaled centered window extraction matching `corner_net._window` (`warpAffine` with replicate border).
/// `matrix` is `[[scale, 0, tx], [0, scale, ty]]` mapping frame -> window.
pub fn warp_window_replicate(
    src: &ImgRgb,
    cx: f64,
    cy: f64,
    height: f64,
    win_w: usize,
    win_h: usize,
) -> (ImgRgb, f64, f64, f64) {
    let scale = win_h as f64 / height;
    let tx = win_w as f64 / 2.0 - scale * cx;
    let ty = win_h as f64 / 2.0 - scale * cy;
    let inv_scale = 1.0 / scale;
    let mut out;

    if scale < 0.99 {
        // Integer box filter for downscaling (matches INTER_AREA quality for CornerNet)
        let r = (inv_scale * 0.5).max(0.5);
        let span = |i: usize, t: f64| {
            let c = (i as f64 - t) * inv_scale;
            ((c - r).floor() as isize, (c + r).ceil() as isize)
        };
        let xs: Vec<_> = (0..win_w).map(|x| span(x, tx)).collect();
        let ys: Vec<_> = (0..win_h).map(|y| span(y, ty)).collect();
        out = box_average(src, &xs, &ys);
    } else {
        out = ImgRgb::new(win_w, win_h);
        for y in 0..win_h {
            let sy = (y as f64 - ty) * inv_scale;
            let iy = sy.floor() as isize;
            let fy = sy - iy as f64;
            for x in 0..win_w {
                let sx = (x as f64 - tx) * inv_scale;
                let ix = sx.floor() as isize;
                let fx = sx - ix as f64;
                let p00 = src.pixel_clamped(ix, iy);
                let p10 = src.pixel_clamped(ix + 1, iy);
                let p01 = src.pixel_clamped(ix, iy + 1);
                let p11 = src.pixel_clamped(ix + 1, iy + 1);
                let dst_i = (y * win_w + x) * 3;
                for c in 0..3 {
                    let top = p00[c] as f64 * (1.0 - fx) + p10[c] as f64 * fx;
                    let bot = p01[c] as f64 * (1.0 - fx) + p11[c] as f64 * fx;
                    out.data[dst_i + c] = (top * (1.0 - fy) + bot * fy + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    (out, scale, tx, ty)
}

/// Variance of the 3x3 Laplacian `[0,1,0; 1,-4,1; 0,1,0]` (exact match for OpenCV `cv2.Laplacian(gray, CV_64F).var()`).
pub fn laplacian_variance(gray: &ImgGray, roi: Option<(usize, usize, usize, usize)>) -> f64 {
    let (x0, y0, x1, y1) = roi.unwrap_or((0, 0, gray.w, gray.h));
    let x0 = x0.min(gray.w);
    let y0 = y0.min(gray.h);
    let x1 = x1.min(gray.w);
    let y1 = y1.min(gray.h);
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut n = 0u64;
    let at = |x: usize, y: usize| gray.data[y * gray.w + x] as f64;
    for y in (y0 + 1)..(y1 - 1) {
        for x in (x0 + 1)..(x1 - 1) {
            let lap = at(x, y - 1) + at(x, y + 1) + at(x - 1, y) + at(x + 1, y) - 4.0 * at(x, y);
            sum += lap;
            sum_sq += lap * lap;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = sum / n as f64;
    (sum_sq / n as f64 - mean * mean).max(0.0)
}

/// Laplacian variance computed directly on an RGB ROI (avoids full-frame grayscale conversion).
pub fn laplacian_variance_rgb_roi(rgb: &ImgRgb, roi: (usize, usize, usize, usize)) -> f64 {
    let x0 = roi.0.min(rgb.w);
    let y0 = roi.1.min(rgb.h);
    let x1 = roi.2.min(rgb.w);
    let y1 = roi.3.min(rgb.h);
    let rw = x1.saturating_sub(x0);
    let rh = y1.saturating_sub(y0);
    if rw < 3 || rh < 3 {
        return 0.0;
    }
    let mut g = Vec::with_capacity(rw * rh);
    for y in y0..y1 {
        let row = y * rgb.w;
        for x in x0..x1 {
            let i = (row + x) * 3;
            let v = (rgb.data[i] as u32 * 77 + rgb.data[i + 1] as u32 * 150 + rgb.data[i + 2] as u32 * 29 + 128) >> 8;
            g.push(v as u8);
        }
    }
    let gray = ImgGray { w: rw, h: rh, data: g };
    laplacian_variance(&gray, None)
}

/// 5x5 Gaussian blur on grayscale image (sigma ~1.1, matches OpenCV `GaussianBlur(gray, (5, 5), 0)`).
pub fn gaussian_blur_5x5(gray: &ImgGray) -> ImgGray {
    const K: [u32; 5] = [1, 4, 6, 4, 1];
    let w = gray.w;
    let h = gray.h;
    let mut tmp = vec![0u32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0u32;
            for (ki, &kv) in K.iter().enumerate() {
                let sx = (x as isize + ki as isize - 2).clamp(0, w as isize - 1) as usize;
                acc += gray.data[row + sx] as u32 * kv;
            }
            tmp[row + x] = acc;
        }
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0u32;
            for (ki, &kv) in K.iter().enumerate() {
                let sy = (y as isize + ki as isize - 2).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kv;
            }
            out[y * w + x] = ((acc + 128) >> 8).min(255) as u8;
        }
    }
    ImgGray { w, h, data: out }
}

/// Canny edge detector (Sobel 3x3 + non-max suppression + hysteresis).
pub fn canny_edges(gray: &ImgGray, low_thresh: f32, high_thresh: f32) -> ImgGray {
    let w = gray.w;
    let h = gray.h;
    let mut mag = vec![0.0f32; w * h];
    let mut dir = vec![0u8; w * h]; // 0:0deg, 1:45deg, 2:90deg, 3:135deg

    let at = |x: isize, y: isize| -> f32 {
        let cx = x.clamp(0, w as isize - 1) as usize;
        let cy = y.clamp(0, h as isize - 1) as usize;
        gray.data[cy * w + cx] as f32
    };

    for y in 1..(h.saturating_sub(1)) {
        for x in 1..(w.saturating_sub(1)) {
            let xi = x as isize;
            let yi = y as isize;
            let gx = -at(xi - 1, yi - 1) + at(xi + 1, yi - 1)
                - 2.0 * at(xi - 1, yi) + 2.0 * at(xi + 1, yi)
                - at(xi - 1, yi + 1) + at(xi + 1, yi + 1);
            let gy = -at(xi - 1, yi - 1) - 2.0 * at(xi, yi - 1) - at(xi + 1, yi - 1)
                + at(xi - 1, yi + 1) + 2.0 * at(xi, yi + 1) + at(xi + 1, yi + 1);
            let idx = y * w + x;
            mag[idx] = gx.abs() + gy.abs(); // OpenCV Canny L1 norm default
            let angle = gy.atan2(gx).to_degrees();
            let a = if angle < 0.0 { angle + 180.0 } else { angle };
            dir[idx] = if !(22.5..157.5).contains(&a) {
                0
            } else if a < 67.5 {
                1
            } else if a < 112.5 {
                2
            } else {
                3
            };
        }
    }

    let mut edges = vec![0u8; w * h]; // 0: none, 1: weak, 2: strong
    let mut stack = Vec::new();
    for y in 1..(h.saturating_sub(1)) {
        for x in 1..(w.saturating_sub(1)) {
            let idx = y * w + x;
            let m = mag[idx];
            if m < low_thresh {
                continue;
            }
            let (n1, n2) = match dir[idx] {
                0 => (mag[idx - 1], mag[idx + 1]),
                1 => (mag[(y - 1) * w + (x + 1)], mag[(y + 1) * w + (x - 1)]),
                2 => (mag[(y - 1) * w + x], mag[(y + 1) * w + x]),
                _ => (mag[(y - 1) * w + (x - 1)], mag[(y + 1) * w + (x + 1)]),
            };
            if m >= n1 && m >= n2 {
                if m >= high_thresh {
                    edges[idx] = 2;
                    stack.push((x, y));
                } else {
                    edges[idx] = 1;
                }
            }
        }
    }

    while let Some((x, y)) = stack.pop() {
        for dy in -1isize..=1 {
            for dx in -1isize..=1 {
                if dx == 0 && dy == 0 { continue; }
                let nx = x as isize + dx;
                let ny = y as isize + dy;
                if nx > 0 && ny > 0 && (nx as usize) < w && (ny as usize) < h {
                    let nidx = ny as usize * w + nx as usize;
                    if edges[nidx] == 1 {
                        edges[nidx] = 2;
                        stack.push((nx as usize, ny as usize));
                    }
                }
            }
        }
    }

    let data = edges.into_iter().map(|v| if v == 2 { 255 } else { 0 }).collect();
    ImgGray { w, h, data }
}

/// Separable square box dilation (radius `r`, kernel `2r+1`).
pub fn dilate_box(src: &ImgGray, radius: usize) -> ImgGray {
    let w = src.w;
    let h = src.h;
    let mut tmp = vec![0u8; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let mut m = 0u8;
            for sx in x0..=x1 {
                let v = src.data[row + sx];
                if v > m { m = v; if m == 255 { break; } }
            }
            tmp[row + x] = m;
        }
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius).min(h - 1);
        for x in 0..w {
            let mut m = 0u8;
            for sy in y0..=y1 {
                let v = tmp[sy * w + x];
                if v > m { m = v; if m == 255 { break; } }
            }
            out[y * w + x] = m;
        }
    }
    ImgGray { w, h, data: out }
}

/// Separable square box erosion (radius `r`, kernel `2r+1`).
pub fn erode_box(src: &ImgGray, radius: usize) -> ImgGray {
    let w = src.w;
    let h = src.h;
    let mut tmp = vec![0u8; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let mut m = 255u8;
            for sx in x0..=x1 {
                let v = src.data[row + sx];
                if v < m { m = v; if m == 0 { break; } }
            }
            tmp[row + x] = m;
        }
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius).min(h - 1);
        for x in 0..w {
            let mut m = 255u8;
            for sy in y0..=y1 {
                let v = tmp[sy * w + x];
                if v < m { m = v; if m == 0 { break; } }
            }
            out[y * w + x] = m;
        }
    }
    ImgGray { w, h, data: out }
}

pub fn morph_close(src: &ImgGray, radius: usize) -> ImgGray {
    erode_box(&dilate_box(src, radius), radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: usize, h: usize) -> ImgRgb {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let data = (0..w * h * 3)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 32) as u8
            })
            .collect();
        ImgRgb { w, h, data }
    }

    /// The station halves only the cropped part of its frame: the same pixels as halving it all
    /// and cropping after
    #[test]
    fn halving_a_region_is_halving_then_cropping() {
        for (w, h) in [(64, 48), (65, 47), (2, 2), (1, 5)] {
            let img = noise(w, h);
            let half = img.downsample_2x();
            for (l, t, rw, rh) in [(0, 0, half.w, half.h), (3, 5, 20, 11), (half.w / 2, 0, half.w, 3), (half.w - 1, half.h - 1, 1, 1)] {
                let l = l.min(half.w);
                let t = t.min(half.h);
                let want = half.crop(l, t, rw, rh);
                let got = img.downsample_2x_region(l, t, rw, rh);
                assert_eq!((got.w, got.h), (want.w, want.h), "{w}x{h} region {l},{t} {rw}x{rh}");
                assert!(got.data == want.data, "{w}x{h} region {l},{t} {rw}x{rh}: pixels differ");
            }
        }
        // Empty images never panic on underflow
        for (w, h) in [(0, 0), (0, 4), (4, 0)] {
            let empty = ImgRgb::new(w, h);
            let out = empty.downsample_2x();
            assert_eq!((out.w, out.h), (0, 0));
        }
    }

    /// Timing on the camera's size (2560x1440, the user's crop); run with --release --ignored
    #[test]
    #[ignore]
    fn time_halving_the_cropped_region() {
        let img = noise(2560, 1440);
        let (hw, hh) = (1280usize, 720usize);
        let (l, t) = ((0.2611 * hw as f64).round() as usize, 0);
        let (rw, rh) = ((0.6863 * hw as f64).round() as usize - l, (0.9777 * hh as f64).round() as usize);
        let n = 40;
        let s = std::time::Instant::now();
        let mut a = 0usize;
        for _ in 0..n {
            a += img.downsample_2x().crop(l, t, rw, rh).data.len();
        }
        let old = s.elapsed() / n;
        let s = std::time::Instant::now();
        let mut b = 0usize;
        for _ in 0..n {
            b += img.downsample_2x_region(l, t, rw, rh).data.len();
        }
        let new = s.elapsed() / n;
        assert_eq!(a, b);
        println!("halve + crop: {old:?}, region: {new:?}");
    }

    /// The box filter as it was, pixel by pixel: the reference for `warp_window_replicate`
    fn window_reference(src: &ImgRgb, cx: f64, cy: f64, height: f64, win_w: usize, win_h: usize) -> ImgRgb {
        let scale = win_h as f64 / height;
        let tx = win_w as f64 / 2.0 - scale * cx;
        let ty = win_h as f64 / 2.0 - scale * cy;
        let inv_scale = 1.0 / scale;
        let mut out = ImgRgb::new(win_w, win_h);
        // Fast integer box filter for downscaling (matches INTER_AREA quality for CornerNet)
        let r = (inv_scale * 0.5).max(0.5);
        let max_x = src.w as isize - 1;
        let max_y = src.h as isize - 1;
        for y in 0..win_h {
            let sy_c = (y as f64 - ty) * inv_scale;
            let y0 = (sy_c - r).floor() as isize;
            let y1 = (sy_c + r).ceil() as isize;
            for x in 0..win_w {
                let sx_c = (x as f64 - tx) * inv_scale;
                let x0 = (sx_c - r).floor() as isize;
                let x1 = (sx_c + r).ceil() as isize;
                let mut acc0 = 0u32;
                let mut acc1 = 0u32;
                let mut acc2 = 0u32;
                let mut cnt = 0u32;
                for py in y0..=y1 {
                    let cy = py.clamp(0, max_y) as usize;
                    let row = cy * src.w;
                    for px in x0..=x1 {
                        let cx = px.clamp(0, max_x) as usize;
                        let i = (row + cx) * 3;
                        acc0 += src.data[i] as u32;
                        acc1 += src.data[i + 1] as u32;
                        acc2 += src.data[i + 2] as u32;
                        cnt += 1;
                    }
                }
                let dst_i = (y * win_w + x) * 3;
                let half = cnt / 2;
                out.data[dst_i] = ((acc0 + half) / cnt) as u8;
                out.data[dst_i + 1] = ((acc1 + half) / cnt) as u8;
                out.data[dst_i + 2] = ((acc2 + half) / cnt) as u8;
            }
        }
        out
    }

    /// The area resize as it was: the reference for `resize_area_rgb`
    fn area_reference(src: &ImgRgb, dst_w: usize, dst_h: usize) -> ImgRgb {
    let mut out = ImgRgb::new(dst_w, dst_h);
    let scale_x = src.w as f32 / dst_w as f32;
    let scale_y = src.h as f32 / dst_h as f32;

    for y in 0..dst_h {
        let fy0 = y as f32 * scale_y;
        let fy1 = (y + 1) as f32 * scale_y;
        let iy0 = fy0 as usize;
        let iy1 = (fy1.ceil() as usize).min(src.h);
        for x in 0..dst_w {
            let fx0 = x as f32 * scale_x;
            let fx1 = (x + 1) as f32 * scale_x;
            let ix0 = fx0 as usize;
            let ix1 = (fx1.ceil() as usize).min(src.w);

            let mut acc0 = 0u32;
            let mut acc1 = 0u32;
            let mut acc2 = 0u32;
            let mut cnt = 0u32;
            for sy in iy0..iy1 {
                let row = sy * src.w;
                for sx in ix0..ix1 {
                    let i = (row + sx) * 3;
                    acc0 += src.data[i] as u32;
                    acc1 += src.data[i + 1] as u32;
                    acc2 += src.data[i + 2] as u32;
                    cnt += 1;
                }
            }
            let dst_i = (y * dst_w + x) * 3;
            if cnt > 0 {
                let half = cnt / 2;
                out.data[dst_i] = ((acc0 + half) / cnt) as u8;
                out.data[dst_i + 1] = ((acc1 + half) / cnt) as u8;
                out.data[dst_i + 2] = ((acc2 + half) / cnt) as u8;
            }
        }
    }
    out
}

    #[test]
    fn box_filters_give_the_same_pixels_as_the_plain_loops() {
        let img = noise(544, 704);
        // The whole frame (borders above and below), a card inside, one over the edge, small ones
        for (cx, cy, h) in [(272.0, 352.0, 906.7), (270.3, 350.9, 611.37), (40.2, 690.7, 700.0), (500.0, 10.0, 330.5), (-300.0, 352.0, 900.0)] {
            let (got, ..) = warp_window_replicate(&img, cx, cy, h, 192, 320);
            assert!(got.data == window_reference(&img, cx, cy, h, 192, 320).data, "window at {cx},{cy} height {h}");
        }
        for (w, h) in [(309, 400), (100, 703), (543, 20), (1, 1)] {
            assert!(resize_area_rgb(&img, w, h).data == area_reference(&img, w, h).data, "resize to {w}x{h}");
        }
    }

    /// Timing of the box filters against the plain loops; run with --release --ignored
    #[test]
    #[ignore]
    fn time_box_filters() {
        let img = noise(544, 704);
        let time = |f: &dyn Fn() -> usize| {
            let s = std::time::Instant::now();
            let n: usize = (0..60).map(|_| f()).sum();
            assert!(n > 0);
            s.elapsed() / 60
        };
        println!(
            "window: {:?} -> {:?}",
            time(&|| window_reference(&img, 272.0, 352.0, 906.7, 192, 320).data.len()),
            time(&|| warp_window_replicate(&img, 272.0, 352.0, 906.7, 192, 320).0.data.len()),
        );
        println!(
            "resize to 400 high: {:?} -> {:?}",
            time(&|| area_reference(&img, 309, 400).data.len()),
            time(&|| resize_area_rgb(&img, 309, 400).data.len()),
        );
    }
}
