//! SVG path rendering: parse `d` attribute → flatten to polyline → tessellate to triangles.
//!
//! Scope: fill (nonzero rule) + miter-join stroke.
//! Supports linear + cubic/quadratic Bézier + arc segments.
//!
//! Pipeline:
//!   parse_svg_path(d) → Vec<PathSegment>
//!   → flatten_path(segments, tolerance) → Vec<Vec<[f32;2]>> contour list
//!   → tessellate_fill(contours) → Vec<[f32;2]> fill triangle vertices
//!   → tessellate_stroke(contours, half_w) → Vec<[f32;2]> stroke triangle vertices

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use std::f32::consts::PI;

use serde::{Deserialize, Serialize};

/// One SVG path command (absolute coords, after normalization).
#[derive(Debug, Clone, PartialEq)]
pub enum PathSegment {
    /// Move to (x, y) — starts a new sub-path.
    MoveTo { x: f32, y: f32 },
    /// Line to (x, y).
    LineTo { x: f32, y: f32 },
    /// Cubic Bézier to (x, y) with control points (cx1, cy1) and (cx2, cy2).
    CubicTo { cx1: f32, cy1: f32, cx2: f32, cy2: f32, x: f32, y: f32 },
    /// Quadratic Bézier to (x, y) with control point (cx, cy).
    QuadTo { cx: f32, cy: f32, x: f32, y: f32 },
    /// Arc to (x, y); SVG arc parameters (rx, ry, x_rotation_deg, large_arc, sweep).
    ArcTo { rx: f32, ry: f32, x_rot_deg: f32, large_arc: bool, sweep: bool, x: f32, y: f32 },
    /// Close the current sub-path.
    Close,
}

/// Parses SVG path `d` attribute into absolute-coordinate segments.
///
/// Handles: M m L l H h V v C c S s Q q T t A a Z z.
/// Ignores unknown tokens. Relative commands are converted to absolute.
#[must_use]
pub fn parse_svg_path(d: &str) -> Vec<PathSegment> {
    let mut out = Vec::new();
    let mut tokens = Tokenizer::new(d);
    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    // Last cubic control point (for S), last quad control point (for T).
    let mut last_cp_cubic = None::<(f32, f32)>;
    let mut last_cp_quad = None::<(f32, f32)>;
    // Start of current sub-path (for close).
    let mut sub_start = (0.0f32, 0.0f32);

    while let Some(cmd) = tokens.next_cmd() {
        last_cp_cubic = handle_cmd(
            cmd,
            &mut tokens,
            &mut out,
            &mut cur_x,
            &mut cur_y,
            last_cp_cubic,
            &mut last_cp_quad,
            &mut sub_start,
        );
    }
    out
}

/// Processes one path command letter and all its coordinate groups.
/// Returns `Some((cx, cy))` when this command leaves a cubic CP (for S), else `None`.
#[allow(clippy::too_many_arguments)]
fn handle_cmd(
    cmd: char,
    tokens: &mut Tokenizer,
    out: &mut Vec<PathSegment>,
    cx: &mut f32,
    cy: &mut f32,
    mut last_cubic: Option<(f32, f32)>,
    last_quad: &mut Option<(f32, f32)>,
    sub_start: &mut (f32, f32),
) -> Option<(f32, f32)> {
    let abs = cmd.is_uppercase();
    match cmd.to_ascii_uppercase() {
        'M' => {
            // First coord pair is MoveTo; subsequent pairs are implicit LineTo.
            let mut first = true;
            while let Some([px, py]) = tokens.try_pair() {
                let (ax, ay) = if abs { (px, py) } else { (*cx + px, *cy + py) };
                *cx = ax; *cy = ay;
                if first {
                    *sub_start = (ax, ay);
                    out.push(PathSegment::MoveTo { x: ax, y: ay });
                    first = false;
                } else {
                    out.push(PathSegment::LineTo { x: ax, y: ay });
                }
                last_cubic = None;
                *last_quad = None;
            }
        }
        'L' => {
            while let Some([px, py]) = tokens.try_pair() {
                let (ax, ay) = if abs { (px, py) } else { (*cx + px, *cy + py) };
                *cx = ax; *cy = ay;
                out.push(PathSegment::LineTo { x: ax, y: ay });
                last_cubic = None; *last_quad = None;
            }
        }
        'H' => {
            while let Some(px) = tokens.try_number() {
                let ax = if abs { px } else { *cx + px };
                *cx = ax;
                out.push(PathSegment::LineTo { x: ax, y: *cy });
                last_cubic = None; *last_quad = None;
            }
        }
        'V' => {
            while let Some(py) = tokens.try_number() {
                let ay = if abs { py } else { *cy + py };
                *cy = ay;
                out.push(PathSegment::LineTo { x: *cx, y: ay });
                last_cubic = None; *last_quad = None;
            }
        }
        'C' => {
            while let Some([x1, y1, x2, y2, x, y]) = tokens.try_sextuple() {
                let (ax1, ay1) = if abs { (x1, y1) } else { (*cx + x1, *cy + y1) };
                let (ax2, ay2) = if abs { (x2, y2) } else { (*cx + x2, *cy + y2) };
                let (ax, ay)   = if abs { (x,  y)  } else { (*cx + x,  *cy + y)  };
                last_cubic = Some((ax2, ay2));
                *last_quad = None;
                *cx = ax; *cy = ay;
                out.push(PathSegment::CubicTo { cx1: ax1, cy1: ay1, cx2: ax2, cy2: ay2, x: ax, y: ay });
            }
        }
        'S' => {
            while let Some([x2, y2, x, y]) = tokens.try_quadruple() {
                let (ax2, ay2) = if abs { (x2, y2) } else { (*cx + x2, *cy + y2) };
                let (ax, ay)   = if abs { (x,  y)  } else { (*cx + x,  *cy + y)  };
                let (cx1, cy1) = last_cubic
                    .map(|(lx, ly)| (2.0 * *cx - lx, 2.0 * *cy - ly))
                    .unwrap_or((*cx, *cy));
                last_cubic = Some((ax2, ay2));
                *last_quad = None;
                *cx = ax; *cy = ay;
                out.push(PathSegment::CubicTo { cx1, cy1, cx2: ax2, cy2: ay2, x: ax, y: ay });
            }
        }
        'Q' => {
            while let Some([qx, qy, x, y]) = tokens.try_quadruple() {
                let (aqx, aqy) = if abs { (qx, qy) } else { (*cx + qx, *cy + qy) };
                let (ax, ay)   = if abs { (x,  y)  } else { (*cx + x,  *cy + y)  };
                *last_quad = Some((aqx, aqy));
                last_cubic = None;
                *cx = ax; *cy = ay;
                out.push(PathSegment::QuadTo { cx: aqx, cy: aqy, x: ax, y: ay });
            }
        }
        'T' => {
            while let Some([x, y]) = tokens.try_pair() {
                let (ax, ay) = if abs { (x, y) } else { (*cx + x, *cy + y) };
                let (qx, qy) = last_quad
                    .map(|(lx, ly)| (2.0 * *cx - lx, 2.0 * *cy - ly))
                    .unwrap_or((*cx, *cy));
                *last_quad = Some((qx, qy));
                last_cubic = None;
                *cx = ax; *cy = ay;
                out.push(PathSegment::QuadTo { cx: qx, cy: qy, x: ax, y: ay });
            }
        }
        'A' => {
            while let Some([rx, ry, xr, la, sw, x, y]) = tokens.try_arc_params() {
                let (ax, ay) = if abs { (x, y) } else { (*cx + x, *cy + y) };
                last_cubic = None; *last_quad = None;
                *cx = ax; *cy = ay;
                out.push(PathSegment::ArcTo {
                    rx, ry,
                    x_rot_deg: xr,
                    large_arc: la != 0.0,
                    sweep: sw != 0.0,
                    x: ax, y: ay,
                });
            }
        }
        'Z' => {
            out.push(PathSegment::Close);
            *cx = sub_start.0;
            *cy = sub_start.1;
            last_cubic = None; *last_quad = None;
        }
        _ => {}
    }
    last_cubic
}

// ─── Tokenizer ──────────────────────────────────────────────────────────────

struct Tokenizer<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    fn new(s: &'a str) -> Self { Self { s, pos: 0 } }

    fn skip_ws_comma(&mut self) {
        while self.pos < self.s.len() {
            let b = self.s.as_bytes()[self.pos];
            if b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' || b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// Reads the next path command letter; returns `None` at EOF.
    fn next_cmd(&mut self) -> Option<char> {
        self.skip_ws_comma();
        let b = *self.s.as_bytes().get(self.pos)?;
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            Some(b as char)
        } else {
            None
        }
    }

    /// Tries to read one floating-point number. Returns `None` if the next
    /// token is a command letter or EOF (so callers can loop on coordinate groups).
    fn try_number(&mut self) -> Option<f32> {
        self.skip_ws_comma();
        let rest = &self.s[self.pos..];
        if rest.is_empty() { return None; }
        let b = rest.as_bytes()[0];
        // If the next char is a command letter, stop consuming numbers.
        if b.is_ascii_alphabetic() { return None; }
        // Parse a float: optional sign, digits, optional dot+digits, optional exponent.
        let end = parse_float_end(rest);
        if end == 0 { return None; }
        let num: f32 = rest[..end].parse().ok()?;
        self.pos += end;
        Some(num)
    }

    fn try_pair(&mut self) -> Option<[f32; 2]> {
        let x = self.try_number()?;
        let y = self.try_number()?;
        Some([x, y])
    }

    fn try_quadruple(&mut self) -> Option<[f32; 4]> {
        let [a, b] = self.try_pair()?;
        let [c, d] = self.try_pair()?;
        Some([a, b, c, d])
    }

    fn try_sextuple(&mut self) -> Option<[f32; 6]> {
        let [a, b] = self.try_pair()?;
        let [c, d] = self.try_pair()?;
        let [e, f] = self.try_pair()?;
        Some([a, b, c, d, e, f])
    }

    /// Reads 7 numbers for arc: rx ry x-rotation large-arc-flag sweep-flag x y.
    /// Flags are single `0`/`1` digits (SVG §path: no separators; `0 0012 0`
    /// parses as flag 0, flag 0, number 12 — BUG-1853: greedy `try_number`
    /// swallowed `0012` whole and the whole path was dropped).
    fn try_arc_params(&mut self) -> Option<[f32; 7]> {
        let rx = self.try_number()?;
        let ry = self.try_number()?;
        let xr = self.try_number()?;
        let la = self.try_flag()?;
        let sw = self.try_flag()?;
        let x  = self.try_number()?;
        let y  = self.try_number()?;
        Some([rx, ry, xr, la, sw, x, y])
    }

    /// Reads one arc flag: exactly one `0` or `1` byte (SVG §path grammar:
    /// flag is a single digit, and the following number may abut it —
    /// `a6 6 0 0012 0` in the real-portal mic icon).
    fn try_flag(&mut self) -> Option<f32> {
        self.skip_ws_comma();
        match self.s.as_bytes().get(self.pos) {
            Some(b'0') => { self.pos += 1; Some(0.0) }
            Some(b'1') => { self.pos += 1; Some(1.0) }
            _ => None,
        }
    }
}

/// Returns the byte-length of the floating-point prefix of `s`, or 0 if none.
fn parse_float_end(s: &str) -> usize {
    let b = s.as_bytes();
    let mut i = 0;
    // optional sign
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; }
    let digits_start = i;
    while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    }
    if i == digits_start { return 0; } // no digits at all
    // optional exponent
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let exp_start = i;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; }
        let exp_digits = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        if i == exp_digits { i = exp_start; } // no exponent digits → back up
    }
    i
}

// ─── Flattening (segments → polylines) ──────────────────────────────────────

