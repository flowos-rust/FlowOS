//! A tiny software renderer over an in-memory back buffer.
//!
//! Everything is drawn into RAM first (pixels as `0x00RRGGBB`) and copied
//! to the real framebuffer in one pass, so the screen never shows a
//! half-drawn desktop and alpha blending can read what is underneath.
//! Integer math only: no allocator, no floating point needed.
//!
//! The modern-glass look is real compositing, not a picture: panels copy
//! what is underneath them, box-blur it twice in a scratch buffer, boost
//! its saturation a little (vibrancy), and composite it back through an
//! anti-aliased rounded mask with a tint and a specular edge. Shapes get
//! their anti-aliasing from a signed-distance coverage test, so corners
//! and circles stay smooth at any radius.

use core::cell::Cell;

use crate::font::{Font, Glyph};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u8, pub u8, pub u8);

impl Color {
    pub const fn hex(v: u32) -> Self {
        Color((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    fn pack(self) -> u32 {
        ((self.0 as u32) << 16) | ((self.1 as u32) << 8) | self.2 as u32
    }
    fn unpack(p: u32) -> Self {
        Color((p >> 16) as u8, (p >> 8) as u8, p as u8)
    }
    /// Linear interpolation; `t` is 0..=255.
    pub fn lerp(self, other: Color, t: u32) -> Color {
        let t = t.min(255) as i32;
        let mix = |a: u8, b: u8| (a as i32 + (b as i32 - a as i32) * t / 255) as u8;
        Color(
            mix(self.0, other.0),
            mix(self.1, other.1),
            mix(self.2, other.2),
        )
    }
    /// Push colours away from grey a little -- the "vibrancy" that stops
    /// blurred glass from looking like flat fog.
    fn saturated(self) -> Color {
        let avg = (self.0 as i32 + self.1 as i32 + self.2 as i32) / 3;
        let f = |c: u8| (avg + (c as i32 - avg) * 4 / 3).clamp(0, 255) as u8;
        Color(f(self.0), f(self.1), f(self.2))
    }
}

/// Integer square root (floor), Newton from above.
fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Coverage 0..=255 from a signed distance in doubled pixels:
/// a pixel centre half a pixel inside the edge is fully covered.
fn coverage(signed_doubled: i64) -> u32 {
    ((1 - signed_doubled) * 255 / 2).clamp(0, 255) as u32
}

pub struct Canvas {
    pub pixels: *mut u32,
    scratch: *mut u32,
    tmp: *mut u32,
    backdrop: *mut u32,
    backdrop_key: Cell<i64>,
    base: *mut u32,
    base_key: Cell<i32>,
    patch_at: Cell<(i32, i32, bool)>,
    clip: Cell<Option<(i32, i32, i32, i32)>>,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    /// # Safety
    /// Every buffer must point to at least `width * height` writable `u32`s.
    pub unsafe fn new(
        pixels: *mut u32,
        scratch: *mut u32,
        tmp: *mut u32,
        backdrop: *mut u32,
        base: *mut u32,
        width: i32,
        height: i32,
    ) -> Self {
        Canvas {
            pixels,
            scratch,
            tmp,
            backdrop,
            backdrop_key: Cell::new(-1),
            base,
            base_key: Cell::new(-1),
            patch_at: Cell::new((0, 0, false)),
            clip: Cell::new(None),
            width,
            height,
        }
    }

    #[inline]
    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height
            || self.clip.get().is_some_and(|(l, t, r, b)| x < l || y < t || x >= r || y >= b)
        {
            None
        } else {
            Some((y * self.width + x) as usize)
        }
    }

    #[inline]
    fn at(&self, x: i32, y: i32) -> Option<*mut u32> {
        self.index(x, y).map(|i| unsafe { self.pixels.add(i) })
    }

    /// The static desktop (wallpaper, glass, blur) only changes when the
    /// clock minute does, so it is rendered once per key and blitted
    /// back on every keystroke instead of re-blurring the whole screen.
    pub fn save_backdrop(&self, key: i64) {
        let n = (self.width * self.height) as usize;
        unsafe { core::ptr::copy_nonoverlapping(self.pixels, self.backdrop, n) };
        self.backdrop_key.set(key);
    }

    pub fn restore_backdrop(&self, key: i64) -> bool {
        if self.backdrop_key.get() != key {
            return false;
        }
        let n = (self.width * self.height) as usize;
        unsafe { core::ptr::copy_nonoverlapping(self.backdrop, self.pixels, n) };
        true
    }

    /// The desktop under the window (wallpaper and widgets) cached
    /// separately, so moving the window never repaints the wallpaper
    /// or re-blurs the widgets -- only the window itself is redrawn.
    pub fn save_base(&self, key: i32) {
        let n = (self.width * self.height) as usize;
        unsafe { core::ptr::copy_nonoverlapping(self.pixels, self.base, n) };
        self.base_key.set(key);
    }

    pub fn restore_base(&self, key: i32) -> bool {
        if self.base_key.get() != key {
            return false;
        }
        let n = (self.width * self.height) as usize;
        unsafe { core::ptr::copy_nonoverlapping(self.base, self.pixels, n) };
        true
    }

    /// The pixels under the pointer, kept at the head of `tmp`
    /// (blur scratch, dead once a frame is drawn).  Moving the
    /// mouse then costs this 22x28 patch, not a whole glass
    /// desktop redrawn and re-blurred for every packet.
    pub fn save_cursor_patch(&self, x: i32, y: i32) {
        for row in 0..28i32 {
            for col in 0..22i32 {
                let v = self
                    .index(x + col, y + row)
                    .map_or(0, |i| unsafe { *self.pixels.add(i) });
                unsafe { *self.tmp.add((row * 22 + col) as usize) = v };
            }
        }
        self.patch_at.set((x, y, true));
    }

    pub fn restore_cursor_patch(&self) -> bool {
        let (x, y, valid) = self.patch_at.get();
        if !valid {
            return false;
        }
        for row in 0..28i32 {
            for col in 0..22i32 {
                if let Some(i) = self.index(x + col, y + row) {
                    unsafe { *self.pixels.add(i) = *self.tmp.add((row * 22 + col) as usize) };
                }
            }
        }
        self.patch_at.set((x, y, false));
        true
    }

    /// Confine ordinary drawing to one rectangle (a program
    /// window's client area, so a control a resize left partly
    /// outside is cut there, never painted over the desktop), or
    /// clear it with `None`.  Backdrop saves are whole-screen copies
    /// and are never made under a clip.
    pub fn set_clip(&self, clip: Option<(i32, i32, i32, i32)>) {
        self.clip.set(clip);
    }

    pub fn pixel(&self, x: i32, y: i32, color: Color) {
        if let Some(p) = self.at(x, y) {
            unsafe { *p = color.pack() }
        }
    }

    /// Alpha-blend `color` over what is already there. `alpha` 0..=255.
    pub fn blend(&self, x: i32, y: i32, color: Color, alpha: u32) {
        if alpha == 0 {
            return;
        }
        if alpha >= 255 {
            return self.pixel(x, y, color);
        }
        if let Some(p) = self.at(x, y) {
            let dst = unsafe { *p };
            let a = alpha as i32;
            let mix = |s: u8, d: u32| (d as i32 + (s as i32 - d as i32) * a / 255) as u32;
            let r = mix(color.0, (dst >> 16) & 0xff);
            let g = mix(color.1, (dst >> 8) & 0xff);
            let b = mix(color.2, dst & 0xff);
            unsafe { *p = (r << 16) | (g << 8) | b }
        }
    }

    pub fn fill_rect(&self, x: i32, y: i32, w: i32, h: i32, color: Color) {
        self.rect_alpha(x, y, w, h, color, 255);
    }

    pub fn rect_alpha(&self, x: i32, y: i32, w: i32, h: i32, color: Color, alpha: u32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.blend(xx, yy, color, alpha);
            }
        }
    }

    /// Vertical gradient inside a rectangle.
    pub fn gradient_rect(&self, x: i32, y: i32, w: i32, h: i32, top: Color, bottom: Color) {
        if h <= 0 {
            return;
        }
        for row in 0..h {
            let color = top.lerp(bottom, (row * 255 / h.max(1)) as u32);
            for xx in x..x + w {
                self.pixel(xx, y + row, color);
            }
        }
    }

    // ---- anti-aliased shapes (signed distance) ---------------------------

    fn rounded_distance(&self, px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, r: i32) -> i64 {
        let r = r.min(w / 2).min(h / 2).max(0);
        // Doubled coordinates, pixel centres, so halves stay exact.
        let qx = ((2 * px + 1 - (2 * x + w)).abs() - (w - 2 * r)).max(0) as i64;
        let qy = ((2 * py + 1 - (2 * y + h)).abs() - (h - 2 * r)).max(0) as i64;
        let dist = if qx == 0 || qy == 0 {
            qx + qy
        } else {
            isqrt(qx * qx + qy * qy)
        };
        dist - 2 * r as i64
    }

    fn rounded_coverage(&self, px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, r: i32) -> u32 {
        coverage(self.rounded_distance(px, py, x, y, w, h, r))
    }

    /// One clipped row span, no per-pixel bounds or distance work:
    /// the interior of a rounded shape is most of its pixels, and
    /// paying signed-distance for them made a frame take seconds
    /// in QEMU TCG.
    fn blend_span(&self, x0: i32, x1: i32, y: i32, color: Color, alpha: u32) {
        if y < 0 || y >= self.height || alpha == 0 {
            return;
        }
        let (mut x0, mut x1) = (x0.max(0), x1.min(self.width));
        if let Some((l, t, r, b)) = self.clip.get() {
            if y < t || y >= b { return; }
            x0 = x0.max(l); x1 = x1.min(r);
        }
        if x0 >= x1 {
            return;
        }
        let at = unsafe { self.pixels.add((y * self.width + x0) as usize) };
        if alpha >= 255 {
            for i in 0..(x1 - x0) as usize {
                unsafe { *at.add(i) = color.pack() };
            }
            return;
        }
        let a = alpha as i32;
        for i in 0..(x1 - x0) as usize {
            let dst = unsafe { *at.add(i) };
            let mix = |s: u8, d: u32| (d as i32 + (s as i32 - d as i32) * a / 255) as u32;
            unsafe {
                *at.add(i) = (mix(color.0, dst >> 16 & 255) << 16)
                    | (mix(color.1, dst >> 8 & 255) << 8)
                    | mix(color.2, dst & 255)
            };
        }
    }