/// Flatten path segments to a list of closed contours.
///
/// `tolerance` is the max deviation in CSS pixels for Bézier approximation.
/// Each inner `Vec<[f32;2]>` is one closed contour (with the last point = first point
/// implied, i.e. the contour does NOT repeat the start point at the end).
///
/// The current pen position is passed so Arc-to can be converted to Bézier curves.
#[must_use]
pub fn flatten_path(segments: &[PathSegment], tolerance: f32) -> Vec<Vec<[f32; 2]>> {
    let tol = tolerance.max(0.01);
    let mut contours: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut current: Vec<[f32; 2]> = Vec::new();
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sub_start = [0.0f32, 0.0f32];

    for seg in segments {
        match seg {
            PathSegment::MoveTo { x, y } => {
                if current.len() >= 2 {
                    contours.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
                cx = *x; cy = *y;
                sub_start = [cx, cy];
                current.push([cx, cy]);
            }
            PathSegment::LineTo { x, y } => {
                cx = *x; cy = *y;
                current.push([cx, cy]);
            }
            PathSegment::CubicTo { cx1, cy1, cx2, cy2, x, y } => {
                flatten_cubic(cx, cy, *cx1, *cy1, *cx2, *cy2, *x, *y, tol, &mut current);
                cx = *x; cy = *y;
            }
            PathSegment::QuadTo { cx: qx, cy: qy, x, y } => {
                // Elevate quadratic to cubic: CP1 = P0 + 2/3*(Q-P0), CP2 = P1 + 2/3*(Q-P1).
                let p0x = cx; let p0y = cy;
                let p3x = *x; let p3y = *y;
                let c1x = p0x + 2.0 / 3.0 * (*qx - p0x);
                let c1y = p0y + 2.0 / 3.0 * (*qy - p0y);
                let c2x = p3x + 2.0 / 3.0 * (*qx - p3x);
                let c2y = p3y + 2.0 / 3.0 * (*qy - p3y);
                flatten_cubic(p0x, p0y, c1x, c1y, c2x, c2y, p3x, p3y, tol, &mut current);
                cx = p3x; cy = p3y;
            }
            PathSegment::ArcTo { rx, ry, x_rot_deg, large_arc, sweep, x, y } => {
                // Convert SVG arc to cubic Bézier curves.
                flatten_svg_arc(cx, cy, *rx, *ry, *x_rot_deg, *large_arc, *sweep, *x, *y, tol, &mut current);
                cx = *x; cy = *y;
            }
            PathSegment::Close => {
                if !current.is_empty() {
                    // Close back to sub-path start.
                    let first = sub_start;
                    let needs_close_point = current.last().is_some_and(|last| {
                        (last[0] - first[0]).abs() > 1e-4 || (last[1] - first[1]).abs() > 1e-4
                    });
                    if needs_close_point {
                        current.push(first);
                    }
                    cx = first[0]; cy = first[1];
                    if current.len() >= 2 {
                        contours.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                }
            }
        }
    }
    if current.len() >= 2 {
        contours.push(current);
    }
    contours
}

/// Flatten a cubic Bézier P0→P3 with control points P1, P2 into `pts`.
/// Uses recursive subdivision until the curve is within `tol` pixels of a line.
#[allow(clippy::too_many_arguments)]
fn flatten_cubic(
    p0x: f32, p0y: f32,
    p1x: f32, p1y: f32,
    p2x: f32, p2y: f32,
    p3x: f32, p3y: f32,
    tol: f32,
    pts: &mut Vec<[f32; 2]>,
) {
    // Flatness test: max deviation of control polygon from chord P0→P3.
    let dx = p3x - p0x;
    let dy = p3y - p0y;
    let len_sq = dx * dx + dy * dy;
    let d1 = if len_sq < 1e-10 {
        let ex = p1x - p0x; let ey = p1y - p0y;
        (ex * ex + ey * ey).sqrt()
    } else {
        let len = len_sq.sqrt();
        let nx = dy / len; let ny = -dx / len;
        ((p1x - p0x) * nx + (p1y - p0y) * ny).abs()
            .max(((p2x - p0x) * nx + (p2y - p0y) * ny).abs())
    };
    if d1 <= tol {
        pts.push([p3x, p3y]);
        return;
    }
    // De Casteljau midpoint subdivision.
    let m01x = (p0x + p1x) * 0.5; let m01y = (p0y + p1y) * 0.5;
    let m12x = (p1x + p2x) * 0.5; let m12y = (p1y + p2y) * 0.5;
    let m23x = (p2x + p3x) * 0.5; let m23y = (p2y + p3y) * 0.5;
    let m012x = (m01x + m12x) * 0.5; let m012y = (m01y + m12y) * 0.5;
    let m123x = (m12x + m23x) * 0.5; let m123y = (m12y + m23y) * 0.5;
    let mx = (m012x + m123x) * 0.5; let my = (m012y + m123y) * 0.5;
    flatten_cubic(p0x, p0y, m01x, m01y, m012x, m012y, mx, my, tol, pts);
    flatten_cubic(mx, my, m123x, m123y, m23x, m23y, p3x, p3y, tol, pts);
}

/// Convert SVG arc to cubic Bézier curves and append flattened points.
/// Implements the W3C SVG spec §B.2.4 endpoint-to-center conversion.
#[allow(clippy::too_many_arguments)]
fn flatten_svg_arc(
    x1: f32, y1: f32,
    mut rx: f32, mut ry: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    x2: f32, y2: f32,
    tol: f32,
    pts: &mut Vec<[f32; 2]>,
) {
    if rx == 0.0 || ry == 0.0 {
        pts.push([x2, y2]);
        return;
    }
    if (x1 - x2).abs() < 1e-6 && (y1 - y2).abs() < 1e-6 {
        return;
    }
    rx = rx.abs();
    ry = ry.abs();

    let phi = x_rot_deg * PI / 180.0;
    let (sin_phi, cos_phi) = phi.sin_cos();

    // Step 1: compute (x1', y1').
    let dx = (x1 - x2) * 0.5;
    let dy = (y1 - y2) * 0.5;
    let x1p =  cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;

    // Step 2: compute (cx', cy').
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let rx2 = rx * rx;
    let ry2 = ry * ry;

    // Scale radii if needed.
    let lambda = x1p2 / rx2 + y1p2 / ry2;
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s; ry *= s;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;

    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = rx2 * y1p2 + ry2 * x1p2;
    let sq = if den.abs() < 1e-10 { 0.0 } else { (num / den).sqrt() };
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let cxp =  sign * sq * rx * y1p / ry;
    let cyp = -sign * sq * ry * x1p / rx;

    // Step 3: compute (cx, cy).
    let cx = cos_phi * cxp - sin_phi * cyp + (x1 + x2) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (y1 + y2) * 0.5;

    // Step 4: compute θ1 and Δθ.
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = angle_vec(1.0, 0.0, ux, uy);
    let mut d_theta = angle_vec(ux, uy, vx, vy);
    if !sweep && d_theta > 0.0 { d_theta -= 2.0 * PI; }
    if  sweep && d_theta < 0.0 { d_theta += 2.0 * PI; }

    // Split arc into segments of at most 90° each and convert each to cubic.
    let n = (d_theta.abs() / (PI / 2.0)).ceil() as i32;
    let n = n.max(1);
    let d = d_theta / n as f32;

    let mut p_cur = [x1, y1];
    for i in 0..n {
        let t0 = theta1 + d * i as f32;
        let t1 = theta1 + d * (i as f32 + 1.0);
        let (c0x, c0y, c1x, c1y, ex, ey) = arc_seg_to_cubic(cx, cy, rx, ry, phi, t0, t1);
        // The cubic start is p_cur; append flattened cubic.
        flatten_cubic(p_cur[0], p_cur[1], c0x, c0y, c1x, c1y, ex, ey, tol, pts);
        p_cur = [ex, ey];
    }
}

/// Converts one arc segment [t0, t1] (both in radians, |t1-t0| ≤ π/2) to
/// a cubic Bézier approximation. Returns (cp1x, cp1y, cp2x, cp2y, endx, endy).
fn arc_seg_to_cubic(
    cx: f32, cy: f32, rx: f32, ry: f32, phi: f32, t0: f32, t1: f32,
) -> (f32, f32, f32, f32, f32, f32) {
    let alpha = (4.0 / 3.0) * ((t1 - t0) / 4.0).tan();
    let (sin_t0, cos_t0) = t0.sin_cos();
    let (sin_t1, cos_t1) = t1.sin_cos();
    let (sin_phi, cos_phi) = phi.sin_cos();

    let dx1 = -rx * sin_t0;
    let dy1 =  ry * cos_t0;
    let dx2 = -rx * sin_t1;
    let dy2 =  ry * cos_t1;

    let p1x = cx + cos_phi * rx * cos_t0 - sin_phi * ry * sin_t0;
    let p1y = cy + sin_phi * rx * cos_t0 + cos_phi * ry * sin_t0;
    let p4x = cx + cos_phi * rx * cos_t1 - sin_phi * ry * sin_t1;
    let p4y = cy + sin_phi * rx * cos_t1 + cos_phi * ry * sin_t1;

    let c1x = p1x + alpha * (cos_phi * dx1 - sin_phi * dy1);
    let c1y = p1y + alpha * (sin_phi * dx1 + cos_phi * dy1);
    let c2x = p4x - alpha * (cos_phi * dx2 - sin_phi * dy2);
    let c2y = p4y - alpha * (sin_phi * dx2 + cos_phi * dy2);

    (c1x, c1y, c2x, c2y, p4x, p4y)
}

/// Signed angle from vector (ux,uy) to (vx,vy), in radians ∈ (-π, π].
fn angle_vec(ux: f32, uy: f32, vx: f32, vy: f32) -> f32 {
    let dot = ux * vx + uy * vy;
    let cross = ux * vy - uy * vx;
    let len_u = (ux * ux + uy * uy).sqrt().max(1e-10);
    let len_v = (vx * vx + vy * vy).sqrt().max(1e-10);
    let cos_a = (dot / (len_u * len_v)).clamp(-1.0, 1.0);
    let a = cos_a.acos();
    if cross < 0.0 { -a } else { a }
}

// ─── Fill tessellation (scanline trapezoid decomposition) ───────────────────

/// Which fill rule the scanline sweep applies when deciding whether the gap
/// between two consecutive crossings is inside the path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SweepRule {
    /// SVG §13.4 `fill-rule: nonzero` — inside where the accumulated winding ≠ 0.
    NonZero,
    /// SVG §13.4 `fill-rule: evenodd` — inside where the crossing count is odd.
    EvenOdd,
}

/// One non-horizontal path edge, normalised to run top→bottom, as consumed by
/// [`sweep_fill`].
struct SweepEdge {
    /// Endpoint with the smaller Y.
    top: [f32; 2],
    /// Endpoint with the larger Y.
    bot: [f32; 2],
    /// `+1` if the edge runs downwards in the contour's own direction, `-1` if
    /// upwards. Read by [`SweepRule::NonZero`] only.
    dir: i32,
}

/// Tessellate the fill region of all contours under `rule` into a flat triangle
/// vertex list (3 `[f32;2]` per triangle).
///
/// Method: a horizontal sweep. Critical scanlines are placed at every vertex Y
/// **and** every edge–edge intersection Y, so within each band the active edges
/// keep a stable left-to-right order (no crossings inside a band). At each band
/// the edges crossing its mid-line are sorted by X and walked left to right,
/// accumulating the winding number / crossing count; every gap the rule calls
/// inside is emitted as a trapezoid (two triangles). The output is a
/// non-overlapping tiling of exactly the rule's region, so the backends' default
/// nonzero fill of the triangle soup reproduces the shape — including for
/// self-intersecting outlines and for contours that overlap each other.
fn sweep_fill(contours: &[Vec<[f32; 2]>], rule: SweepRule) -> Vec<[f32; 2]> {
    const EPS: f32 = 1e-4;

    // Collect non-horizontal edges, each normalised to run top→bottom.
    let mut edges: Vec<SweepEdge> = Vec::new();
    for c in contours {
        let n = c.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let a = c[i];
            let b = c[(i + 1) % n];
            if (a[1] - b[1]).abs() < EPS {
                continue; // horizontal edge: contributes no scanline crossing
            }
            edges.push(if a[1] < b[1] {
                SweepEdge { top: a, bot: b, dir: 1 }
            } else {
                SweepEdge { top: b, bot: a, dir: -1 }
            });
        }
    }
    if edges.is_empty() {
        return Vec::new();
    }
    // Sorted by top Y so the band loop can maintain the active set incrementally
    // and the intersection scan can stop early on the first non-overlapping pair.
    edges.sort_by(|a, b| a.top[1].partial_cmp(&b.top[1]).unwrap_or(std::cmp::Ordering::Equal));

    // Critical Y values: every edge endpoint + every edge–edge intersection.
    let mut ys: Vec<f32> = Vec::with_capacity(edges.len() * 2);
    for e in &edges {
        ys.push(e.top[1]);
        ys.push(e.bot[1]);
    }
    for i in 0..edges.len() {
        for j in (i + 1)..edges.len() {
            if edges[j].top[1] >= edges[i].bot[1] {
                break; // sorted by top Y — no later edge can overlap this one
            }
            if let Some(y) = edge_intersection_y(&edges[i], &edges[j]) {
                ys.push(y);
            }
        }
    }
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ys.dedup_by(|a, b| (*a - *b).abs() < EPS);

    let x_at = |e: &SweepEdge, y: f32| -> f32 {
        let t = (y - e.top[1]) / (e.bot[1] - e.top[1]);
        e.top[0] + t * (e.bot[0] - e.top[0])
    };

    let mut tris: Vec<[f32; 2]> = Vec::new();
    // Edges spanning the current band (they cross its mid-line, hence span the
    // whole band since no vertex/intersection lies strictly inside it).
    let mut active: Vec<usize> = Vec::new();
    let mut pending = 0usize;
    // Per band: X at the top, mid and bottom of the band, plus winding direction.
    let mut spans: Vec<(f32, f32, f32, i32)> = Vec::new();
    for w in ys.windows(2) {
        let (y0, y1) = (w[0], w[1]);
        if y1 - y0 < EPS {
            continue;
        }
        let mid = 0.5 * (y0 + y1);
        while pending < edges.len() && edges[pending].top[1] <= mid {
            active.push(pending);
            pending += 1;
        }
        active.retain(|&i| edges[i].bot[1] > mid);
        spans.clear();
        for &i in &active {
            let e = &edges[i];
            spans.push((x_at(e, y0), x_at(e, mid), x_at(e, y1), e.dir));
        }
        spans.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut winding = 0i32;
        let mut crossings = 0u32;
        for k in 0..spans.len().saturating_sub(1) {
            winding += spans[k].3;
            crossings += 1;
            let inside = match rule {
                SweepRule::NonZero => winding != 0,
                SweepRule::EvenOdd => crossings % 2 == 1,
            };
            if !inside {
                continue;
            }
            let l = spans[k];
            let r = spans[k + 1];
            if (r.1 - l.1).abs() < EPS {
                continue; // zero-width gap (coincident crossings)
            }
            // Trapezoid corners (CCW-agnostic — backends fill nonzero):
            //   top    y0: l.0 → r.0
            //   bottom y1: l.2 → r.2
            let a = [l.0, y0];
            let b = [r.0, y0];
            let c = [r.2, y1];
            let d = [l.2, y1];
            tris.push(a);
            tris.push(b);
            tris.push(c);
            tris.push(a);
            tris.push(c);
            tris.push(d);
        }
    }
    tris
}