    fn rounded_rows(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        alpha: u32,
        colour: &dyn Fn(i32) -> Color,
    ) {
        let r = radius.min(w / 2).min(h / 2).max(0);
        for py in y - 1..y + h + 1 {
            let color = colour(py);
            if py >= y + r && py < y + h - r {
                self.blend_span(x + 1, x + w - 1, py, color, alpha);
                for px in [x - 1, x, x + w - 1, x + w] {
                    let cov = self.rounded_coverage(px, py, x, y, w, h, radius);
                    if cov > 0 {
                        self.blend(px, py, color, alpha * cov / 255);
                    }
                }
            } else if py >= y && py < y + h {
                // Corner rows: exact coverage at the corners, a span between.
                self.blend_span(x + r, x + w - r, py, color, alpha);
                for px in (x - 1..x + r).chain(x + w - r..x + w + 1) {
                    let cov = self.rounded_coverage(px, py, x, y, w, h, radius);
                    if cov > 0 {
                        self.blend(px, py, color, alpha * cov / 255);
                    }
                }
            } else {
                for px in x - 1..x + w + 1 {
                    let cov = self.rounded_coverage(px, py, x, y, w, h, radius);
                    if cov > 0 {
                        self.blend(px, py, color, alpha * cov / 255);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rounded_rect(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: Color,
        alpha: u32,
    ) {
        self.rounded_rows(x, y, w, h, radius, alpha, &|_| color);
    }

    /// A one-pixel rounded outline -- the bright rim on glass.
    #[allow(clippy::too_many_arguments)]
    pub fn rounded_stroke(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: Color,
        alpha: u32,
    ) {
        // A stroke is only its border; never scan the interior.
        let r = radius.min(w / 2).min(h / 2).max(0);
        for py in y - 1..y + h + 1 {
            let middle = py >= y + r && py < y + h - r;
            let xs: &[core::ops::Range<i32>] = if middle {
                &[x - 1..x + 3, x + w - 3..x + w + 1]
            } else {
                &[x - 1..x + w + 1]
            };
            for px in xs.iter().cloned().flatten() {
                let outer = self.rounded_coverage(px, py, x, y, w, h, radius);
                if outer == 0 {
                    continue;
                }
                let inner =
                    self.rounded_coverage(px, py, x + 1, y + 1, w - 2, h - 2, (radius - 1).max(0));
                let cov = outer.saturating_sub(inner);
                if cov > 0 {
                    self.blend(px, py, color, alpha * cov / 255);
                }
            }
        }
    }

    /// Rounded rectangle with a vertical gradient (icons, buttons).
    #[allow(clippy::too_many_arguments)]
    pub fn rounded_gradient(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        top: Color,
        bottom: Color,
    ) {
        self.rounded_gradient_alpha(x, y, w, h, radius, top, bottom, 255);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rounded_gradient_alpha(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        top: Color,
        bottom: Color,
        alpha: u32,
    ) {
        self.rounded_rows(x, y, w, h, radius, alpha, &|py| {
            top.lerp(bottom, ((py - y).clamp(0, h) * 255 / h.max(1)) as u32)
        });
    }

    pub fn circle(&self, cx: i32, cy: i32, radius: i32, color: Color, alpha: u32) {
        for y in cy - radius - 1..=cy + radius + 1 {
            for x in cx - radius - 1..=cx + radius + 1 {
                let dx = (2 * x + 1 - 2 * cx) as i64;
                let dy = (2 * y + 1 - 2 * cy) as i64;
                let cov = coverage(isqrt(dx * dx + dy * dy) - 2 * radius as i64);
                if cov > 0 {
                    self.blend(x, y, color, alpha * cov / 255);
                }
            }
        }
    }

    /// Soft elliptical glow with a squared falloff, so colour pools in
    /// the middle and feathers out instead of ending in a visible disc.
    #[allow(clippy::too_many_arguments)]
    pub fn glow_ellipse(&self, cx: i32, cy: i32, rx: i32, ry: i32, color: Color, alpha: u32) {
        if rx <= 0 || ry <= 0 {
            return;
        }
        for y in (cy - ry).max(0)..=(cy + ry).min(self.height - 1) {
            let dy = (y - cy) as i64;
            for x in (cx - rx).max(0)..=(cx + rx).min(self.width - 1) {
                let dx = (x - cx) as i64;
                // Normalised distance squared, 0..=1024 inside the ellipse.
                let d = dx * dx * 1024 / (rx as i64 * rx as i64)
                    + dy * dy * 1024 / (ry as i64 * ry as i64);
                if d < 1024 {
                    let f = 1024 - d;
                    let a = alpha as i64 * f * f / (1024 * 1024);
                    if a > 0 {
                        self.blend(x, y, color, a as u32);
                    }
                }
            }
        }
    }

    pub fn ring(&self, cx: i32, cy: i32, radius: i32, thickness: i32, color: Color, alpha: u32) {
        for y in cy - radius - 1..=cy + radius + 1 {
            for x in cx - radius - 1..=cx + radius + 1 {
                let dx = (2 * x + 1 - 2 * cx) as i64;
                let dy = (2 * y + 1 - 2 * cy) as i64;
                let d = isqrt(dx * dx + dy * dy);
                let outer = coverage(d - 2 * radius as i64);
                let inner = coverage(d - 2 * (radius - thickness).max(0) as i64);
                let cov = outer.saturating_sub(inner);
                if cov > 0 {
                    self.blend(x, y, color, alpha * cov / 255);
                }
            }
        }
    }

    // Renderer API kept for the next icons; the v1 dock needs no ellipses.
    #[allow(dead_code)]
    fn ellipse_coverage(&self, px: i32, py: i32, cx: i32, cy: i32, rx: i32, ry: i32) -> u32 {
        if rx <= 0 || ry <= 0 {
            return 0;
        }
        let qx = (2 * px + 1 - 2 * cx) as i64 * 1024 / (2 * rx as i64);
        let qy = (2 * py + 1 - 2 * cy) as i64 * 1024 / (2 * ry as i64);
        let d = isqrt(qx * qx + qy * qy); // 1024 on the edge
        coverage(-(1024 - d) * 2 * rx.min(ry) as i64 / 1024)
    }

    #[allow(dead_code)]
    pub fn ellipse(&self, cx: i32, cy: i32, rx: i32, ry: i32, color: Color, alpha: u32) {
        for y in cy - ry - 1..=cy + ry + 1 {
            for x in cx - rx - 1..=cx + rx + 1 {
                let cov = self.ellipse_coverage(x, y, cx, cy, rx, ry);
                if cov > 0 {
                    self.blend(x, y, color, alpha * cov / 255);
                }
            }
        }
    }

    /// Elliptical outline -- globe meridians and the like.
    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub fn ellipse_ring(
        &self,
        cx: i32,
        cy: i32,
        rx: i32,
        ry: i32,
        thickness: i32,
        color: Color,
        alpha: u32,
    ) {
        for y in cy - ry - 1..=cy + ry + 1 {
            for x in cx - rx - 1..=cx + rx + 1 {
                let cov = self.ellipse_coverage(x, y, cx, cy, rx, ry).saturating_sub(
                    self.ellipse_coverage(
                        x,
                        y,
                        cx,
                        cy,
                        (rx - thickness).max(1),
                        (ry - thickness).max(1),
                    ),
                );
                if cov > 0 {
                    self.blend(x, y, color, alpha * cov / 255);
                }
            }
        }
    }

    /// The top half of a ring, trimmed to a fan -- wifi arcs, dials.
    pub fn arc_up(&self, cx: i32, cy: i32, radius: i32, thickness: i32, color: Color, alpha: u32) {
        for y in cy - radius - 1..=cy {
            for x in cx - radius - 1..=cx + radius + 1 {
                // Keep roughly the middle 100 degrees.
                if (x - cx).abs() * 2 > (cy - y) * 5 + radius * 2 {
                    continue;
                }
                let dx = (2 * x + 1 - 2 * cx) as i64;
                let dy = (2 * y + 1 - 2 * cy) as i64;
                let d = isqrt(dx * dx + dy * dy);
                let cov = coverage(d - 2 * radius as i64)
                    .saturating_sub(coverage(d - 2 * (radius - thickness).max(0) as i64));
                if cov > 0 {
                    self.blend(x, y, color, alpha * cov / 255);
                }
            }
        }
    }

    /// Thick line, drawn as anti-aliased circles along the segment.
    #[allow(clippy::too_many_arguments)]
    pub fn line(
        &self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        thickness: i32,
        color: Color,
        alpha: u32,
    ) {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1) * 2;
        for i in 0..=steps {
            let x = x0 + (x1 - x0) * i / steps;
            let y = y0 + (y1 - y0) * i / steps;
            self.circle(x, y, (thickness / 2).max(1), color, alpha);
        }
    }

    /// Filled triangle via barycentric sign tests (pointer arrow).
    pub fn triangle(&self, a: (i32, i32), b: (i32, i32), c: (i32, i32), color: Color, alpha: u32) {
        let min_x = a.0.min(b.0).min(c.0);
        let max_x = a.0.max(b.0).max(c.0);
        let min_y = a.1.min(b.1).min(c.1);
        let max_y = a.1.max(b.1).max(c.1);
        let edge = |p: (i32, i32), q: (i32, i32), x: i32, y: i32| {
            (x - p.0) * (q.1 - p.1) - (y - p.1) * (q.0 - p.0)
        };
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let (d1, d2, d3) = (edge(a, b, x, y), edge(b, c, x, y), edge(c, a, x, y));
                if (d1 >= 0 && d2 >= 0 && d3 >= 0) || (d1 <= 0 && d2 <= 0 && d3 <= 0) {
                    self.blend(x, y, color, alpha);
                }
            }
        }
    }

    /// The Flow OS identity, original and drawn in code at any size:
    /// a plain sea wave, the one the author asked for by pointing at
    /// the wave reaction on his own words (2026-12-13) -- not the
    /// glass abstraction before it, and no letter.  A fat blue crest
    /// curls over to the right and breaks into thick white foam with
    /// scalloped drips and spray, a hollow barrel under the curl, and
    /// a second, darker sea in front with its own white wavy crest,
    /// all on a deep navy tile so the foam reads at a glance.  No
    /// emoji artwork is copied or embedded: two Catmull-Rom outlines
    /// are tested per pixel, the true distance to the outer slope,
    /// the inner curl and the far surface shades the water, and the
    /// foam is a union of circles laid along the crest, clipped by
    /// the wave itself.  One shared implementation, so v1 and the
    /// kernel can never drift apart.
    pub fn flow_mark(&self, x: i32, y: i32, s: i32) {
        if s <= 0 {
            return;
        }
        // Outlines in thousandths of the icon.  The wave: the sea
        // coming in low from the left, a steep back, the crest
        // curling over and down to its tip, the inner curl and the
        // concave face, the trough and far surface, then well past
        // the bottom so the water fills the tile.  In front of it, a
        // lower sea whose wavy top carries the second foam line.
        const WAVE: [(i32, i32); 20] = [
            (-60, 705),
            (55, 650),
            (115, 505),
            (205, 325),
            (348, 178),
            (542, 96),
            (725, 104),
            (862, 196),
            (928, 342),
            (888, 482),
            (802, 535),
            (798, 395),
            (728, 320),
            (635, 365),
            (580, 505),
            (635, 635),
            (795, 698),
            (1060, 658),
            (1060, 1060),
            (-60, 1060),
        ];
        const SEA: [(i32, i32); 10] = [
            (-40, 842),
            (120, 802),
            (285, 844),
            (455, 800),
            (625, 844),
            (795, 802),
            (945, 840),
            (1040, 812),
            (1040, 1060),
            (-40, 1060),
        ];
        // Foam: circles on the crest edge, tapering in where the
        // crest starts to break and wrapping the tip, plus the
        // scallops that drip from it into the blue.  Clipped by the
        // wave, so the silhouette stays the wave's own.
        const FOAM: [(i32, i32, i32); 21] = [
            (264, 260, 23),
            (304, 216, 34),
            (372, 168, 47),
            (470, 126, 57),
            (578, 104, 64),
            (688, 104, 67),
            (788, 134, 63),
            (864, 202, 59),
            (912, 298, 55),
            (916, 402, 52),
            (875, 482, 50),
            (822, 525, 44),
            (802, 458, 37),
            (800, 398, 29),
            (438, 192, 37),
            (545, 166, 43),
            (658, 165, 45),
            (768, 190, 43),
            (850, 258, 41),
            (872, 360, 39),
            (845, 455, 36),
        ];
        // Spray thrown off the tip into the barrel.
        const SPRAY: [(i32, i32, i32); 3] = [(736, 468, 11), (694, 544, 8), (762, 574, 7)];

        const PER: usize = 6; // spline samples per control segment
        fn spline(points: &[(i32, i32)], outline: &mut [(i32, i32)]) {
            for i in 0..points.len() {
                let p = [
                    points[(i + points.len() - 1) % points.len()],
                    points[i],
                    points[(i + 1) % points.len()],
                    points[(i + 2) % points.len()],
                ];
                for j in 0..PER {
                    let j = j as i64;
                    let d = PER as i64;
                    let curve = |v: [i64; 4]| {
                        ((2 * v[1] * d * d * d
                            + (-v[0] + v[2]) * j * d * d
                            + (2 * v[0] - 5 * v[1] + 4 * v[2] - v[3]) * j * j * d
                            + (-v[0] + 3 * v[1] - 3 * v[2] + v[3]) * j * j * j)
                            / (2 * d * d * d)) as i32
                    };
                    outline[i * PER + j as usize] =
                        (curve(p.map(|q| q.0 as i64)), curve(p.map(|q| q.1 as i64)));
                }
            }
        }
        // Inside, and the distance to each named part of the edge
        // (control segments split at `cuts`) and to the nearest edge
        // of all.  Squared distances in the loop, roots at the end.
        fn shape(
            outline: &[(i32, i32)],
            cuts: [usize; 3],
            px: i32,
            py: i32,
        ) -> (bool, i32, i32, i32, i32) {
            let mut inside = false;
            let mut best = [i64::MAX; 4];
            for i in 0..outline.len() {
                let a = outline[i];
                let b = outline[(i + 1) % outline.len()];
                if (a.1 > py) != (b.1 > py) {
                    let dy = (b.1 - a.1) as i64;
                    let lhs = (px - a.0) as i64 * dy;
                    let rhs = (b.0 - a.0) as i64 * (py - a.1) as i64;
                    if (dy > 0 && lhs < rhs) || (dy < 0 && lhs > rhs) {
                        inside = !inside;
                    }
                }
                let (ex, ey) = ((b.0 - a.0) as i64, (b.1 - a.1) as i64);
                let length = ex * ex + ey * ey;
                let t = if length == 0 {
                    0
                } else {
                    (((px - a.0) as i64 * ex + (py - a.1) as i64 * ey) * 1024 / length)
                        .clamp(0, 1024)
                };
                let dx = (px - a.0) as i64 - ex * t / 1024;
                let dy = (py - a.1) as i64 - ey * t / 1024;
                let d2 = dx * dx + dy * dy;
                best[3] = best[3].min(d2);
                let segment = i / PER;
                if segment < cuts[2] {
                    let part = if segment < cuts[0] {
                        0
                    } else if segment < cuts[1] {
                        1
                    } else {
                        2
                    };
                    best[part] = best[part].min(d2);
                }
            }
            (
                inside,
                isqrt(best[0]) as i32,
                isqrt(best[1]) as i32,
                isqrt(best[2]) as i32,
                isqrt(best[3]) as i32,
            )
        }
        let mut wave_outline = [(0i32, 0i32); 20 * PER];
        spline(&WAVE, &mut wave_outline);
        let mut sea_outline = [(0i32, 0i32); 10 * PER];
        spline(&SEA, &mut sea_outline);

        // Shading pieces, all in 0..=255: anti-aliased coverage from
        // a signed distance (thousandths, so a pixel is 1000/s), a
        // squared falloff from an edge, a soft band at a given
        // distance from one, a soft pool of light, and colour ramps.
        let cover = |signed: i32| -> i32 { ((500 - signed * s) * 255 / 1000).clamp(0, 255) };
        let falloff = |d: i32, range: i32| -> i32 {
            let f = (255 - d * 255 / range.max(1)).clamp(0, 255);
            f * f / 255
        };
        let band = |d: i32, centre: i32, width: i32| -> i32 {
            let z = (d - centre).abs() * 255 / (width * 2).max(1);
            if z >= 255 {
                0
            } else {
                255 - z * z / 255
            }
        };
        let pool = |px: i32, py: i32, cx: i32, cy: i32, rx: i32, ry: i32| -> i32 {
            let dx = (px - cx) as i64;
            let dy = (py - cy) as i64;
            let q =
                dx * dx * 255 / (rx as i64 * rx as i64) + dy * dy * 255 / (ry as i64 * ry as i64);
            if q >= 510 {
                0
            } else {
                ((510 - q) * (510 - q) / 1020) as i32
            }
        };
        let ramp = |t: i32, stops: &[(i32, u32)]| -> Color {
            let t = t.clamp(0, 1000);
            for pair in stops.windows(2) {
                let (a, ca) = pair[0];
                let (b, cb) = pair[1];
                if t <= b {
                    return Color::hex(ca)
                        .lerp(Color::hex(cb), ((t - a) * 255 / (b - a).max(1)) as u32);
                }
            }
            Color::hex(stops[stops.len() - 1].1)
        };
        let mix = |c: Color, other: Color, t: i32| c.lerp(other, t.clamp(0, 255) as u32);
        // Signed distance to a union of circles, shifted down by
        // `drop` for the foam's own shadow on the water.
        let circles = |list: &[(i32, i32, i32)], px: i32, py: i32, drop: i32| -> i32 {
            list.iter()
                .map(|&(cx, cy, r)| {
                    let dx = (px - cx) as i64;
                    let dy = (py - drop - cy) as i64;
                    isqrt(dx * dx + dy * dy) as i32 - r
                })
                .min()
                .unwrap_or(i32::MAX)
        };

        // Optical sizing: thin foam all but vanishes under point
        // sampling at menu-bar size, so it grows a little as the
        // icon shrinks (nothing at 512, twenty thousandths at
        // 20) and the spray drops out entirely.
        let hint = 400 / s;
        let radius = s * 23 / 100;
        for py in y..y + s {
            for px in x..x + s {
                let cov = self.rounded_coverage(px, py, x, y, s, s, radius);
                if cov == 0 {
                    continue;
                }
                // Pixel centre in thousandths of the icon.
                let u = (2 * (px - x) + 1) * 500 / s;
                let v = (2 * (py - y) + 1) * 500 / s;
                // Deep navy sky, a little light pooled behind the
                // crest and low on the left, kept dark enough that
                // the white foam and blue body carry the icon.
                let mut color =
                    Color::hex(0x1a3976).lerp(Color::hex(0x081740), (v * 255 / 1000) as u32);
                color = mix(
                    color,
                    Color::hex(0x1d5fa8),
                    pool(u, v, 720, 180, 520, 360) * 90 / 255,
                );
                color = mix(
                    color,
                    Color::hex(0x0e4d7a),
                    pool(u, v, 60, 620, 420, 320) * 70 / 255,
                );

                // The wave: outer slope and crest, inner curl, far
                // surface.  Saturated sea blue, bright where the
                // face catches the light under the foam, contour
                // stripes that follow the slope the way water layers
                // do, and shadow in the throat of the curl.
                let (inside, outer, curl, far, edge) = shape(&wave_outline, [10, 15, 18], u, v);
                let wave = cover(if inside { -edge } else { edge });
                if wave > 0 {
                    let mut body = ramp(
                        v,
                        &[
                            (0, 0x1eb1f2),
                            (380, 0x0a83de),
                            (720, 0x0664c2),
                            (1000, 0x044a9e),
                        ],
                    );
                    body = mix(body, Color::hex(0x5fd2fc), falloff(outer, 300) * 105 / 255);
                    for (centre, width, strength) in [(200, 30, 95), (345, 42, 60)] {
                        body = mix(
                            body,
                            Color::hex(0xa8e6ff),
                            band(outer, centre, width) * strength / 255,
                        );
                    }
                    body = mix(body, Color::hex(0x03407f), band(outer, 272, 34) * 70 / 255);
                    body = mix(body, Color::hex(0x033a78), falloff(curl, 130) * 120 / 255);
                    // Foam where the wave lands on the far surface.
                    body = mix(body, Color::hex(0xffffff), cover(far - 16 - hint / 2));
                    // The crest foam: its shadow on the water first,
                    // then the white itself, shaded pale blue at the
                    // dripping edge so it sits on the wave.
                    body = mix(
                        body,
                        Color::hex(0x044c96),
                        cover(circles(&FOAM, u, v, 15) - hint) * 165 / 255,
                    );
                    let foam = circles(&FOAM, u, v, 0) - hint;
                    let foam_color = mix(
                        Color::hex(0xffffff),
                        Color::hex(0xcdeaff),
                        falloff(-foam, 30) * 125 / 255,
                    );
                    body = mix(body, foam_color, cover(foam));
                    color = mix(color, body, wave);
                }
                if s >= 48 {
                    color = mix(color, Color::hex(0xffffff), cover(circles(&SPRAY, u, v, 0)));
                }

                // The sea in front: darker, shadowed just under its
                // crest, one clean white wavy foam line on top and a
                // faint glint following it below.
                let (inside, top, _, _, edge) = shape(&sea_outline, [7, 7, 7], u, v);
                let sea = cover(if inside { -edge } else { edge });
                if sea > 0 {
                    let mut body = ramp(v, &[(760, 0x0768c8), (880, 0x0554ac), (1000, 0x033a80)]);
                    body = mix(body, Color::hex(0x03356f), falloff(top, 70) * 130 / 255);
                    body = mix(body, Color::hex(0x8fd8ff), band(top, 102, 10) * 42 / 255);
                    color = mix(color, body, sea);
                }
                color = mix(color, Color::hex(0xffffff), cover(top - 16 - hint));
                self.blend(px, py, color, cov);
            }
        }
        self.rounded_stroke(
            x,
            y,
            s,
            s,
            radius,
            Color::hex(0xffffff),
            if s < 32 { 45 } else { 90 },
        );
    }

    // ---- shadow and frosted glass -----------------------------------------

    /// A soft drop shadow in one pass: alpha falls off with the real
    /// signed distance from the panel, which is both smoother and far
    /// cheaper than stacking dozens of expanding rectangles -- cheap
    /// enough that a dragged window can keep its shadow.
    #[allow(clippy::too_many_arguments)]
    pub fn shadow(&self, x: i32, y: i32, w: i32, h: i32, radius: i32, drop: i32, strength: u32) {
        let spread = 40i64;
        let base = (strength * 38 / 100).min(220) as i64;
        let y = y + drop;
        for py in y - spread as i32..y + h + spread as i32 {
            for px in x - spread as i32..x + w + spread as i32 {
                let d = self.rounded_distance(px, py, x, y, w, h, radius) / 2;
                if d >= spread {
                    continue;
                }
                let alpha = if d <= 0 {
                    base
                } else {
                    base * (spread - d) * (spread - d) / (spread * spread)
                };
                if alpha > 0 {
                    self.blend(px, py, Color::hex(0x04030e), alpha as u32);
                }
            }
        }
    }

    /// Two passes of separable box blur (sliding window, so the radius is
    /// nearly free) over a region of the scratch buffer, via tmp.
    fn blur_scratch(&self, x: i32, y: i32, w: i32, h: i32, radius: i32) {
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(self.width), (y + h).min(self.height));
        if x1 <= x0 || y1 <= y0 || radius <= 0 {
            return;
        }
        let read = |buf: *mut u32, px: i32, py: i32| -> Color {
            Color::unpack(unsafe { *buf.add((py * self.width + px) as usize) })
        };
        let write = |buf: *mut u32, px: i32, py: i32, c: Color| unsafe {
            *buf.add((py * self.width + px) as usize) = c.pack()
        };
        let n = (2 * radius + 1) as i64;
        for _ in 0..2 {
            // Horizontal: scratch -> tmp
            for py in y0..y1 {
                let mut sum = [0i64; 3];
                for k in -radius..=radius {
                    let c = read(self.scratch, (x0 + k).clamp(x0, x1 - 1), py);
                    sum[0] += c.0 as i64;
                    sum[1] += c.1 as i64;
                    sum[2] += c.2 as i64;
                }
                for px in x0..x1 {
                    write(
                        self.tmp,
                        px,
                        py,
                        Color((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8),
                    );
                    let out = read(self.scratch, (px - radius).clamp(x0, x1 - 1), py);
                    let inn = read(self.scratch, (px + radius + 1).clamp(x0, x1 - 1), py);
                    sum[0] += inn.0 as i64 - out.0 as i64;
                    sum[1] += inn.1 as i64 - out.1 as i64;
                    sum[2] += inn.2 as i64 - out.2 as i64;
                }
            }
            // Vertical: tmp -> scratch
            for px in x0..x1 {
                let mut sum = [0i64; 3];
                for k in -radius..=radius {
                    let c = read(self.tmp, px, (y0 + k).clamp(y0, y1 - 1));
                    sum[0] += c.0 as i64;
                    sum[1] += c.1 as i64;
                    sum[2] += c.2 as i64;
                }
                for py in y0..y1 {
                    write(
                        self.scratch,
                        px,
                        py,
                        Color((sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8),
                    );
                    let out = read(self.tmp, px, (py - radius).clamp(y0, y1 - 1));
                    let inn = read(self.tmp, px, (py + radius + 1).clamp(y0, y1 - 1));
                    sum[0] += inn.0 as i64 - out.0 as i64;
                    sum[1] += inn.1 as i64 - out.1 as i64;
                    sum[2] += inn.2 as i64 - out.2 as i64;
                }
            }
        }
    }

    /// Frosted glass: blur whatever is really underneath, saturate it,
    /// lay a tint over it, and finish with a specular rim that is
    /// brightest along the top edge, where light would catch real glass.
    #[allow(clippy::too_many_arguments)]
    pub fn frosted_rect(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        tint: Color,
        tint_alpha: u32,
        rim_alpha: u32,
    ) {
        let blur = 16;
        let (bx, by) = (x - blur * 2, y - blur * 2);
        let (bw, bh) = (w + blur * 4, h + blur * 4);
        for py in by.max(0)..(by + bh).min(self.height) {
            for px in bx.max(0)..(bx + bw).min(self.width) {
                let i = (py * self.width + px) as usize;
                unsafe { *self.scratch.add(i) = *self.pixels.add(i) };
            }
        }
        self.blur_scratch(bx, by, bw, bh, blur);

        for py in y - 1..y + h + 1 {
            for px in x - 1..x + w + 1 {
                let cov = self.rounded_coverage(px, py, x, y, w, h, radius);
                if cov == 0 {
                    continue;
                }
                let Some(i) = self.index(px, py) else {
                    continue;
                };
                let glass = Color::unpack(unsafe { *self.scratch.add(i) }).saturated();
                // A whisper of top light inside the material itself.
                let lift = (26 - (py - y) * 26 / h.max(1)).max(0) as u32;
                let body = glass
                    .lerp(tint, tint_alpha)
                    .lerp(Color::hex(0xffffff), lift / 2);
                self.blend(px, py, body, cov);
            }
        }
        if rim_alpha > 0 {
            self.rounded_stroke(x, y, w, h, radius, Color::hex(0xffffff), rim_alpha / 2);
            // Brighter top rim: redraw the stroke clipped to the top band
            // by covering the rest is wasteful, so stroke a shallow copy.
            let band = (radius + 6).min(h);
            for py in y - 1..y + band {
                for px in x - 1..x + w + 1 {
                    let outer = self.rounded_coverage(px, py, x, y, w, h, radius);
                    let inner = self.rounded_coverage(
                        px,
                        py,
                        x + 1,
                        y + 1,
                        w - 2,
                        h - 2,
                        (radius - 1).max(0),
                    );
                    let cov = outer.saturating_sub(inner);
                    if cov > 0 {
                        let fade = (band - (py - y)).max(0) as u32 * 255 / band.max(1) as u32;
                        self.blend(
                            px,
                            py,
                            Color::hex(0xffffff),
                            rim_alpha * cov / 255 * fade / 255,
                        );
                    }
                }
            }
        }
    }

    // ---- text ---------------------------------------------------------------

    pub fn text(&self, font: &Font, x: i32, y: i32, s: &str, color: Color) -> i32 {
        self.text_alpha(font, x, y, s, color, 255)
    }

    pub fn text_alpha(
        &self,
        font: &Font,
        mut x: i32,
        y: i32,
        s: &str,
        color: Color,
        alpha: u32,
    ) -> i32 {
        for byte in s.bytes() {
            x = self.glyph(font, x, y, byte, color, alpha);
        }
        x
    }

    pub fn text_bytes(&self, font: &Font, mut x: i32, y: i32, bytes: &[u8], color: Color) -> i32 {
        for &byte in bytes {
            x = self.glyph(font, x, y, byte, color, 255);
        }
        x
    }

    fn glyph(&self, font: &Font, x: i32, y: i32, byte: u8, color: Color, alpha: u32) -> i32 {
        let Some(g) = font.glyph(byte) else { return x };
        self.glyph_at(font, g, x, y, color, alpha)
    }

    /// One glyph from any baked font -- the Arabic presentation forms
    /// come through here, since they are not ASCII.
    pub fn glyph_at(
        &self,
        font: &Font,
        g: &Glyph,
        x: i32,
        y: i32,
        color: Color,
        alpha: u32,
    ) -> i32 {
        let (w, h) = (g.width as i32, font.height as i32);
        for row in 0..h {
            for col in 0..w {
                let a = font.data[g.offset as usize + (row * w + col) as usize] as u32;
                if a > 0 {
                    // Bitmaps carry 1px of left padding (see gen_font.py).
                    self.blend(x + col - 1, y + row, color, a * alpha / 255);
                }
            }
        }
        x + g.advance as i32
    }

    pub fn text_centered(&self, font: &Font, cx: i32, y: i32, s: &str, color: Color) {
        self.text(font, cx - font.text_width(s) / 2, y, s, color);
    }

    /// Copy the back buffer to the firmware framebuffer, converting the
    /// channel order if the mode is BGR.
    ///
    /// # Safety
    /// `base` must be the GOP framebuffer, with `stride` pixels per line.
    pub unsafe fn present(&self, base: u64, stride: i32, bgr: bool) {
        let fb = base as *mut u32;
        if bgr && stride == self.width {
            // Same bytes, same order, no padding: one direct copy of
            // the whole frame, the fastest honest present there is.
            unsafe {
                core::ptr::copy_nonoverlapping(self.pixels, fb, (self.width * self.height) as usize)
            };
            return;
        }
        for y in 0..self.height {
            for x in 0..self.width {
                let p = unsafe { *self.pixels.add((y * self.width + x) as usize) };
                // Internal pixels are 0x00RRGGBB. In little-endian memory
                // that is exactly the Blue,Green,Red,Reserved byte order
                // of the BGR mode, so BGR copies through and the RGB mode
                // is the one that swaps red and blue.
                let out = if bgr {
                    p
                } else {
                    ((p & 0xff) << 16) | (p & 0xff00) | ((p >> 16) & 0xff)
                };
                unsafe { *fb.add((y * stride + x) as usize) = out };
            }
        }
    }
}