/// Tessellate the **nonzero** fill region of all contours into a flat triangle
/// vertex list (3 `[f32;2]` per triangle), SVG §13.4 / CSS `fill-rule: nonzero`.
///
/// Only the wgpu backend calls this — femtovg and `cpu_raster` fill the raw
/// outline contours natively (`DrawSvgFill`), so their AA lands on the true
/// boundary instead of on every internal shared edge (BUG-173/BUG-247).
///
/// BUG-277 срез 10: this used to ear-clip each contour independently, which is
/// only defined for simple polygons — a self-intersecting outline (a bowtie,
/// `M 20 20 L 180 20 L 100 80 L 180 140 L 20 140 L 100 80 Z`) has no ear at all,
/// so the tessellator bailed out and the shape was **not drawn**, and a
/// donut (outer contour + reverse-wound inner one) had its hole filled solid.
/// The scanline sweep gets both right by construction.
#[must_use]
pub fn tessellate_fill(contours: &[Vec<[f32; 2]>]) -> Vec<[f32; 2]> {
    sweep_fill(contours, SweepRule::NonZero)
}

/// Tessellate the **even-odd** fill region of all contours into a flat triangle
/// vertex list (3 `[f32;2]` per triangle), SVG §13.4 / CSS `fill-rule: evenodd`.
///
/// A point is inside iff a ray from it crosses the path boundary an odd number
/// of times. That leaves the centre of a self-intersecting pentagram empty and
/// punches alternating holes through concentric rings (BUG-245). Shares
/// [`sweep_fill`] with [`tessellate_fill`] — a second copy of the sweep would
/// let the two rules drift apart on the shared geometry.
#[must_use]
pub fn tessellate_fill_even_odd(contours: &[Vec<[f32; 2]>]) -> Vec<[f32; 2]> {
    sweep_fill(contours, SweepRule::EvenOdd)
}

/// Y coordinate where two top→bottom edges cross strictly inside both segments,
/// or `None` if they are parallel or only meet at an endpoint. Used by
/// [`sweep_fill`] to split scanline bands at self-intersections so the
/// active-edge ordering stays stable within each band.
fn edge_intersection_y(e1: &SweepEdge, e2: &SweepEdge) -> Option<f32> {
    const EPS: f32 = 1e-4;
    let (p1, p2) = (e1.top, e1.bot);
    let (p3, p4) = (e2.top, e2.bot);
    let d1 = [p2[0] - p1[0], p2[1] - p1[1]];
    let d2 = [p4[0] - p3[0], p4[1] - p3[1]];
    let denom = d1[0] * d2[1] - d1[1] * d2[0];
    if denom.abs() < EPS {
        return None; // parallel / collinear
    }
    let dx = p3[0] - p1[0];
    let dy = p3[1] - p1[1];
    let t = (dx * d2[1] - dy * d2[0]) / denom;
    let u = (dx * d1[1] - dy * d1[0]) / denom;
    // Strictly interior (not at shared vertices) on both segments.
    if t > EPS && t < 1.0 - EPS && u > EPS && u < 1.0 - EPS {
        Some(p1[1] + t * d1[1])
    } else {
        None
    }
}

/// 2-D cross product of vectors (b-a) × (c-a). Positive = CCW in Y-down.
///
/// Test-only since BUG-277 срез 10 removed the ear-clipping fill: the tests use
/// it to measure the area of a triangle soup.
#[cfg(test)]
fn cross2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// True if point p is strictly inside triangle (a, b, c) — all cross products same sign.
///
/// Test-only (see [`cross2d`]): the tests probe whether a tessellated region
/// covers a given point.
#[cfg(test)]
fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let d0 = cross2d(a, b, p);
    let d1 = cross2d(b, c, p);
    let d2 = cross2d(c, a, p);
    let has_neg = d0 < 0.0 || d1 < 0.0 || d2 < 0.0;
    let has_pos = d0 > 0.0 || d1 > 0.0 || d2 > 0.0;
    !(has_neg && has_pos)
}

// ─── Stroke tessellation ────────────────────────────────────────────────────

/// Tessellate stroke outlines for all contours into a flat triangle vertex list.
///
/// `half_width` is half the stroke width (`stroke-width / 2`).
/// Each path segment becomes a quad; interior joins use miter approximation
/// (clamped to 4× `half_width`, equivalent to SVG `stroke-miterlimit="4"`).
/// Open sub-paths get flat (butt) caps; closed sub-paths wrap around.
///
/// Returns flat triangle vertex list (3 `[f32;2]` per triangle, winding arbitrary).
///
/// CSS: `stroke-linecap` (round/square caps), `stroke-linejoin` (round/bevel),
///      `stroke-miterlimit`, `stroke-dasharray`, `stroke-dashoffset` — P4 wires.
#[must_use]
pub fn tessellate_stroke(contours: &[Vec<[f32; 2]>], half_width: f32) -> Vec<[f32; 2]> {
    if half_width <= 0.0 {
        return Vec::new();
    }
    let mut tris = Vec::new();
    for contour in contours {
        stroke_contour(contour, half_width, &mut tris);
    }
    tris
}

/// Tessellate one polyline contour into a stroke band.
fn stroke_contour(pts: &[[f32; 2]], half_w: f32, out: &mut Vec<[f32; 2]>) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    // Detect closed contour: last point ≈ first point.
    let closed = n > 2
        && (pts[0][0] - pts[n - 1][0]).abs() < 1e-4
        && (pts[0][1] - pts[n - 1][1]).abs() < 1e-4;
    // Working slice excludes the duplicate endpoint for closed paths.
    let wpts = if closed { &pts[..n - 1] } else { pts };
    let m = wpts.len();
    if m < 2 {
        return;
    }
    // Number of segments: m for closed (wraps), m-1 for open.
    let n_segs = if closed { m } else { m - 1 };
    // Per-segment unit normal (perpendicular, "left" of travel direction in Y-down).
    let seg_normals: Vec<[f32; 2]> = (0..n_segs)
        .map(|i| {
            let a = wpts[i];
            let b = wpts[(i + 1) % m];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            [dy / len, -dx / len]
        })
        .collect();
    // Compute miter-offset vectors at each vertex, then build left/right offsets.
    let (left, right): (Vec<[f32; 2]>, Vec<[f32; 2]>) = (0..m)
        .map(|i| {
            let p = wpts[i];
            let ofs = miter_offset(i, m, &seg_normals, half_w, closed);
            ([p[0] + ofs[0], p[1] + ofs[1]], [p[0] - ofs[0], p[1] - ofs[1]])
        })
        .unzip();
    // Emit each segment as two triangles (a quad).
    for i in 0..n_segs {
        let j = (i + 1) % m;
        let (l0, r0) = (left[i], right[i]);
        let (l1, r1) = (left[j], right[j]);
        out.push(l0); out.push(r0); out.push(l1);
        out.push(l1); out.push(r0); out.push(r1);
    }
}

/// Miter-join offset vector at vertex `i` of a polyline with `m` unique points.
///
/// Returns the vector from the path centre-line to the "left" boundary.
/// The miter scale is computed as `half_w / dot(n_in + n_out, n_out)` which
/// satisfies `|offset| = half_w / cos(half_angle)` for any turn angle.
/// Clamped to 4× `half_w` (SVG default `stroke-miterlimit`); beyond that, falls
/// back to the outgoing segment normal (bevel).
fn miter_offset(i: usize, m: usize, seg_normals: &[[f32; 2]], half_w: f32, closed: bool) -> [f32; 2] {
    let n_segs = seg_normals.len();
    let has_prev = closed || i > 0;
    let has_next = closed || i < m - 1;
    // Endpoints of open paths: use adjacent segment normal directly (butt cap).
    if !has_prev {
        let n = seg_normals[0];
        return [n[0] * half_w, n[1] * half_w];
    }
    if !has_next {
        let n = seg_normals[n_segs - 1];
        return [n[0] * half_w, n[1] * half_w];
    }
    // Incoming segment normal (segment that ends at vertex i).
    let n_in = seg_normals[(i + n_segs - 1) % n_segs];
    // Outgoing segment normal (segment that starts at vertex i).
    let n_out = seg_normals[i % n_segs];
    // Miter vector: (n_in + n_out) * half_w / dot(n_in + n_out, n_out).
    let sx = n_in[0] + n_out[0];
    let sy = n_in[1] + n_out[1];
    let denom = sx * n_out[0] + sy * n_out[1];
    if denom.abs() < 0.05 {
        // Near 180° reversal — avoid extreme lengths; fall back to outgoing normal.
        return [n_out[0] * half_w, n_out[1] * half_w];
    }
    let scale = half_w / denom;
    let mx = sx * scale;
    let my = sy * scale;
    // Miter limit = 4 (SVG default): switch to bevel when miter exceeds 4× stroke half-width.
    if mx * mx + my * my > (4.0 * half_w) * (4.0 * half_w) {
        return [n_out[0] * half_w, n_out[1] * half_w];
    }
    [mx, my]
}

// ─── Advanced stroke: linecap / linejoin / miterlimit / dasharray ────────────

/// Stroke caps applied at open sub-path endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StrokeLinecap {
    /// Flat cap at endpoint (butt).
    #[default]
    Butt,
    /// Semicircular cap.
    Round,
    /// Square cap extending half-width past endpoint.
    Square,
}

/// Join style at connected segment vertices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StrokeLinejoin {
    /// Pointed miter join (clamped by miterlimit).
    #[default]
    Miter,
    /// Circular arc join.
    Round,
    /// Flat bevel triangle.
    Bevel,
}

/// Parameters for advanced stroke tessellation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeParams {
    /// Half of `stroke-width` in px (≥ 0).
    pub half_width: f32,
    /// Cap style for open sub-path endpoints.
    pub linecap: StrokeLinecap,
    /// Join style at interior vertices.
    pub linejoin: StrokeLinejoin,
    /// Miter limit ratio (≥ 1.0). Used only with `Miter` join.
    pub miterlimit: f32,
    /// Dash pattern lengths in px, cycled. Empty = solid line.
    pub dasharray: Vec<f32>,
    /// Offset into the dash pattern in px.
    pub dashoffset: f32,
}

impl Default for StrokeParams {
    fn default() -> Self {
        StrokeParams {
            half_width: 0.5,
            linecap: StrokeLinecap::Butt,
            linejoin: StrokeLinejoin::Miter,
            miterlimit: 4.0,
            dasharray: Vec::new(),
            dashoffset: 0.0,
        }
    }
}

/// Apply a dash pattern to a list of contours.
///
/// Returns new contours where only the "on" (dash) segments are present.
/// If `dasharray` is empty, returns the original contours unchanged.
#[must_use]
pub fn apply_dash_pattern(
    contours: &[Vec<[f32; 2]>],
    dasharray: &[f32],
    dashoffset: f32,
) -> Vec<Vec<[f32; 2]>> {
    if dasharray.is_empty() {
        return contours.to_vec();
    }
    // Total cycle length (dash + gap pairs, cycling the array if odd length).
    let cycle: f32 = dasharray.iter().sum::<f32>()
        * if dasharray.len() % 2 == 1 { 2.0 } else { 1.0 };
    if cycle <= 0.0 {
        return Vec::new();
    }
    let mut result = Vec::new();
    for contour in contours {
        let n = contour.len();
        if n < 2 {
            continue;
        }
        // Effective dashoffset: mod by cycle, negated (offset shifts pattern forward).
        let start_offset = ((-dashoffset) % cycle + cycle) % cycle;

        // Walk along the path, tracking which dash phase we're in.
        // Advance phase_idx/phase_len to account for start_offset.
        let mut phase_idx = 0usize;
        let mut phase_len;
        let mut rem = start_offset;
        loop {
            let d = dasharray[phase_idx % dasharray.len()];
            // `<` not `<=`: when rem == d, advance to the next phase rather than
            // emitting a zero-length draw/gap (which produces degenerate contours).
            if rem < d {
                phase_len = d - rem;
                break;
            }
            rem -= d;
            phase_idx += 1;
        }
        // phase_idx even → drawing; odd → gap.
        let mut drawing = phase_idx.is_multiple_of(2);
        let mut current_dash: Vec<[f32; 2]> = Vec::new();
        let seg_count = n - 1;
        for i in 0..seg_count {
            let a = contour[i];
            let b = contour[i + 1];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let seg_len = (dx * dx + dy * dy).sqrt();
            if seg_len < 1e-6 {
                continue;
            }
            let ux = dx / seg_len;
            let uy = dy / seg_len;
            let mut t = 0.0f32; // consumed distance along this segment
            loop {
                let remaining_in_seg = seg_len - t;
                if phase_len >= remaining_in_seg {
                    // Current phase continues beyond this segment.
                    if drawing {
                        if current_dash.is_empty() {
                            current_dash.push([a[0] + ux * t, a[1] + uy * t]);
                        }
                        current_dash.push(b);
                    }
                    phase_len -= remaining_in_seg;
                    break;
                }
                // Phase ends within this segment.
                let end_t = t + phase_len;
                let end_pt = [a[0] + ux * end_t, a[1] + uy * end_t];
                if drawing {
                    if current_dash.is_empty() {
                        current_dash.push([a[0] + ux * t, a[1] + uy * t]);
                    }
                    current_dash.push(end_pt);
                    if current_dash.len() >= 2 {
                        result.push(current_dash.clone());
                    }
                    current_dash.clear();
                }
                t = end_t;
                drawing = !drawing;
                phase_idx += 1;
                phase_len = dasharray[phase_idx % dasharray.len()];
            }
        }
        // Flush last dash.
        if drawing && current_dash.len() >= 2 {
            result.push(current_dash);
        }
    }
    result
}

/// Tessellate strokes with full linecap / linejoin / miterlimit / dasharray support.
///
/// Returns flat triangle vertex list (3 `[f32;2]` per triangle).
#[must_use]
pub fn tessellate_stroke_ex(contours: &[Vec<[f32; 2]>], params: &StrokeParams) -> Vec<[f32; 2]> {
    if params.half_width <= 0.0 {
        return Vec::new();
    }
    let dashed = apply_dash_pattern(contours, &params.dasharray, params.dashoffset);
    let mut tris = Vec::new();
    for contour in &dashed {
        stroke_contour_ex(contour, params, &mut tris);
    }
    tris
}

/// Tessellate one polyline with advanced join/cap support.
///
/// Each segment is emitted as its **own** rectangle, offset by that segment's
/// own normal at *both* endpoints. The previous implementation shared one
/// left/right offset per vertex and forced both adjacent segments onto the
/// *outgoing* segment's normal, which dragged the incoming segment's end-edge
/// off-axis and produced spurious triangular spikes at every corner (BUG-102).
/// With independent per-segment rectangles the inner sides simply overlap
/// (invisible for an opaque fill) and only the outer wedge at each interior
/// vertex needs filling — done per `linejoin` by [`emit_join`].
fn stroke_contour_ex(pts: &[[f32; 2]], params: &StrokeParams, out: &mut Vec<[f32; 2]>) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let half_w = params.half_width;
    let closed = n > 2
        && (pts[0][0] - pts[n - 1][0]).abs() < 1e-4
        && (pts[0][1] - pts[n - 1][1]).abs() < 1e-4;
    let wpts = if closed { &pts[..n - 1] } else { pts };
    let m = wpts.len();
    if m < 2 {
        return;
    }
    let n_segs = if closed { m } else { m - 1 };

    // Per-segment unit normals (left of travel, Y-down coords) and directions.
    // Range loops are intentional: the segment wraps via `(i + 1) % m` for
    // closed contours, which an iterator over `wpts` cannot express.
    let mut seg_normals: Vec<[f32; 2]> = Vec::with_capacity(n_segs);
    let mut seg_dirs: Vec<[f32; 2]> = Vec::with_capacity(n_segs);
    #[allow(clippy::needless_range_loop)]
    for i in 0..n_segs {
        let a = wpts[i];
        let b = wpts[(i + 1) % m];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt().max(1e-6);
        seg_dirs.push([dx / len, dy / len]);
        seg_normals.push([dy / len, -dx / len]);
    }

    // Per-vertex join data. Both sides of an interior vertex share ONE corner
    // point so the joint stays watertight and smooth:
    //   * inner (concave) side  → folded miter point (`inner_pt`);
    //   * outer (convex) side   → for a miter join within `miterlimit`, the
    //     shared outer miter point (`outer_pt`); for bevel / round / over-limit
    //     joins the plain per-segment offset, with the wedge filled below.
    // Sharing the miter point (rather than emitting independent per-segment
    // rectangles + a separate miter tip) is essential on *flattened curves*:
    // `linejoin` semantics apply at real path corners, but the polyline also
    // contains many gentle curve-interpolation vertices. A per-vertex miter tip
    // there pokes a hair out of every vertex; the shared miter point traces the
    // smooth offset curve instead.
    let interior = |i: usize| -> bool { closed || (i > 0 && i < m - 1) };
    let mut s_vec = vec![0.0f32; m];
    let mut inner_pt = vec![[0.0f32, 0.0]; m];
    let mut outer_pt = vec![[0.0f32, 0.0]; m];
    // `true` → outer side uses the shared miter point and needs no wedge fill.
    let mut use_miter = vec![false; m];
    #[allow(clippy::needless_range_loop)]
    for i in 0..m {
        if !interior(i) {
            continue;
        }
        let p = wpts[i];
        let n_in = seg_normals[(i + n_segs - 1) % n_segs];
        let n_out = seg_normals[i % n_segs];
        let d_in = seg_dirs[(i + n_segs - 1) % n_segs];
        let d_out = seg_dirs[i % n_segs];
        let turn = d_in[0] * d_out[1] - d_in[1] * d_out[0];
        let s = if turn >= 0.0 { 1.0 } else { -1.0 };
        s_vec[i] = s;
        let dot = n_in[0] * n_out[0] + n_in[1] * n_out[1];
        if 1.0 + dot < 1e-3 {
            // Near 180° reversal: miter blows up. Plain offsets + (bevel) fill.
            inner_pt[i] = [p[0] - s * n_out[0] * half_w, p[1] - s * n_out[1] * half_w];
            outer_pt[i] = [p[0] + s * n_out[0] * half_w, p[1] + s * n_out[1] * half_w];
        } else {
            // Miter point offset = (n_in+n_out)·half_w/(1+cosφ).
            let off = half_w / (1.0 + dot);
            let mvx = (n_in[0] + n_out[0]) * off;
            let mvy = (n_in[1] + n_out[1]) * off;
            inner_pt[i] = [p[0] - s * mvx, p[1] - s * mvy];
            outer_pt[i] = [p[0] + s * mvx, p[1] + s * mvy];
            // SVG §13.4 miter ratio = miterLength/strokeWidth = sqrt(2/(1+cosφ)).
            let ratio = (2.0 / (1.0 + dot)).sqrt();
            use_miter[i] = matches!(params.linejoin, StrokeLinejoin::Miter)
                && ratio <= params.miterlimit;
        }
    }

    // Corner of a segment edge at vertex `v` on the `plus` (+normal) side.
    let corner = |v: usize, nrm: [f32; 2], plus: bool| -> [f32; 2] {
        let p = wpts[v];
        let sgn = if plus { 1.0 } else { -1.0 };
        if !interior(v) {
            return [p[0] + sgn * nrm[0] * half_w, p[1] + sgn * nrm[1] * half_w];
        }
        if (s_vec[v] > 0.0) == plus {
            // Outer side.
            if use_miter[v] {
                outer_pt[v]
            } else {
                [p[0] + sgn * nrm[0] * half_w, p[1] + sgn * nrm[1] * half_w]
            }
        } else {
            // Inner side: shared folded point.
            inner_pt[v]
        }
    };

    // Emit one quad per segment; concave corners (and outer miter corners) are
    // shared between adjacent segments via the per-vertex points above.
    #[allow(clippy::needless_range_loop)]
    for k in 0..n_segs {
        let a = k;
        let b = (k + 1) % m;
        let nrm = seg_normals[k];
        let pa_plus = corner(a, nrm, true);
        let pa_minus = corner(a, nrm, false);
        let pb_plus = corner(b, nrm, true);
        let pb_minus = corner(b, nrm, false);
        out.push(pa_plus); out.push(pa_minus); out.push(pb_plus);
        out.push(pb_plus); out.push(pa_minus); out.push(pb_minus);
    }

    // Fill the convex (outer) wedge only where the miter point is NOT shared:
    // bevel / round joins, and miters past the limit (which fall back to bevel).
    // Closed paths also join at vertex 0 (the shared start/end point).
    let join_start = if closed { 0 } else { 1 };
    let join_end = if closed { m } else { m - 1 };
    #[allow(clippy::needless_range_loop)]
    for i in join_start..join_end {
        if use_miter[i] {
            continue;
        }
        let p = wpts[i];
        let in_seg = (i + n_segs - 1) % n_segs;
        let out_seg = i % n_segs;
        emit_join(
            p,
            seg_dirs[in_seg], seg_dirs[out_seg],
            seg_normals[in_seg], seg_normals[out_seg],
            half_w, params, out,
        );
    }

    // Emit linecap triangles for open sub-paths.
    if !closed && params.linecap != StrokeLinecap::Butt {
        // Start cap.
        let dir0 = seg_dirs[0];
        let n0 = seg_normals[0];
        let p0 = wpts[0];
        emit_cap(p0, n0, [-dir0[0], -dir0[1]], half_w, params.linecap, out);
        // End cap.
        let dir_last = seg_dirs[n_segs - 1];
        let n_last = seg_normals[n_segs - 1];
        let p_last = wpts[m - 1];
        emit_cap(p_last, n_last, dir_last, half_w, params.linecap, out);
    }
}

/// Fill the convex (outer) wedge of one interior join at vertex `p` between an
/// incoming segment (`d_in`/`n_in`) and an outgoing segment (`d_out`/`n_out`).
///
/// Only called for joins whose outer corner is NOT shared as a miter point
/// (`Bevel`, `Round`, and over-limit `Miter` — the latter falls back to bevel).
/// The two per-segment quads already meet at the shared inner point and butt
/// against `p` on the outer side, leaving a wedge between their outer offset
/// points that this fills: `Bevel` with one triangle, `Round` with an arc fan.
#[allow(clippy::too_many_arguments)]
fn emit_join(
    p: [f32; 2],
    d_in: [f32; 2],
    d_out: [f32; 2],
    n_in: [f32; 2],
    n_out: [f32; 2],
    half_w: f32,
    params: &StrokeParams,
    out: &mut Vec<[f32; 2]>,
) {
    // Collinear (no turn) → no gap to fill.
    let turn = d_in[0] * d_out[1] - d_in[1] * d_out[0];
    if turn.abs() < 1e-6 {
        return;
    }
    // Outer side: +normal when turning one way, -normal the other.
    let s = if turn >= 0.0 { 1.0 } else { -1.0 };
    let outer_in = [p[0] + s * n_in[0] * half_w, p[1] + s * n_in[1] * half_w];
    let outer_out = [p[0] + s * n_out[0] * half_w, p[1] + s * n_out[1] * half_w];

    if matches!(params.linejoin, StrokeLinejoin::Round) {
        let on_in = [s * n_in[0], s * n_in[1]];
        let on_out = [s * n_out[0], s * n_out[1]];
        const SEGS: usize = 8;
        for k in 0..SEGS {
            let t0 = k as f32 / SEGS as f32;
            let t1 = (k + 1) as f32 / SEGS as f32;
            let pt0 = slerp_normal(on_in, on_out, t0, half_w, p);
            let pt1 = slerp_normal(on_in, on_out, t1, half_w, p);
            out.push(p); out.push(pt0); out.push(pt1);
        }
    } else {
        // Bevel, or a Miter that exceeded the limit → single bevel triangle.
        out.push(p); out.push(outer_in); out.push(outer_out);
    }
}

/// Emit triangles for a linecap (round or square) at `center` pointing in `dir`.
fn emit_cap(center: [f32; 2], normal: [f32; 2], dir: [f32; 2], half_w: f32, cap: StrokeLinecap, out: &mut Vec<[f32; 2]>) {
    let l = [center[0] + normal[0] * half_w, center[1] + normal[1] * half_w];
    let r = [center[0] - normal[0] * half_w, center[1] - normal[1] * half_w];
    match cap {
        StrokeLinecap::Butt => {}
        StrokeLinecap::Square => {
            // Extend by half_w in cap direction.
            let tip_l = [l[0] + dir[0] * half_w, l[1] + dir[1] * half_w];
            let tip_r = [r[0] + dir[0] * half_w, r[1] + dir[1] * half_w];
            out.push(l); out.push(r); out.push(tip_l);
            out.push(tip_l); out.push(r); out.push(tip_r);
        }
        StrokeLinecap::Round => {
            // Semicircle fan from center.
            const SEGS: usize = 12;
            // Angle from +normal to -normal going through +dir, step by PI/SEGS.
            for k in 0..SEGS {
                let a0 = (k as f32 / SEGS as f32) * PI;
                let a1 = ((k + 1) as f32 / SEGS as f32) * PI;
                // Rotate +normal by angle around center.
                let pt0 = rotate_normal(normal, dir, a0, half_w, center);
                let pt1 = rotate_normal(normal, dir, a1, half_w, center);
                out.push(center); out.push(pt0); out.push(pt1);
            }
        }
    }
}

/// Rotate `normal` toward `dir` by `angle` radians, scaled by `half_w`, offset by `center`.
#[inline]
fn rotate_normal(normal: [f32; 2], dir: [f32; 2], angle: f32, half_w: f32, center: [f32; 2]) -> [f32; 2] {
    let cos_a = angle.cos();
    let sin_a = angle.sin();
    // Rotate `normal` by -angle (right-hand rule in Y-down): new = cos*normal + sin*dir
    let nx = cos_a * normal[0] + sin_a * dir[0];
    let ny = cos_a * normal[1] + sin_a * dir[1];
    [center[0] + nx * half_w, center[1] + ny * half_w]
}

/// Spherical linear interpolation between two unit normals, scaled to half_w, offset by center.
fn slerp_normal(n0: [f32; 2], n1: [f32; 2], t: f32, half_w: f32, center: [f32; 2]) -> [f32; 2] {
    let dot = (n0[0] * n1[0] + n0[1] * n1[1]).clamp(-1.0, 1.0);
    if (1.0 - dot.abs()) < 1e-6 {
        // Nearly parallel — linear interpolation.
        let x = n0[0] + t * (n1[0] - n0[0]);
        let y = n0[1] + t * (n1[1] - n0[1]);
        let len = (x * x + y * y).sqrt().max(1e-6);
        return [center[0] + x / len * half_w, center[1] + y / len * half_w];
    }
    let angle = dot.acos();
    let sin_a = angle.sin();
    let w0 = ((1.0 - t) * angle).sin() / sin_a;
    let w1 = (t * angle).sin() / sin_a;
    let nx = w0 * n0[0] + w1 * n1[0];
    let ny = w0 * n0[1] + w1 * n1[1];
    [center[0] + nx * half_w, center[1] + ny * half_w]
}

// ─── Coverage rasterisation of a triangle soup (BUG-247 / BUG-277 срез 12) ───

/// One vertex of an antialiased coverage tessellation: a position in **device
/// pixels** plus the fraction of the pixel the original shape covers there.
///
/// [`coverage_quads`] returns these in triples (one triangle per triple); the
/// coverage is constant across a triple, so a backend multiplies the fill
/// colour's alpha by it and draws the triangles exactly like a plain soup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverageVertex {
    /// Position in device pixels (the same space the input soup is given in).
    pub pos: [f32; 2],
    /// Fraction of the pixel covered by the shape, in `0.0..=1.0`.
    pub cov: f32,
}

/// Sub-scanlines sampled per pixel row. 16 caps the vertical quantisation error
/// of a near-horizontal edge at 1/32 of the colour range (≈8/255), i.e. below
/// the graphic-test per-channel diff threshold of 16.
const COVERAGE_SUBS: usize = 16;

/// Upper bound on the bounding-box area (device px) [`coverage_quads`] will
/// rasterise. Past it the per-row work stops being worth the AA and the caller
/// gets the raw soup back at full coverage.
const COVERAGE_MAX_AREA: u64 = 16 * 1024 * 1024;

/// Converts a triangle soup into pixel-aligned quads carrying the soup's exact
/// per-pixel coverage, so a GPU backend without multisampling still gets an
/// antialiased edge (BUG-247: `sample_count: 1` on every wgpu pass means a
/// boundary pixel is either the full fill colour or untouched background,
/// while `cpu_raster`/femtovg/Edge all produce fractional coverage there).
///
/// `tris` must already be in **device pixels** (accumulated `PushTransform` and
/// the device-pixel-ratio applied), because coverage is only meaningful against
/// the raster grid the soup will actually be rasterised on.
///
/// Method: a scanline sweep over the soup's bounding box. Each pixel row is
/// sampled at [`COVERAGE_SUBS`] sub-scanlines; a convex triangle meets a
/// horizontal line in a single interval, so every (triangle, sub-scanline) pair
/// contributes one span, accumulated with exact horizontal overlap — fractional
/// at the two end pixels, a `+w`/`−w` delta pair over the fully covered middle
/// (prefix-summed once per row, so a long span costs O(1) rather than O(len)).
/// Runs of equal coverage collapse into one quad **in both axes** (BUG-405
/// срез 16): a row repeating the previous row's runs extends that block instead
/// of emitting its own copy, so a solid interior costs one quad in total and a
/// straight icon bar costs one quad per column-run, not one per row.
///
/// Coverage is summed across triangles and clamped to 1: [`tessellate_fill`]
/// emits a non-overlapping tiling (sum = exact coverage), while
/// [`tessellate_stroke_ex`] overlaps at joins and caps, where the clamp keeps
/// the interior solid at the cost of a slight overestimate on the few boundary
/// pixels a join spills across.
#[must_use]
pub fn coverage_quads(tris: &[[f32; 2]]) -> Vec<CoverageVertex> {
    let ntri = tris.len() / 3;
    if ntri == 0 {
        return Vec::new();
    }
    let (mut minx, mut miny) = (f32::INFINITY, f32::INFINITY);
    let (mut maxx, mut maxy) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in &tris[..ntri * 3] {
        if !p[0].is_finite() || !p[1].is_finite() {
            return raw_coverage(tris);
        }
        minx = minx.min(p[0]);
        miny = miny.min(p[1]);
        maxx = maxx.max(p[0]);
        maxy = maxy.max(p[1]);
    }
    let x0 = minx.floor() as i64;
    let y0 = miny.floor() as i64;
    let w = (maxx.ceil() as i64 - x0).max(0) as u64;
    let h = (maxy.ceil() as i64 - y0).max(0) as u64;
    if w == 0 || h == 0 || w * h > COVERAGE_MAX_AREA {
        return raw_coverage(tris);
    }
    let (w, h) = (w as usize, h as usize);
    let (x0f, y0f) = (x0 as f32, y0 as f32);

    // Triangles bucketed by the first pixel row they touch; the active list is
    // extended row by row and pruned once a triangle's last row is behind us.
    let mut starts: Vec<Vec<u32>> = vec![Vec::new(); h];
    let mut tri_bot: Vec<f32> = Vec::with_capacity(ntri);
    for i in 0..ntri {
        let (a, b, c) = (tris[i * 3], tris[i * 3 + 1], tris[i * 3 + 2]);
        let top = a[1].min(b[1]).min(c[1]);
        let bot = a[1].max(b[1]).max(c[1]);
        tri_bot.push(bot);
        let r = ((top.floor() - y0f) as i64).clamp(0, h as i64 - 1) as usize;
        starts[r].push(i as u32);
    }

    let mut out: Vec<CoverageVertex> = Vec::new();
    let mut active: Vec<u32> = Vec::new();
    let mut part = vec![0.0_f32; w];
    let mut run = vec![0.0_f32; w + 1];
    let mut cov = vec![0.0_f32; w];
    let wgt = 1.0 / COVERAGE_SUBS as f32;

    // Срез 16: блок одинаковых строк копится и выходит одним рядом квадов.
    // `block` — прогоны верхней строки блока, `block_top`/`block_rows` — его
    // положение и высота; строка, чьи прогоны совпали, только растит высоту.
    let mut block: Vec<CoverageRun> = Vec::new();
    let mut row_runs: Vec<CoverageRun> = Vec::new();
    let mut block_top = y0f;
    let mut block_rows = 0.0_f32;

    for (r, row_starts) in starts.iter_mut().enumerate() {
        active.append(row_starts);
        let row_top = y0f + r as f32;
        active.retain(|&i| tri_bot[i as usize] > row_top);
        row_runs.clear();
        if !active.is_empty() {
            part[..].fill(0.0);
            run[..].fill(0.0);
            for s in 0..COVERAGE_SUBS {
                let ys = row_top + (s as f32 + 0.5) * wgt;
                for &i in &active {
                    let i = i as usize;
                    if let Some((xa, xb)) = triangle_span(&tris[i * 3..i * 3 + 3], ys) {
                        add_span(&mut part, &mut run, x0f, w, xa, xb, wgt);
                    }
                }
            }
            let mut running = 0.0_f32;
            for ((c, p), d) in cov.iter_mut().zip(part.iter()).zip(run.iter()) {
                running += *d;
                *c = (*p + running).clamp(0.0, 1.0);
            }
            collect_row_runs(&cov, &mut row_runs);
        }
        // Разрыв закрывается сам собой: пустая строка не равна непустому
        // блоку, поэтому блок выходит квадами и не накрывает её пиксели.
        if row_runs == block {
            block_rows += 1.0;
            continue;
        }
        emit_block_quads(&block, x0f, block_top, block_rows, &mut out);
        std::mem::swap(&mut block, &mut row_runs);
        block_top = row_top;
        block_rows = 1.0;
    }
    emit_block_quads(&block, x0f, block_top, block_rows, &mut out);
    out
}

/// Fallback for inputs [`coverage_quads`] declines to rasterise (empty,
/// non-finite or an implausibly large bounding box): the original soup at full
/// coverage, i.e. exactly the pre-BUG-247 aliased output.
fn raw_coverage(tris: &[[f32; 2]]) -> Vec<CoverageVertex> {
    tris.iter().map(|&pos| CoverageVertex { pos, cov: 1.0 }).collect()
}

/// X interval where the horizontal line `y = ys` crosses triangle `t`, or
/// `None` when the line misses it. A triangle is convex, so the intersection is
/// a single segment: collect the crossing X of every edge that spans `ys` and
/// take the extremes.
fn triangle_span(t: &[[f32; 2]], ys: f32) -> Option<(f32, f32)> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for i in 0..3 {
        let a = t[i];
        let b = t[(i + 1) % 3];
        let (top, bot) = if a[1] <= b[1] { (a, b) } else { (b, a) };
        // Half-open in Y: a vertex shared by two edges is counted once.
        if ys < top[1] || ys >= bot[1] {
            continue;
        }
        let dy = bot[1] - top[1];
        if dy <= 0.0 {
            continue;
        }
        let x = top[0] + (ys - top[1]) / dy * (bot[0] - top[0]);
        lo = lo.min(x);
        hi = hi.max(x);
    }
    if hi > lo { Some((lo, hi)) } else { None }
}

/// Adds one sub-scanline span `[xa, xb)` (device px) weighted by `wgt` to the
/// row accumulators: exact fractional overlap into `part` for the two end
/// pixels, a delta pair into `run` for the fully covered middle.
fn add_span(part: &mut [f32], run: &mut [f32], x0f: f32, w: usize, xa: f32, xb: f32, wgt: f32) {
    let a = (xa - x0f).max(0.0);
    let b = (xb - x0f).min(w as f32);
    if b <= a {
        return;
    }
    let ia = a.floor() as usize;
    let ib = ((b.ceil() as usize).max(1) - 1).min(w - 1);
    if ia >= w {
        return;
    }
    if ia == ib {
        part[ia] += (b - a) * wgt;
        return;
    }
    part[ia] += ((ia + 1) as f32 - a) * wgt;
    part[ib] += (b - ib as f32) * wgt;
    if ib > ia + 1 {
        run[ia + 1] += wgt;
        run[ib] -= wgt;
    }
}

/// Один горизонтальный прогон пикселей одинакового покрытия: пиксели
/// `[start, end)` строки и квантованное покрытие (1/255 шага).
///
/// Сравнение прогонов — то, чем строка узнаётся как копия предыдущей
/// (BUG-405 срез 16), поэтому квант хранится целым: у `f32` то же значение
/// сравнивалось бы через `PartialEq`, и `NaN`-покрытие ломало бы склейку.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CoverageRun {
    /// Первый пиксель прогона (индекс в буфере покрытия строки).
    start: u32,
    /// Первый пиксель ПОСЛЕ прогона.
    end: u32,
    /// Покрытие прогона в 1/255 (0 не встречается — такие пиксели пропущены).
    q: u16,
}

/// Раскладывает строку буфера покрытия на прогоны: соседние пиксели, чьё
/// покрытие округляется к одному шагу 1/255, дают один прогон; пиксели с
/// нулевым покрытием пропускаются.
fn collect_row_runs(cov: &[f32], out: &mut Vec<CoverageRun>) {
    let mut i = 0usize;
    while i < cov.len() {
        let q = (cov[i] * 255.0).round() as u16;
        if q == 0 {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < cov.len() && (cov[j] * 255.0).round() as u16 == q {
            j += 1;
        }
        out.push(CoverageRun { start: i as u32, end: j as u32, q });
        i = j;
    }
}

/// Выдаёт прогоны блока строк квадами (по два треугольника на прогон): блок
/// высотой `rows` строк, начинающийся на `top`, даёт по одному квад на прогон
/// вместо `rows` одинаковых копий.
///
/// Пиксели квада — те же, что у `rows` отдельных однострочных квадов: прогоны
/// внутри строки не пересекаются, блоки не пересекаются по `y`, поэтому и
/// суммарное покрытие каждого пикселя, и порядок наложения от склейки не
/// зависят.
fn emit_block_quads(
    runs: &[CoverageRun],
    x0f: f32,
    top: f32,
    rows: f32,
    out: &mut Vec<CoverageVertex>,
) {
    if runs.is_empty() || rows <= 0.0 {
        return;
    }
    let (ya, yb) = (top, top + rows);
    for r in runs {
        let (xa, xb) = (x0f + r.start as f32, x0f + r.end as f32);
        let c = f32::from(r.q) / 255.0;
        let v = |x: f32, y: f32| CoverageVertex { pos: [x, y], cov: c };
        out.extend_from_slice(&[
            v(xa, ya),
            v(xb, ya),
            v(xb, yb),
            v(xa, ya),
            v(xb, yb),
            v(xa, yb),
        ]);
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── Parser ──────────────────────────────────────────────────────────────

    #[test]
    fn parse_moveto_lineto() {
        let segs = parse_svg_path("M 10 20 L 30 40");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 10.0, y: 20.0 },
            PathSegment::LineTo { x: 30.0, y: 40.0 },
        ]);
    }

    // BUG-1853: arc flags — одиночные цифры по грамматике §path; в компактной
    // записи флаги могут сливаться со следующим числом (`0 0012 0` = 0, 0, 12).
    // Жадный try_number поглощал «0012» целиком — вся дуга отбрасывалась,
    // и иконка микрофона портала nextera рисовалась без path-части.

    #[test]
    fn parse_arc_compact_flags_portal_mic() {
        // Реальная разметка #pttBtn portal.nextera.ru.
        let segs = parse_svg_path("M2 8a6 6 0 0012 0");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 2.0, y: 8.0 },
            PathSegment::ArcTo {
                rx: 6.0, ry: 6.0, x_rot_deg: 0.0,
                large_arc: false, sweep: false,
                x: 14.0, y: 8.0,
            },
        ]);
    }

    #[test]
    fn parse_arc_spaced_flags_same_result() {
        let segs = parse_svg_path("M2 8a6 6 0 0 0 12 0");
        assert_eq!(segs, parse_svg_path("M2 8a6 6 0 0012 0"));
    }

    #[test]
    fn parse_arc_compact_flags_with_ones() {
        // «1101 0» = flag 1, flag 1, число 01.
        let segs = parse_svg_path("M2 8a6 6 0 1101 0");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 2.0, y: 8.0 },
            PathSegment::ArcTo {
                rx: 6.0, ry: 6.0, x_rot_deg: 0.0,
                large_arc: true, sweep: true,
                x: 3.0, y: 8.0,
            },
        ]);
    }

    #[test]
    fn parse_arc_compact_flags_then_next_command() {
        // После слитых флагов парсер обязан продолжить со следующей команды.
        let segs = parse_svg_path("M2 8a6 6 0 0012 0L4 4");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 2.0, y: 8.0 },
            PathSegment::ArcTo {
                rx: 6.0, ry: 6.0, x_rot_deg: 0.0,
                large_arc: false, sweep: false,
                x: 14.0, y: 8.0,
            },
            PathSegment::LineTo { x: 4.0, y: 4.0 },
        ]);
    }

    #[test]
    fn parse_relative_moveto_lineto() {
        let segs = parse_svg_path("m 10 20 l 5 5");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 10.0, y: 20.0 },
            PathSegment::LineTo { x: 15.0, y: 25.0 },
        ]);
    }

    #[test]
    fn parse_close_resets_pen() {
        let segs = parse_svg_path("M 0 0 L 10 0 Z M 20 20");
        assert_eq!(segs[0], PathSegment::MoveTo { x: 0.0, y: 0.0 });
        assert_eq!(segs[1], PathSegment::LineTo { x: 10.0, y: 0.0 });
        assert_eq!(segs[2], PathSegment::Close);
        assert_eq!(segs[3], PathSegment::MoveTo { x: 20.0, y: 20.0 });
    }

    #[test]
    fn parse_horizontal_vertical() {
        let segs = parse_svg_path("M 0 0 H 10 V 20");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 0.0, y: 0.0 },
            PathSegment::LineTo { x: 10.0, y: 0.0 },
            PathSegment::LineTo { x: 10.0, y: 20.0 },
        ]);
    }

    #[test]
    fn parse_cubic_bezier() {
        let segs = parse_svg_path("M 0 0 C 1 2 3 4 5 6");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 0.0, y: 0.0 },
            PathSegment::CubicTo { cx1: 1.0, cy1: 2.0, cx2: 3.0, cy2: 4.0, x: 5.0, y: 6.0 },
        ]);
    }

    #[test]
    fn parse_quadratic_bezier() {
        let segs = parse_svg_path("M 0 0 Q 5 10 10 0");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 0.0, y: 0.0 },
            PathSegment::QuadTo { cx: 5.0, cy: 10.0, x: 10.0, y: 0.0 },
        ]);
    }

    #[test]
    fn parse_smooth_cubic_s() {
        // S uses mirror of previous cubic CP2.
        let segs = parse_svg_path("M 0 0 C 1 2 3 4 5 6 S 7 8 10 0");
        // After C: last CP2 = (3,4), end = (5,6). Mirror = 2*(5,6)-(3,4) = (7,8).
        assert_eq!(segs.len(), 3);
        if let PathSegment::CubicTo { cx1, cy1, cx2, cy2, x, y } = segs[2] {
            assert!((cx1 - 7.0).abs() < 1e-4, "cx1={cx1}");
            assert!((cy1 - 8.0).abs() < 1e-4, "cy1={cy1}");
            assert!((cx2 - 7.0).abs() < 1e-4, "cx2={cx2}");
            assert!((cy2 - 8.0).abs() < 1e-4, "cy2={cy2}");
            assert!((x   - 10.0).abs() < 1e-4, "x={x}");
            assert!((y   - 0.0).abs()  < 1e-4, "y={y}");
        } else {
            panic!("expected CubicTo for S, got {:?}", segs[2]);
        }
    }

    #[test]
    fn parse_arc() {
        let segs = parse_svg_path("M 0 0 A 25 26 -30 0 1 50 50");
        assert_eq!(segs.len(), 2);
        if let PathSegment::ArcTo { rx, ry, x_rot_deg, large_arc, sweep, x, y } = segs[1] {
            assert!((rx - 25.0).abs() < 1e-4);
            assert!((ry - 26.0).abs() < 1e-4);
            assert!((x_rot_deg - (-30.0)).abs() < 1e-4);
            assert!(!large_arc);
            assert!(sweep);
            assert!((x - 50.0).abs() < 1e-4);
            assert!((y - 50.0).abs() < 1e-4);
        } else {
            panic!("expected ArcTo, got {:?}", segs[1]);
        }
    }

    #[test]
    fn parse_implicit_lineto_after_moveto() {
        // Per SVG spec, extra pairs after M are implicit L commands.
        let segs = parse_svg_path("M 0 0 10 20 30 40");
        assert_eq!(segs, vec![
            PathSegment::MoveTo { x: 0.0, y: 0.0 },
            PathSegment::LineTo { x: 10.0, y: 20.0 },
            PathSegment::LineTo { x: 30.0, y: 40.0 },
        ]);
    }

    #[test]
    fn parse_empty_path() {
        assert!(parse_svg_path("").is_empty());
        assert!(parse_svg_path("   ").is_empty());
    }

    // ── Flattening ──────────────────────────────────────────────────────────

    #[test]
    fn flatten_triangle() {
        let segs = parse_svg_path("M 0 0 L 10 0 L 5 10 Z");
        let contours = flatten_path(&segs, 0.5);
        assert_eq!(contours.len(), 1);
        // Triangle: 3 vertices + close-point = 4 in raw, but we trim the repeated start.
        let c = &contours[0];
        assert!(c.len() >= 3 && c.len() <= 4, "len={}", c.len());
    }

    #[test]
    fn flatten_cubic_circle_approx() {
        // Approximate circle with 4 cubic Bézier segments; tolerance 0.5 px.
        let segs = parse_svg_path(
            "M 100 50 \
             C 100 77.614 77.614 100 50 100 \
             C 22.386 100 0 77.614 0 50 \
             C 0 22.386 22.386 0 50 0 \
             C 77.614 0 100 22.386 100 50 Z"
        );
        let contours = flatten_path(&segs, 0.5);
        assert_eq!(contours.len(), 1);
        assert!(contours[0].len() > 10, "circle should have many pts: {}", contours[0].len());
    }

    #[test]
    fn flatten_arc_semicircle() {
        // Semicircle arc from (100,50) to (-100,50) via lower half.
        let segs = parse_svg_path("M 100 50 A 100 100 0 0 1 -100 50");
        let contours = flatten_path(&segs, 0.5);
        assert_eq!(contours.len(), 1);
        assert!(contours[0].len() > 3, "arc should generate >3 pts: {}", contours[0].len());
    }

    // ── Tessellation ────────────────────────────────────────────────────────

    /// Total area of a flat triangle-soup vertex list.
    fn soup_area(tris: &[[f32; 2]]) -> f32 {
        tris.chunks_exact(3).map(|t| cross2d(t[0], t[1], t[2]).abs() * 0.5).sum()
    }

    #[test]
    fn tessellate_triangle_covers_its_interior() {
        let pts = vec![[0.0f32, 0.0], [10.0, 0.0], [5.0, 10.0]];
        let tris = tessellate_fill(&[pts]);
        assert!((soup_area(&tris) - 50.0).abs() < 0.5, "area={}", soup_area(&tris));
        assert!(covered_by(&tris, [5.0, 5.0]), "centroid is inside");
        assert!(!covered_by(&tris, [9.0, 9.0]), "outside the slanted edge");
    }

    #[test]
    fn tessellate_quad_area() {
        // Axis-aligned rectangle 10×10.
        let pts = vec![[0.0f32, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let tris = tessellate_fill(&[pts]);
        assert!((soup_area(&tris) - 100.0).abs() < 0.5, "area={}", soup_area(&tris));
    }

    #[test]
    fn tessellate_degenerate_line_gives_nothing() {
        let pts = vec![[0.0f32, 0.0], [10.0, 0.0]];
        assert!(tessellate_fill(&[pts]).is_empty());
    }

    #[test]
    fn tessellate_empty_gives_nothing() {
        assert!(tessellate_fill(&[]).is_empty());
        assert!(tessellate_fill(&[Vec::new()]).is_empty());
    }

    #[test]
    fn tessellate_pentagon() {
        // Regular pentagon, circumradius 40: area = 5/2 · R² · sin(72°).
        let n = 5;
        let pts: Vec<[f32; 2]> = (0..n).map(|i| {
            let a = 2.0 * PI * i as f32 / n as f32 - PI / 2.0;
            [50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin()]
        }).collect();
        let tris = tessellate_fill(&[pts]);
        let expected = 2.5 * 40.0 * 40.0 * (2.0 * PI / 5.0).sin();
        assert!((soup_area(&tris) - expected).abs() < 1.0, "area={}", soup_area(&tris));
    }

    #[test]
    fn tessellate_fill_two_contours() {
        let contour1 = vec![[0.0f32,0.0],[10.0,0.0],[5.0,10.0]];
        let contour2 = vec![[20.0,0.0],[30.0,0.0],[25.0,10.0]];
        let tris = tessellate_fill(&[contour1, contour2]);
        assert!((soup_area(&tris) - 100.0).abs() < 0.5, "two triangles, area={}", soup_area(&tris));
        assert!(covered_by(&tris, [5.0, 5.0]), "first contour filled");
        assert!(covered_by(&tris, [25.0, 5.0]), "second contour filled");
        assert!(!covered_by(&tris, [15.0, 5.0]), "gap between them stays empty");
    }

    /// BUG-277 срез 10: a self-intersecting outline (bowtie — TEST-54's hourglass)
    /// has no ear at all, so the old per-contour ear-clipping returned an empty
    /// triangle list and wgpu drew nothing where femtovg/`cpu_raster` fill both
    /// lobes. Both lobes must be covered under nonzero.
    #[test]
    fn nonzero_bowtie_fills_both_lobes() {
        let segs = parse_svg_path("M 20 20 L 180 20 L 100 80 L 180 140 L 20 140 L 100 80 Z");
        let contours = flatten_path(&segs, 0.5);
        let tris = tessellate_fill(&contours);
        assert!(!tris.is_empty(), "bowtie must tessellate");
        assert!(covered_by(&tris, [100.0, 35.0]), "upper lobe filled");
        assert!(covered_by(&tris, [100.0, 125.0]), "lower lobe filled");
        assert!(!covered_by(&tris, [40.0, 80.0]), "left notch stays empty");
        assert!(!covered_by(&tris, [160.0, 80.0]), "right notch stays empty");
        // Two triangles, each base 160 × height 60.
        assert!((soup_area(&tris) - 9600.0).abs() < 20.0, "area={}", soup_area(&tris));
    }

    /// Nonzero honours contour direction: a reverse-wound inner square punches a
    /// hole, a same-wound one does not. Per-contour ear-clipping filled both
    /// solid because it never compared windings across contours.
    #[test]
    fn nonzero_reverse_wound_inner_contour_is_a_hole() {
        let outer = vec![[-80.0f32, -80.0], [80.0, -80.0], [80.0, 80.0], [-80.0, 80.0]];
        let inner_cw  = vec![[-40.0f32, -40.0], [-40.0, 40.0], [40.0, 40.0], [40.0, -40.0]];
        let inner_ccw = vec![[-40.0f32, -40.0], [40.0, -40.0], [40.0, 40.0], [-40.0, 40.0]];

        let donut = tessellate_fill(&[outer.clone(), inner_cw]);
        assert!(covered_by(&donut, [0.0, 60.0]), "ring is filled");
        assert!(!covered_by(&donut, [0.0, 0.0]), "reverse-wound inner contour is a hole");

        let solid = tessellate_fill(&[outer, inner_ccw]);
        assert!(covered_by(&solid, [0.0, 0.0]), "same-wound inner contour stays filled (winding 2)");
    }

    #[test]
    fn full_pipeline_rect_path() {
        // SVG rectangle rendered as path: M x y H x2 V y2 H x1 Z
        let segs = parse_svg_path("M 0 0 H 100 V 50 H 0 Z");
        let contours = flatten_path(&segs, 0.5);
        let tris = tessellate_fill(&contours);
        assert!(!tris.is_empty());
        // Area of triangles ≈ 100 * 50 = 5000.
        let area: f32 = tris.chunks(3).map(|t| {
            cross2d(t[0], t[1], t[2]).abs() * 0.5
        }).sum();
        assert!((area - 5000.0).abs() < 50.0, "area={area}");
    }

    // ── Stroke tessellation ─────────────────────────────────────────────────

    #[test]
    fn stroke_zero_width_gives_nothing() {
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        assert!(tessellate_stroke(&contour, 0.0).is_empty());
        assert!(tessellate_stroke(&contour, -1.0).is_empty());
    }

    #[test]
    fn stroke_single_segment_open_gives_six_vertices() {
        // One segment → one quad → 2 triangles → 6 vertices.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let tris = tessellate_stroke(&contour, 5.0);
        assert_eq!(tris.len(), 6, "open single segment = 6 verts, got {}", tris.len());
    }

    #[test]
    fn stroke_open_segment_correct_width() {
        // Horizontal segment from (0,0) to (100,0), half_w=5.
        // Expected quad y-coords: ±5.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let tris = tessellate_stroke(&contour, 5.0);
        let ys: Vec<f32> = tris.iter().map(|v| v[1]).collect();
        let min_y = ys.iter().cloned().fold(f32::INFINITY, f32::min);
        let max_y = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!((min_y - (-5.0)).abs() < 0.01, "min_y={min_y}");
        assert!((max_y -   5.0 ).abs() < 0.01, "max_y={max_y}");
    }

    #[test]
    fn stroke_open_two_segments_gives_twelve_vertices() {
        // Two-segment path → 2 quads → 4 triangles → 12 vertices.
        let contour = vec![vec![[0.0f32, 0.0], [50.0, 0.0], [100.0, 0.0]]];
        let tris = tessellate_stroke(&contour, 5.0);
        assert_eq!(tris.len(), 12);
    }

    #[test]
    fn stroke_closed_square_band_width() {
        // Closed 100×100 square path.
        let contour = vec![vec![
            [0.0f32, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0], [0.0, 0.0],
        ]];
        let half_w = 4.0;
        let tris = tessellate_stroke(&contour, half_w);
        // 4 segments × 2 triangles × 3 verts = 24 vertices.
        assert_eq!(tris.len(), 24);
        // All vertices should be within half_w of the original square edges.
        for v in &tris {
            let x = v[0];
            let y = v[1];
            // Near one of the 4 edges of the square.
            let near_left   = x.abs() <= half_w + 0.1;
            let near_right  = (x - 100.0).abs() <= half_w + 0.1;
            let near_top    = y.abs() <= half_w + 0.1;
            let near_bottom = (y - 100.0).abs() <= half_w + 0.1;
            assert!(
                near_left || near_right || near_top || near_bottom,
                "vertex ({x},{y}) not near any edge of the square"
            );
        }
    }

    #[test]
    fn stroke_via_svg_path_parse_pipeline() {
        // Full pipeline: parse d → flatten → tessellate_stroke.
        let segs = parse_svg_path("M 10 10 L 90 10 L 90 90 L 10 90 Z");
        let contours = flatten_path(&segs, 0.5);
        let tris = tessellate_stroke(&contours, 3.0);
        // 4 segments × 6 verts = 24 vertices.
        assert_eq!(tris.len(), 24);
    }

    #[test]
    fn stroke_diagonal_line_area() {
        // 45° diagonal line: (0,0) → (100,100), half_w = 5.
        // Stroke band area ≈ stroke_width * length = 10 * sqrt(2)*100 ≈ 1414.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 100.0]]];
        let tris = tessellate_stroke(&contour, 5.0);
        let area: f32 = tris.chunks(3).map(|t| {
            cross2d(t[0], t[1], t[2]).abs() * 0.5
        }).sum();
        let expected = 10.0 * (100.0f32 * 100.0 + 100.0 * 100.0).sqrt();
        assert!((area - expected).abs() < 1.0, "area={area} expected≈{expected}");
    }

    // ── tessellate_stroke_ex: linecap / linejoin / dasharray ────────────────

    #[test]
    fn stroke_ex_butt_same_as_basic() {
        // tessellate_stroke_ex with butt caps and miter joins must match tessellate_stroke.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let params = StrokeParams { half_width: 5.0, ..StrokeParams::default() };
        let ex = tessellate_stroke_ex(&contour, &params);
        let basic = tessellate_stroke(&contour, 5.0);
        assert_eq!(ex.len(), basic.len(), "butt-miter should match basic stroke vert count");
    }

    #[test]
    fn stroke_ex_square_cap_longer() {
        // Square cap extends half_w past endpoint → more vertices than butt.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let butt = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0,
            linecap: StrokeLinecap::Butt,
            ..StrokeParams::default()
        });
        let square = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0,
            linecap: StrokeLinecap::Square,
            ..StrokeParams::default()
        });
        // Square cap adds 2 quads (start + end) = 12 extra vertices.
        assert_eq!(square.len(), butt.len() + 12, "square cap: 2×2 tris extra");
        // X-extent of square caps must be wider (< 0 and > 100).
        let xs: Vec<f32> = square.iter().map(|v| v[0]).collect();
        let min_x = xs.iter().cloned().fold(f32::INFINITY, f32::min);
        let max_x = xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(min_x < 0.0, "square cap start extends left, min_x={min_x}");
        assert!(max_x > 100.0, "square cap end extends right, max_x={max_x}");
    }

    #[test]
    fn stroke_ex_round_cap_vertices() {
        // Round cap emits 12 fan triangles per endpoint = 24 extra tris = 72 extra verts.
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let butt = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linecap: StrokeLinecap::Butt, ..StrokeParams::default()
        });
        let round = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linecap: StrokeLinecap::Round, ..StrokeParams::default()
        });
        assert!(round.len() > butt.len(), "round cap should produce more vertices");
    }

    #[test]
    fn stroke_ex_bevel_join_has_extra_triangle() {
        // Two-segment open path → 2 quads = 12 verts. A miter join (within the
        // limit) shares the outer miter point between the two quads, so it adds
        // NO extra geometry. A bevel join cannot share the point, so it fills the
        // outer wedge with exactly one extra triangle (+3 verts).
        let contour = vec![vec![[0.0f32, 0.0], [50.0, 0.0], [50.0, 50.0]]];
        let miter = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Miter, ..StrokeParams::default()
        });
        let bevel = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Bevel, ..StrokeParams::default()
        });
        assert_eq!(miter.len(), 12, "miter join shares the corner point, no extra tris");
        assert_eq!(bevel.len(), 12 + 3, "bevel join = 2 quads + 1 bevel triangle");
    }

    #[test]
    fn stroke_ex_round_join_has_extra_vertices() {
        let contour = vec![vec![[0.0f32, 0.0], [50.0, 0.0], [50.0, 50.0]]];
        let miter = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Miter, ..StrokeParams::default()
        });
        let round_join = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Round, ..StrokeParams::default()
        });
        assert!(round_join.len() > miter.len(), "round join adds arc triangles");
    }

    #[test]
    fn stroke_ex_miterlimit_falls_back_to_bevel() {
        // Very acute angle with tiny miterlimit should fall back to bevel (fewer vertices
        // than huge miterlimit, because miter at limit bevel = normal endpoint).
        let contour = vec![vec![[0.0f32, 50.0], [50.0, 50.0], [1.0, 50.0]]]; // near-reversal
        let _large_limit = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Miter, miterlimit: 100.0,
            ..StrokeParams::default()
        });
        let small_limit = tessellate_stroke_ex(&contour, &StrokeParams {
            half_width: 5.0, linejoin: StrokeLinejoin::Miter, miterlimit: 1.0,
            ..StrokeParams::default()
        });
        // With miterlimit=1.0 the miter collapses to bevel offset — still produces triangles.
        assert!(!small_limit.is_empty());
    }

    // ── apply_dash_pattern ──────────────────────────────────────────────────

    #[test]
    fn dash_empty_dasharray_returns_original() {
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        let result = apply_dash_pattern(&contour, &[], 0.0);
        assert_eq!(result, contour);
    }

    #[test]
    fn dash_simple_splits_line() {
        // dasharray=[20, 10]: 20px dash, 10px gap — on a 60px line gives 3 dashes.
        let contour = vec![vec![[0.0f32, 0.0], [60.0, 0.0]]];
        let result = apply_dash_pattern(&contour, &[20.0, 10.0], 0.0);
        assert_eq!(result.len(), 2, "60px / 30px cycle = 2 dashes, got {}", result.len());
    }

    #[test]
    fn dash_offset_shifts_pattern() {
        // dasharray=[10, 10], offset=10 → first dash starts at the gap position → one full dash only.
        let contour = vec![vec![[0.0f32, 0.0], [20.0, 0.0]]];
        let no_offset = apply_dash_pattern(&contour, &[10.0, 10.0], 0.0);
        let with_offset = apply_dash_pattern(&contour, &[10.0, 10.0], 10.0);
        // no_offset: gap then dash starting at 10, so 1 dash (10..20); with_offset: dash first (0..10).
        assert_eq!(no_offset.len(), 1);
        assert_eq!(with_offset.len(), 1);
    }

    #[test]
    fn dash_zero_width_returns_empty() {
        let contour = vec![vec![[0.0f32, 0.0], [100.0, 0.0]]];
        // All-zero dasharray: cycle = 0 → returns empty.
        let result = apply_dash_pattern(&contour, &[0.0, 0.0], 0.0);
        assert!(result.is_empty(), "zero cycle should produce no dashes");
    }

    #[test]
    fn dash_full_stroke_ex_pipeline() {
        // Full pipeline: dashed stroke via tessellate_stroke_ex produces triangles.
        let segs = parse_svg_path("M 0 0 H 100");
        let contours = flatten_path(&segs, 0.5);
        let dashed = tessellate_stroke_ex(&contours, &StrokeParams {
            half_width: 5.0,
            dasharray: vec![15.0, 5.0],
            ..StrokeParams::default()
        });
        assert!(!dashed.is_empty(), "dashed stroke should produce triangles");
        // Dashed stroke: 100px / 20px-cycle = 5 dashes × 6 verts each = 30 verts
        // (more segments than solid 1×6=6, but each covers only its dash length).
        let solid = tessellate_stroke_ex(&contours, &StrokeParams {
            half_width: 5.0,
            ..StrokeParams::default()
        });
        // Dashed has more vertex records (multiple short contours) than solid (one contour).
        assert!(dashed.len() > solid.len(), "dashed stroke has more tri vertices than solid");
        // But dashed covers less total area.
        let area_fn = |tris: &[[f32; 2]]| -> f32 {
            tris.chunks(3).map(|t| cross2d(t[0], t[1], t[2]).abs() * 0.5).sum()
        };
        assert!(area_fn(&dashed) < area_fn(&solid), "dashed covers less area than solid");
    }

    // ── Even-odd fill (BUG-245) ───────────────────────────────────────────────

    /// True if point `p` lies inside any triangle of a flat triangle list.
    fn covered_by(tris: &[[f32; 2]], p: [f32; 2]) -> bool {
        tris.chunks_exact(3).any(|t| point_in_triangle(p, t[0], t[1], t[2]))
    }

    /// A self-intersecting pentagram filled even-odd must leave its centre empty
    /// while the five arms stay covered. Nonzero (ear-clip) is *not* asked to.
    #[test]
    fn even_odd_pentagram_has_hollow_centre() {
        // 5 pentagram tips around (0,0), R=100, stepping by 2 vertices (144°).
        let cx = 0.0_f32;
        let cy = 0.0_f32;
        let r = 100.0_f32;
        let mut ring: Vec<[f32; 2]> = Vec::new();
        for i in 0..5 {
            let ang = -std::f32::consts::FRAC_PI_2 + (i as f32) * 4.0 * std::f32::consts::PI / 5.0;
            ring.push([cx + r * ang.cos(), cy + r * ang.sin()]);
        }
        let contours = vec![ring];
        let eo = tessellate_fill_even_odd(&contours);
        assert!(!eo.is_empty(), "even-odd pentagram must tessellate");
        // Centre is enclosed an even number of times → hole.
        assert!(!covered_by(&eo, [cx, cy]), "even-odd centre must be hollow");
        // A point on the top arm (just below the top tip, well outside the inner
        // pentagon) must be filled.
        assert!(covered_by(&eo, [cx, cy - 80.0]), "even-odd arm tip must be filled");
    }

    /// Concentric same-winding squares: even-odd alternates fill/hole/fill from
    /// outside in, whereas nonzero would fill the whole outer square solid.
    #[test]
    fn even_odd_concentric_squares_punch_ring() {
        let sq = |h: f32| -> Vec<[f32; 2]> {
            vec![[-h, -h], [h, -h], [h, h], [-h, h]]
        };
        let contours = vec![sq(80.0), sq(50.0), sq(26.0)];
        let eo = tessellate_fill_even_odd(&contours);
        assert!(!eo.is_empty(), "concentric squares must tessellate");
        // Band between outer(80) and middle(50) → filled.
        assert!(covered_by(&eo, [0.0, 65.0]), "outer ring must be filled");
        // Band between middle(50) and inner(26) → hole.
        assert!(!covered_by(&eo, [0.0, 38.0]), "middle ring must be a hole");
        // Innermost (<26) → filled again.
        assert!(covered_by(&eo, [0.0, 0.0]), "inner core must be filled");
    }

    /// A simple convex polygon (triangle) fills the same whether even-odd or
    /// nonzero — even-odd must not regress the non-self-intersecting case.
    #[test]
    fn even_odd_simple_triangle_is_filled() {
        let contours = vec![vec![[0.0_f32, 0.0], [100.0, 0.0], [50.0, 80.0]]];
        let eo = tessellate_fill_even_odd(&contours);
        assert!(covered_by(&eo, [50.0, 30.0]), "interior of a simple triangle is filled");
        assert!(!covered_by(&eo, [50.0, 90.0]), "point below the triangle is empty");
    }

    // ── Coverage rasterisation (BUG-247 / BUG-277 срез 12) ──────────────────

    /// Two triangles tiling the axis-aligned rect `[x0,x1) × [y0,y1)`.
    fn rect_soup(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<[f32; 2]> {
        vec![
            [x0, y0], [x1, y0], [x1, y1],
            [x0, y0], [x1, y1], [x0, y1],
        ]
    }

    /// Σ (площадь квада × покрытие) — должна сходиться к площади фигуры.
    fn coverage_area(q: &[CoverageVertex]) -> f32 {
        let mut area = 0.0;
        for t in q.chunks_exact(6) {
            let (x0, y0) = (t[0].pos[0], t[0].pos[1]);
            let (x1, y1) = (t[2].pos[0], t[2].pos[1]);
            area += (x1 - x0) * (y1 - y0) * t[0].cov;
        }
        area
    }

    #[test]
    fn coverage_quads_empty_input() {
        assert!(coverage_quads(&[]).is_empty());
        assert!(coverage_quads(&[[0.0, 0.0], [1.0, 0.0]]).is_empty(), "неполный треугольник");
    }

    #[test]
    fn coverage_quads_pixel_aligned_rect_is_opaque() {
        let q = coverage_quads(&rect_soup(10.0, 20.0, 14.0, 23.0));
        assert!(!q.is_empty());
        assert!(
            q.iter().all(|v| (v.cov - 1.0).abs() < 1e-6),
            "прямоугольник по границам пикселей не должен давать дробного покрытия"
        );
        assert!((coverage_area(&q) - 12.0).abs() < 1e-3, "площадь 4×3");
        // Срез 16: сплошная внутренность — ОДИН квад на всю фигуру, а не по
        // квадy на строку (до среза здесь было `3 * 6`).
        assert_eq!(q.len(), 6);
    }

    #[test]
    fn coverage_quads_half_pixel_offset_gives_half_coverage() {
        let q = coverage_quads(&rect_soup(10.5, 20.0, 13.5, 21.0));
        let left = q
            .chunks_exact(6)
            .find(|t| (t[0].pos[0] - 10.0).abs() < 1e-6)
            .expect("квад левого граничного пикселя");
        assert!(
            (left[0].cov - 0.5).abs() < 0.02,
            "полупокрытый пиксель кромки: {}",
            left[0].cov
        );
        assert!((coverage_area(&q) - 3.0).abs() < 1e-2, "площадь 3×1");
    }

    #[test]
    fn coverage_quads_diagonal_area_matches_triangle() {
        // Прямоугольный треугольник с катетами 20: площадь 200.
        let q = coverage_quads(&[[0.0, 0.0], [20.0, 0.0], [0.0, 20.0]]);
        let a = coverage_area(&q);
        assert!((a - 200.0).abs() < 4.0, "площадь по покрытию {a}, ожидалось ≈200");
        assert!(
            q.chunks_exact(6).any(|t| t[0].cov > 0.05 && t[0].cov < 0.95),
            "на диагонали обязаны быть дробные покрытия"
        );
    }

    #[test]
    fn coverage_quads_overlapping_soup_clamps_to_one() {
        // Два наложенных прямоугольника (как перекрытие на стыке штриха):
        // суммарное покрытие внутри не должно превысить 1.
        let mut soup = rect_soup(0.0, 0.0, 4.0, 4.0);
        soup.extend(rect_soup(2.0, 0.0, 6.0, 4.0));
        let q = coverage_quads(&soup);
        assert!(q.iter().all(|v| v.cov <= 1.0 + 1e-6));
        assert!((coverage_area(&q) - 24.0).abs() < 1e-2, "объединение 6×4");
    }

    // ── Вертикальная склейка квадов покрытия (BUG-405 срез 16) ──────────────

    /// КОПИЯ [`coverage_quads`] с прежней укладкой — по квадy на пиксельную
    /// строку. Эталон для склейки: сравнивать склеенный выход не с чем, кроме
    /// того выхода, который давала прежняя редакция, а вывести её из нынешней
    /// нельзя — она и есть то, что изменилось.
    fn coverage_quads_per_row(tris: &[[f32; 2]]) -> Vec<CoverageVertex> {
        let ntri = tris.len() / 3;
        if ntri == 0 {
            return Vec::new();
        }
        let (mut minx, mut miny) = (f32::INFINITY, f32::INFINITY);
        let (mut maxx, mut maxy) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for p in &tris[..ntri * 3] {
            if !p[0].is_finite() || !p[1].is_finite() {
                return raw_coverage(tris);
            }
            minx = minx.min(p[0]);
            miny = miny.min(p[1]);
            maxx = maxx.max(p[0]);
            maxy = maxy.max(p[1]);
        }
        let x0 = minx.floor() as i64;
        let y0 = miny.floor() as i64;
        let w = (maxx.ceil() as i64 - x0).max(0) as u64;
        let h = (maxy.ceil() as i64 - y0).max(0) as u64;
        if w == 0 || h == 0 || w * h > COVERAGE_MAX_AREA {
            return raw_coverage(tris);
        }
        let (w, h) = (w as usize, h as usize);
        let (x0f, y0f) = (x0 as f32, y0 as f32);
        let mut starts: Vec<Vec<u32>> = vec![Vec::new(); h];
        let mut tri_bot: Vec<f32> = Vec::with_capacity(ntri);
        for i in 0..ntri {
            let (a, b, c) = (tris[i * 3], tris[i * 3 + 1], tris[i * 3 + 2]);
            let top = a[1].min(b[1]).min(c[1]);
            let bot = a[1].max(b[1]).max(c[1]);
            tri_bot.push(bot);
            let r = ((top.floor() - y0f) as i64).clamp(0, h as i64 - 1) as usize;
            starts[r].push(i as u32);
        }
        let mut out: Vec<CoverageVertex> = Vec::new();
        let mut active: Vec<u32> = Vec::new();
        let mut part = vec![0.0_f32; w];
        let mut run = vec![0.0_f32; w + 1];
        let mut cov = vec![0.0_f32; w];
        let wgt = 1.0 / COVERAGE_SUBS as f32;
        let mut runs: Vec<CoverageRun> = Vec::new();
        for (r, row_starts) in starts.iter_mut().enumerate() {
            active.append(row_starts);
            let row_top = y0f + r as f32;
            active.retain(|&i| tri_bot[i as usize] > row_top);
            if active.is_empty() {
                continue;
            }
            part[..].fill(0.0);
            run[..].fill(0.0);
            for s in 0..COVERAGE_SUBS {
                let ys = row_top + (s as f32 + 0.5) * wgt;
                for &i in &active {
                    let i = i as usize;
                    if let Some((xa, xb)) = triangle_span(&tris[i * 3..i * 3 + 3], ys) {
                        add_span(&mut part, &mut run, x0f, w, xa, xb, wgt);
                    }
                }
            }
            let mut running = 0.0_f32;
            for ((c, p), d) in cov.iter_mut().zip(part.iter()).zip(run.iter()) {
                running += *d;
                *c = (*p + running).clamp(0.0, 1.0);
            }
            runs.clear();
            collect_row_runs(&cov, &mut runs);
            emit_block_quads(&runs, x0f, row_top, 1.0, &mut out);
        }
        out
    }

    /// Карта «пиксель → покрытие», собранная из квадов. Координаты квадов целые
    /// (границы пикселей), поэтому карта восстанавливается точно, и сравнение
    /// двух карт — побитовое.
    fn coverage_map(q: &[CoverageVertex]) -> std::collections::HashMap<(i32, i32), u32> {
        let mut map = std::collections::HashMap::new();
        for t in q.chunks_exact(6) {
            let (xa, ya) = (t[0].pos[0], t[0].pos[1]);
            let (xb, yb) = (t[2].pos[0], t[2].pos[1]);
            assert_eq!(xa.fract(), 0.0, "квад обязан стоять по границе пикселя");
            assert_eq!(ya.fract(), 0.0, "квад обязан стоять по границе пикселя");
            for y in (yb as i32 - (yb - ya) as i32)..(yb as i32) {
                for x in (xb as i32 - (xb - xa) as i32)..(xb as i32) {
                    let slot = map.entry((x, y)).or_insert(0_u32);
                    // Суммируем БИТЫ покрытия: пиксель обязан прийти из ровно
                    // одного квада, поэтому сумма = само значение, а наложение
                    // (которого быть не должно) даст расхождение.
                    *slot += t[0].cov.to_bits();
                }
            }
        }
        map
    }

    /// Псевдослучайный генератор для наборов треугольников — свой LCG, чтобы
    /// не тянуть зависимость (та же схема, что у гейтов среза 15).
    struct Lcg(u64);

    impl Lcg {
        fn next_f32(&mut self, lo: f32, hi: f32) -> f32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let u = ((self.0 >> 33) as f32) / ((1_u64 << 31) as f32);
            lo + u * (hi - lo)
        }
    }

    #[test]
    fn block_merge_matches_per_row_coverage_on_random_soups() {
        let mut rng = Lcg(0x5eed_1234);
        let mut merged_total = 0usize;
        let mut per_row_total = 0usize;
        for case in 0..200 {
            let ntri = 1 + (case % 4);
            let mut soup = Vec::new();
            for _ in 0..ntri {
                for _ in 0..3 {
                    soup.push([rng.next_f32(-2.0, 24.0), rng.next_f32(-2.0, 24.0)]);
                }
            }
            let merged = coverage_quads(&soup);
            let per_row = coverage_quads_per_row(&soup);
            assert_eq!(
                coverage_map(&merged),
                coverage_map(&per_row),
                "набор {case}: склейка изменила покрытие пикселей"
            );
            merged_total += merged.len();
            per_row_total += per_row.len();
        }
        // Случайные треугольники почти не дают одинаковых строк — выигрыш здесь
        // не проверяется (его предмет — прямые участки, см.
        // `block_merge_collapses_straight_bar`), но склейка не имеет права и
        // ДОБАВИТЬ вершин.
        assert!(
            merged_total <= per_row_total,
            "склейка добавила вершин: {merged_total} против {per_row_total}"
        );
    }

    #[test]
    fn block_merge_keeps_empty_rows_empty() {
        // Две полосы, разделённые пустой строкой: склейка не имеет права
        // накрыть разрыв одним квадом — иначе фигура «слипнется» по вертикали.
        let mut soup = rect_soup(0.0, 0.0, 4.0, 1.0);
        soup.extend(rect_soup(0.0, 2.0, 4.0, 3.0));
        let q = coverage_quads(&soup);
        let map = coverage_map(&q);
        assert!(map.contains_key(&(0, 0)), "верхняя полоса");
        assert!(map.contains_key(&(0, 2)), "нижняя полоса");
        assert!(!map.contains_key(&(0, 1)), "разрыв обязан остаться пустым");
        assert_eq!(q.len(), 2 * 6, "две полосы — два квада, склейки через разрыв нет");
    }

    #[test]
    fn block_merge_collapses_straight_bar() {
        // Вертикальный штрих иконки: 20 одинаковых строк дают один квад.
        let q = coverage_quads(&rect_soup(3.0, 0.0, 5.0, 20.0));
        assert_eq!(q.len(), 6, "20 одинаковых строк — один квад");
        assert!((coverage_area(&q) - 40.0).abs() < 1e-3, "площадь 2×20");
    }
}
