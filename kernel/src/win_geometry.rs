// Direct2D geometry, gradient brushes, stroke styles and layers,
// included into win_graphics.rs.  Original Flow code; the
// interface shapes (method order, struct layouts, enum values)
// are the published Direct2D ABI facts a program compiles
// against, nothing is copied from Microsoft or any other
// implementation.
//
// What is real here, and its bounds:
//   - Geometry: rectangle, rounded rectangle, ellipse, group (up
//     to four sources), transformed, and path.  A path sink takes
//     lines, cubic and quadratic Beziers and elliptical arcs;
//     curves flatten by subdivision, arcs by endpoint-to-centre
//     conversion with fixed-point trig.  Four geometries at a
//     time, 1024 flattened points and 16 figures each; a group
//     or transformed geometry flattens to at most 4096 points
//     and 64 figures.  Fill (alternate/winding, hollow figures
//     excluded), stroke, bounds, widened bounds, fill/stroke hit
//     testing, area, length, point-at-length, comparison,
//     simplify/outline/widen/stream into a Flow path sink.
//   - Stroke styles: caps, joins with miter limit, dash styles
//     and up to 16 custom dashes with offset, force-unstroked
//     and force-round-join segment flags.  The outline is built
//     in DIPs and then transformed, so dashes follow the path.
//   - Gradients: up to 16 stops per collection, gamma 1.0/2.2
//     (2.2 interpolated in squared space, an approximation),
//     clamp/wrap/mirror extend, linear and radial (focal offset)
//     brushes with affine brush transforms.  Two collections and
//     two gradient brushes at a time.
//   - Layers: two pushed at a time, each a real offscreen buffer
//     over its content bounds (at most the 1600x854 window
//     canvas), composited on PopLayer with layer opacity, an
//     opacity brush and a geometric mask.  FillOpacityMask is
//     real too.
// Refused by name: meshes, drawing-state blocks, DC targets
// (win_graphics.rs), Tessellate and CombineWithGeometry (a
// caller-implemented sink cannot be called back into ring 3,
// and boolean clipping is not built), and any sink that is not
// a Flow path sink.  All arithmetic is integer fixed point at
// 1/256, like the rest of the graphics layer.

const GFX_FLAT_MAX_POINTS: usize = 4096;
const GFX_FLAT_MAX_FIGURES: usize = 64;

#[derive(Clone, Copy)]
struct FlatFigure {
    start: u16,
    count: u16,
    closed: bool,
    hollow: bool,
}
const NO_FLAT_FIGURE: FlatFigure = FlatFigure {
    start: 0, count: 0, closed: false, hollow: false,
};

static mut GFX_FLAT_POINTS: [[i32; 2]; GFX_FLAT_MAX_POINTS] =
    [[0; 2]; GFX_FLAT_MAX_POINTS];
static mut GFX_FLAT_FLAGS: [u32; GFX_FLAT_MAX_POINTS] =
    [0; GFX_FLAT_MAX_POINTS];
static mut GFX_FLAT_FIGURES: [FlatFigure; GFX_FLAT_MAX_FIGURES] =
    [NO_FLAT_FIGURE; GFX_FLAT_MAX_FIGURES];
/// Stroke outlines and the second geometry of a comparison.
static mut GFX_OUT_POINTS: [[i32; 2]; GFX_FLAT_MAX_POINTS] =
    [[0; 2]; GFX_FLAT_MAX_POINTS];
static mut GFX_OUT_FIGURES: [FlatFigure; GFX_FLAT_MAX_FIGURES] =
    [NO_FLAT_FIGURE; GFX_FLAT_MAX_FIGURES];
static mut GFX_CMP_POINTS: [[i32; 2]; GFX_FLAT_MAX_POINTS] =
    [[0; 2]; GFX_FLAT_MAX_POINTS];
static mut GFX_CMP_FIGURES: [FlatFigure; GFX_FLAT_MAX_FIGURES] =
    [NO_FLAT_FIGURE; GFX_FLAT_MAX_FIGURES];
/// Dash-split subpaths before outlining.
static mut GFX_DASH_POINTS: [[i32; 2]; GFX_FLAT_MAX_POINTS] =
    [[0; 2]; GFX_FLAT_MAX_POINTS];
static mut GFX_DASH_FLAGS: [u32; GFX_FLAT_MAX_POINTS] =
    [0; GFX_FLAT_MAX_POINTS];
static mut GFX_DASH_FIGURES: [FlatFigure; GFX_FLAT_MAX_FIGURES] =
    [NO_FLAT_FIGURE; GFX_FLAT_MAX_FIGURES];
/// Scanline crossings: (x fixed point, winding delta).
static mut GFX_CROSSINGS: [(i64, i32); GFX_FLAT_MAX_POINTS] =
    [(0, 0); GFX_FLAT_MAX_POINTS];
/// Stroke side/outline scratch and scanline coverage; these are
/// far too large for the 16KiB kernel stack.
static mut GFX_LEFT_POINTS: [[i32; 2]; 1024] = [[0; 2]; 1024];
static mut GFX_RIGHT_POINTS: [[i32; 2]; 1024] = [[0; 2]; 1024];
static mut GFX_OUTLINE_POINTS: [[i32; 2]; 2048] = [[0; 2]; 2048];
static mut GFX_COVERAGE: [u32; 1600] = [0; 1600];
static mut GFX_MAP_POINTS: [[i32; 2]; GFX_GEOM_MAX_POINTS] =
    [[0; 2]; GFX_GEOM_MAX_POINTS];
static mut GFX_MAP_FLAGS: [u32; GFX_GEOM_MAX_POINTS] =
    [0; GFX_GEOM_MAX_POINTS];

fn flat_points() -> &'static mut [[i32; 2]; GFX_FLAT_MAX_POINTS] {
    unsafe { &mut *ptr::addr_of_mut!(GFX_FLAT_POINTS) }
}
fn flat_flags() -> &'static mut [u32; GFX_FLAT_MAX_POINTS] {
    unsafe { &mut *ptr::addr_of_mut!(GFX_FLAT_FLAGS) }
}
fn flat_figures() -> &'static mut [FlatFigure; GFX_FLAT_MAX_FIGURES] {
    unsafe { &mut *ptr::addr_of_mut!(GFX_FLAT_FIGURES) }
}
fn out_points() -> &'static mut [[i32; 2]; GFX_FLAT_MAX_POINTS] {
    unsafe { &mut *ptr::addr_of_mut!(GFX_OUT_POINTS) }
}
fn out_figures() -> &'static mut [FlatFigure; GFX_FLAT_MAX_FIGURES] {
    unsafe { &mut *ptr::addr_of_mut!(GFX_OUT_FIGURES) }
}

/// Compose two affine matrices: apply `inner` first, then `outer`.
fn gfx_compose(outer: [i32; 6], inner: [i32; 6]) -> [i32; 6] {
    let m = |a: i32, b: i32, c: i32, d: i32| -> i32 {
        ((a as i64 * b as i64 + c as i64 * d as i64) / 256) as i32
    };
    [
        m(inner[0], outer[0], inner[1], outer[2]),
        m(inner[0], outer[1], inner[1], outer[3]),
        m(inner[2], outer[0], inner[3], outer[2]),
        m(inner[2], outer[1], inner[3], outer[3]),
        m(inner[4], outer[0], inner[5], outer[2]) + outer[4],
        m(inner[4], outer[1], inner[5], outer[3]) + outer[5],
    ]
}

fn gfx_isqrt(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let mut r = 1i64;
    while r * r < v && r < 1 << 31 {
        r <<= 1;
    }
    let mut lo = r >> 1;
    let mut hi = r;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if mid * mid <= v {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

fn gfx_dist(a: [i32; 2], b: [i32; 2]) -> i32 {
    let dx = (b[0] - a[0]) as i64;
    let dy = (b[1] - a[1]) as i64;
    gfx_isqrt(dx * dx + dy * dy) as i32
}

/// Append one figure to the flat scratch; false when it is full.
fn flat_push(points: &[[i32; 2]], flags: &[u32], closed: bool,
             hollow: bool, counts: &mut (usize, usize)) -> bool {
    if points.is_empty() {
        return true;
    }
    if counts.0 + points.len() > GFX_FLAT_MAX_POINTS
        || counts.1 >= GFX_FLAT_MAX_FIGURES
    {
        return false;
    }
    let start = counts.0;
    flat_points()[start..start + points.len()].copy_from_slice(points);
    for i in 0..points.len() {
        flat_flags()[start + i] = flags.get(i).copied().unwrap_or(0);
    }
    flat_figures()[counts.1] = FlatFigure {
        start: start as u16, count: points.len() as u16,
        closed, hollow,
    };
    counts.0 += points.len();
    counts.1 += 1;
    true
}

/// Flatten a geometry into the flat scratch under `transform`.
/// Returns (points, figures, fill mode), or None when the
/// geometry is not live or overflows the scratch.
fn gfx_flatten(slot: usize, transform: [i32; 6])
    -> Option<(usize, usize, u32)>
{
    let mut counts = (0usize, 0usize);
    let fill_mode = gfx_flatten_into(slot, transform, &mut counts)?;
    Some((counts.0, counts.1, fill_mode))
}

fn gfx_flatten_into(slot: usize, transform: [i32; 6],
                    counts: &mut (usize, usize)) -> Option<u32> {
    if !(D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(&slot)
        || !dx().objects[slot].used
    {
        return None;
    }
    let geom = dx().gfx.geometries[slot - D2D_GEOMETRIES];
    let map = |p: [i32; 2]| -> [i32; 2] {
        let (x, y) = gfx_apply_affine(transform, p[0], p[1]);
        [x, y]
    };
    match geom.kind {
        GFX_GEOM_RECT => {
            let r = geom.rect;
            let pts = [
                map([r[0], r[1]]), map([r[2], r[1]]),
                map([r[2], r[3]]), map([r[0], r[3]]),
            ];
            flat_push(&pts, &[], true, false, counts)
                .then_some(geom.fill_mode)
        }
        GFX_GEOM_ROUNDED => {
            let pts = gfx_rounded_points(geom.rect, geom.radius);
            let mut mapped = [[0i32; 2]; 40];
            for (i, p) in pts.iter().enumerate() {
                mapped[i] = map(*p);
            }
            flat_push(&mapped[..pts.len()], &[], true, false, counts)
                .then_some(geom.fill_mode)
        }
        GFX_GEOM_ELLIPSE => {
            let pts = gfx_ellipse_points(geom.center, geom.radius);
            let mut mapped = [[0i32; 2]; 64];
            for (i, p) in pts.iter().enumerate() {
                mapped[i] = map(*p);
            }
            flat_push(&mapped[..pts.len()], &[], true, false, counts)
                .then_some(geom.fill_mode)
        }
        GFX_GEOM_PATH => {
            for f in 0..geom.figure_count {
                let figure = geom.figures[f];
                let mapped = unsafe {
                    &mut *ptr::addr_of_mut!(GFX_MAP_POINTS)
                };
                let flags = unsafe {
                    &mut *ptr::addr_of_mut!(GFX_MAP_FLAGS)
                };
                for i in 0..figure.count as usize {
                    let at = figure.start as usize + i;
                    mapped[i] = map(geom.points[at]);
                    flags[i] = geom.point_flags[at];
                }
                if !flat_push(&mapped[..figure.count as usize],
                              &flags[..figure.count as usize],
                              figure.closed, figure.hollow, counts)
                {
                    return None;
                }
            }
            Some(geom.fill_mode)
        }
        GFX_GEOM_GROUP => {
            for i in 0..geom.source_count {
                gfx_flatten_into(geom.sources[i], transform, counts)?;
            }
            Some(geom.fill_mode)
        }
        GFX_GEOM_TRANSFORMED => {
            let inner = gfx_compose(transform, geom.transform);
            gfx_flatten_into(geom.sources[0], inner, counts)
        }
        _ => None,
    }
}

/// Rounded-rectangle outline points, clockwise from top-left.
fn gfx_rounded_points(rect: [i32; 4], radius: [i32; 2])
    -> [[i32; 2]; 40]
{
    let rx = radius[0].clamp(0, (rect[2] - rect[0]).abs() / 2);
    let ry = radius[1].clamp(0, (rect[3] - rect[1]).abs() / 2);
    let corners = [
        ([rect[2] - rx, rect[1] + ry], -90i32),
        ([rect[2] - rx, rect[3] - ry], 0),
        ([rect[0] + rx, rect[3] - ry], 90),
        ([rect[0] + rx, rect[1] + ry], 180),
    ];
    let mut pts = [[0i32; 2]; 40];
    let mut n = 0;
    for (centre, start_deg) in corners {
        for step in 0..10 {
            let deg = start_deg + step * 10;
            let (sin, cos) = gfx_sin_cos_deg(deg);
            pts[n] = [
                centre[0] + (rx as i64 * cos as i64 / 65536) as i32,
                centre[1] + (ry as i64 * sin as i64 / 65536) as i32,
            ];
            n += 1;
        }
    }
    pts
}

fn gfx_ellipse_points(centre: [i32; 2], radius: [i32; 2])
    -> [[i32; 2]; 64]
{
    let mut pts = [[0i32; 2]; 64];
    for i in 0..64 {
        let (sin, cos) = gfx_sin_cos_deg(i as i32 * 360 / 64);
        pts[i] = [
            centre[0] + (radius[0] as i64 * cos as i64 / 65536) as i32,
            centre[1] + (radius[1] as i64 * sin as i64 / 65536) as i32,
        ];
    }
    pts
}

/// Sine/cosine of whole degrees, 1/65536 fixed point, by CORDIC
/// on the radian angle.  Accurate to about 1e-4, plenty for
/// flattening at 1/256 DIP.
fn gfx_sin_cos_deg(deg: i32) -> (i32, i32) {
    let rad = deg.rem_euclid(360) as i64 * 1144; // pi/180 * 65536
    gfx_sin_cos_rad(rad as i32)
}

const CORDIC_ATAN: [i32; 16] = [
    51472, 30386, 16055, 8150, 4091, 2047, 1024, 512,
    256, 128, 64, 32, 16, 8, 4, 2,
];

fn gfx_sin_cos_rad(rad: i32) -> (i32, i32) {
    // Reduce to [-pi, pi], then fold to [-pi/2, pi/2].
    let pi = 205887i32;
    let mut angle = rad % (2 * pi);
    if angle > pi {
        angle -= 2 * pi;
    }
    if angle < -pi {
        angle += 2 * pi;
    }
    let mut flip = false;
    if angle > pi / 2 {
        angle = pi - angle;
        flip = true;
    } else if angle < -pi / 2 {
        angle = -pi - angle;
        flip = true;
    }
    let (mut x, mut y, mut z) = (39797i32, 0i32, angle); // 1/K
    for i in 0..16 {
        let (nx, ny) = if z >= 0 {
            (x - (y >> i), y + (x >> i))
        } else {
            (x + (y >> i), y - (x >> i))
        };
        z += if z >= 0 { -CORDIC_ATAN[i] } else { CORDIC_ATAN[i] };
        x = nx;
        y = ny;
    }
    (y, if flip { -x } else { x })
}

/// atan2 in radians, 1/65536 fixed point, by CORDIC vectoring.
fn gfx_atan2(y: i32, x: i32) -> i32 {
    if x == 0 && y == 0 {
        return 0;
    }
    let pi = 205887i32;
    let (mut vx, mut vy, mut angle) = (x as i64, y as i64, 0i32);
    if vx < 0 {
        angle = if vy >= 0 { pi } else { -pi };
        vx = -vx;
        vy = -vy;
    }
    // Scale up so the shifts keep precision.
    vx <<= 16;
    vy <<= 16;
    for i in 0..16 {
        let (nx, ny) = if vy > 0 {
            (vx + (vy >> i), vy - (vx >> i))
        } else {
            (vx - (vy >> i), vy + (vx >> i))
        };
        angle += if vy > 0 { CORDIC_ATAN[i] } else { -CORDIC_ATAN[i] };
        vx = nx;
        vy = ny;
    }
    angle
}

/// Bounds of the flat scratch, or None when it holds no points.
fn flat_bounds(points: &[[i32; 2]], figures: &[FlatFigure],
               figure_count: usize) -> Option<[i32; 4]> {
    let mut bounds: Option<[i32; 4]> = None;
    for f in 0..figure_count {
        let figure = figures[f];
        for i in 0..figure.count as usize {
            let p = points[figure.start as usize + i];
            bounds = Some(match bounds {
                None => [p[0], p[1], p[0], p[1]],
                Some(b) => [b[0].min(p[0]), b[1].min(p[1]),
                            b[2].max(p[0]), b[3].max(p[1])],
            });
        }
    }
    bounds
}

/// Is a point inside the filled region of the flat scratch?
fn flat_fill_contains(points: &[[i32; 2]], figures: &[FlatFigure],
                      figure_count: usize, fill_mode: u32,
                      point: [i32; 2]) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0i32;
    for f in 0..figure_count {
        let figure = figures[f];
        if figure.hollow || figure.count < 2 {
            continue;
        }
        let n = figure.count as usize;
        for i in 0..n {
            let a = points[figure.start as usize + i];
            let b = points[figure.start as usize + (i + 1) % n];
            if a == b {
                continue;
            }
            // Ray to +x: count edges straddling the point's y.
            if (a[1] <= point[1]) == (b[1] <= point[1]) {
                continue;
            }
            let x = a[0] as i64 + (point[1] - a[1]) as i64
                * (b[0] - a[0]) as i64 / (b[1] - a[1]) as i64;
            if x > point[0] as i64 {
                crossings += 1;
                winding += if b[1] > a[1] { 1 } else { -1 };
            }
        }
    }
    if fill_mode == 1 {
        winding != 0
    } else {
        crossings % 2 == 1
    }
}

/// Distance from a point to a segment, fixed point.
fn gfx_segment_distance(point: [i32; 2], a: [i32; 2], b: [i32; 2])
    -> i32
{
    let (dx, dy) = ((b[0] - a[0]) as i64, (b[1] - a[1]) as i64);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0 {
        0
    } else {
        (((point[0] - a[0]) as i64 * dx
            + (point[1] - a[1]) as i64 * dy) * 65536 / len2)
            .clamp(0, 65536)
    };
    let q = [
        a[0] + (dx * t / 65536) as i32,
        a[1] + (dy * t / 65536) as i32,
    ];
    gfx_dist(point, q)
}

/// Is a point within half the stroke width of any figure edge?
/// With a dash style, only the dashed-on parts count.
fn flat_stroke_contains(points: &[[i32; 2]], figures: &[FlatFigure],
                        figure_count: usize, point: [i32; 2],
                        width: i32, style: Option<GfxStrokeStyle>)
    -> bool
{
    let half = (width / 2).max(1);
    for f in 0..figure_count {
        let figure = figures[f];
        let n = figure.count as usize;
        if n == 0 {
            continue;
        }
        let segments = if figure.closed { n } else { n.saturating_sub(1) };
        let mut travelled = 0i32;
        for i in 0..segments {
            let a = points[figure.start as usize + i];
            let b = points[figure.start as usize + (i + 1) % n];
            let seg_len = gfx_dist(a, b);
            if gfx_segment_distance(point, a, b) <= half {
                match style {
                    None => return true,
                    Some(style) if style.dash_style == 0 => return true,
                    Some(style) => {
                        // Where along the path is the closest
                        // point?  Near enough: project.
                        let (dx, dy) = ((b[0] - a[0]) as i64,
                                        (b[1] - a[1]) as i64);
                        let len2 = dx * dx + dy * dy;
                        let along = if len2 == 0 {
                            0
                        } else {
                            (((point[0] - a[0]) as i64 * dx
                                + (point[1] - a[1]) as i64 * dy)
                                * seg_len as i64 / len2)
                                .clamp(0, seg_len as i64) as i32
                        };
                        if gfx_dash_on(&style, width,
                                       travelled + along) {
                            return true;
                        }
                    }
                }
            }
            travelled += seg_len;
        }
        if n == 1 && gfx_dist(point, points[figure.start as usize])
            <= half
        {
            return true;
        }
    }
    false
}

/// The dash pattern in stroke widths (1/256 fixed), and whether
/// a distance along the path falls on a dash.
fn gfx_dash_pattern(style: &GfxStrokeStyle) -> ([i32; 16], usize) {
    let mut pattern = [0i32; 16];
    let units: &[i32] = match style.dash_style {
        1 => &[2 * 256, 2 * 256],
        2 => &[0, 2 * 256],
        3 => &[2 * 256, 2 * 256, 0, 2 * 256],
        4 => &[2 * 256, 2 * 256, 0, 2 * 256, 0, 2 * 256],
        5 => {
            let count = style.dash_count.min(16);
            for i in 0..count {
                pattern[i] = gfx_fx(style.dashes[i]).unwrap_or(0).max(0);
            }
            return (pattern, count);
        }
        _ => return (pattern, 0),
    };
    pattern[..units.len()].copy_from_slice(units);
    (pattern, units.len())
}

fn gfx_dash_on(style: &GfxStrokeStyle, width: i32, distance: i32)
    -> bool
{
    let (pattern, count) = gfx_dash_pattern(style);
    if count == 0 {
        return true;
    }
    let mut lengths = [0i32; 16];
    let mut period = 0i64;
    for i in 0..count {
        lengths[i] = (pattern[i] as i64 * width as i64 / 256) as i32;
        period += lengths[i] as i64;
    }
    if period <= 0 {
        return false;
    }
    let offset = gfx_fx(style.dash_offset).unwrap_or(0) as i64
        * width as i64 / 256;
    let mut at = (distance as i64 + offset).rem_euclid(period);
    for i in 0..count {
        if at < lengths[i] as i64 {
            return i % 2 == 0;
        }
        at -= lengths[i] as i64;
    }
    true
}

/// Signed area sum over filled figures (shoelace, points at
/// 1/256 DIP, so the result is 2 * area * 65536).
fn flat_area2(points: &[[i32; 2]], figures: &[FlatFigure],
              figure_count: usize) -> i64 {
    let mut total = 0i64;
    for f in 0..figure_count {
        let figure = figures[f];
        if figure.hollow {
            continue;
        }
        let n = figure.count as usize;
        let mut sum = 0i64;
        for i in 0..n {
            let a = points[figure.start as usize + i];
            let b = points[figure.start as usize + (i + 1) % n];
            sum += a[0] as i64 * b[1] as i64
                - b[0] as i64 * a[1] as i64;
        }
        total += sum;
    }
    total
}

fn flat_length(points: &[[i32; 2]], figures: &[FlatFigure],
               figure_count: usize) -> i32 {
    let mut total = 0i64;
    for f in 0..figure_count {
        let figure = figures[f];
        let n = figure.count as usize;
        let segments = if figure.closed { n } else { n.saturating_sub(1) };
        for i in 0..segments {
            total += gfx_dist(
                points[figure.start as usize + i],
                points[figure.start as usize + (i + 1) % n],
            ) as i64;
        }
    }
    total.min(i32::MAX as i64) as i32
}

/// Point and unit tangent at a distance along the figures.
fn flat_point_at(points: &[[i32; 2]], figures: &[FlatFigure],
                 figure_count: usize, distance: i32)
    -> Option<([i32; 2], [i32; 2])>
{
    let mut remaining = distance.max(0);
    let mut last: Option<([i32; 2], [i32; 2])> = None;
    for f in 0..figure_count {
        let figure = figures[f];
        let n = figure.count as usize;
        let segments = if figure.closed { n } else { n.saturating_sub(1) };
        for i in 0..segments {
            let a = points[figure.start as usize + i];
            let b = points[figure.start as usize + (i + 1) % n];
            let len = gfx_dist(a, b);
            if len == 0 {
                continue;
            }
            let tangent = [
                (b[0] - a[0]) * 256 / len,
                (b[1] - a[1]) * 256 / len,
            ];
            if remaining <= len {
                let point = [
                    a[0] + (b[0] - a[0]) * remaining / len,
                    a[1] + (b[1] - a[1]) * remaining / len,
                ];
                return Some((point, tangent));
            }
            remaining -= len;
            last = Some((b, tangent));
        }
    }
    last
}

fn gfx_segments_cross(a: [i32; 2], b: [i32; 2], c: [i32; 2],
                      d: [i32; 2]) -> bool {
    let orient = |p: [i32; 2], q: [i32; 2], r: [i32; 2]| -> i64 {
        (q[0] - p[0]) as i64 * (r[1] - p[1]) as i64
            - (q[1] - p[1]) as i64 * (r[0] - p[0]) as i64
    };
    let (o1, o2, o3, o4) = (orient(a, b, c), orient(a, b, d),
                            orient(c, d, a), orient(c, d, b));
    ((o1 > 0) != (o2 > 0)) && ((o3 > 0) != (o4 > 0))
        && o1 != 0 && o2 != 0 && o3 != 0 && o4 != 0
}

/// D2D1_GEOMETRY_RELATION of the flat scratch against the
/// comparison scratch: 1 disjoint, 2 contained, 3 contains,
/// 4 overlap.  Decided from bounds, vertex/edge-midpoint
/// containment and edge crossings of the flattened polygons.
fn flat_compare(a_points: &[[i32; 2]], a_figures: &[FlatFigure],
                a_count: usize, a_fill: u32,
                b_points: &[[i32; 2]], b_figures: &[FlatFigure],
                b_count: usize, b_fill: u32) -> u32 {
    let (Some(ab), Some(bb)) = (
        flat_bounds(a_points, a_figures, a_count),
        flat_bounds(b_points, b_figures, b_count),
    ) else {
        return 1;
    };
    if ab[2] < bb[0] || bb[2] < ab[0] || ab[3] < bb[1]
        || bb[3] < ab[1]
    {
        return 1;
    }
    let samples_in = |points: &[[i32; 2]], figures: &[FlatFigure],
                      count: usize, other_points: &[[i32; 2]],
                      other_figures: &[FlatFigure],
                      other_count: usize, other_fill: u32|
     -> (bool, bool) {
        // (every sample inside or on, any sample strictly inside)
        let mut all = true;
        let mut any = false;
        for f in 0..count {
            let figure = figures[f];
            if figure.hollow {
                continue;
            }
            let n = figure.count as usize;
            for i in 0..n {
                let p = points[figure.start as usize + i];
                let q = points[figure.start as usize + (i + 1) % n];
                for sample in [p, [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2]] {
                    let inside = flat_fill_contains(
                        other_points, other_figures, other_count,
                        other_fill, sample);
                    let on_edge = flat_stroke_contains(
                        other_points, other_figures, other_count,
                        sample, 2, None);
                    if inside {
                        any = true;
                    }
                    if !inside && !on_edge {
                        all = false;
                    }
                }
            }
        }
        (all, any)
    };
    let (a_in_b, a_any) = samples_in(
        a_points, a_figures, a_count, b_points, b_figures, b_count,
        b_fill);
    let (b_in_a, b_any) = samples_in(
        b_points, b_figures, b_count, a_points, a_figures, a_count,
        a_fill);
    let mut crossed = false;
    'outer: for fa in 0..a_count {
        let figure_a = a_figures[fa];
        if figure_a.hollow {
            continue;
        }
        let na = figure_a.count as usize;
        for fb in 0..b_count {
            let figure_b = b_figures[fb];
            if figure_b.hollow {
                continue;
            }
            let nb = figure_b.count as usize;
            for i in 0..na {
                for j in 0..nb {
                    if gfx_segments_cross(
                        a_points[figure_a.start as usize + i],
                        a_points[figure_a.start as usize + (i + 1) % na],
                        b_points[figure_b.start as usize + j],
                        b_points[figure_b.start as usize + (j + 1) % nb],
                    ) {
                        crossed = true;
                        break 'outer;
                    }
                }
            }
        }
    }
    // A group boundary can cross the contained geometry's
    // interior (another figure of the group) without changing
    // containment, so crossings only decide overlap below.
    if a_in_b {
        return 2;
    }
    if b_in_a {
        return 3;
    }
    if crossed || a_any || b_any {
        return 4;
    }
    1
}

/// Scanline-fill the flat scratch (already in device fixed
/// point) with a paint and optional opacity brush.  Coverage is
/// exact in x per subrow; two subrows when the target
/// antialiases per-primitive.
fn gfx_fill_flat(target: &GfxTarget, paint: &GfxPaint,
                 opacity: Option<&GfxPaint>, figure_count: usize,
                 fill_mode: u32) {
    let points = flat_points();
    let figures = flat_figures();
    let Some(bounds) = flat_bounds(points, figures, figure_count)
    else {
        return;
    };
    let canvas = gfx_canvas(target);
    let clip = gfx_clip_px(target, &canvas);
    let x0 = (bounds[0] / 256 - 1).max(clip[0]);
    let y0 = (bounds[1] / 256 - 1).max(clip[1]);
    let x1 = ((bounds[2] + 255) / 256 + 1).min(clip[2]);
    let y1 = ((bounds[3] + 255) / 256 + 1).min(clip[3]);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let subrows: &[i32] = if target.antialias == 0 {
        &[64, 192]
    } else {
        &[128]
    };
    let weight = 256 / subrows.len() as u32;
    for y in y0..y1 {
        // Coverage per pixel this row, accumulated over subrows.
        let coverage = unsafe {
            &mut *ptr::addr_of_mut!(GFX_COVERAGE)
        };
        coverage[..1600].fill(0);
        let row_x0 = x0.max(0);
        let row_x1 = x1.min(1600);
        for &sub in subrows {
            let sy = y * 256 + sub;
            let crossings = unsafe {
                &mut *ptr::addr_of_mut!(GFX_CROSSINGS)
            };
            let mut count = 0usize;
            for f in 0..figure_count {
                let figure = figures[f];
                if figure.hollow || figure.count < 2 {
                    continue;
                }
                let n = figure.count as usize;
                for i in 0..n {
                    let a = points[figure.start as usize + i];
                    let b = points[figure.start as usize + (i + 1) % n];
                    if a[1] == b[1] {
                        continue;
                    }
                    let (lo, hi, delta) = if a[1] < b[1] {
                        (a[1], b[1], 1)
                    } else {
                        (b[1], a[1], -1)
                    };
                    if sy < lo || sy >= hi {
                        continue;
                    }
                    let x = a[0] as i64 + (sy - a[1]) as i64
                        * (b[0] - a[0]) as i64 / (b[1] - a[1]) as i64;
                    if count < GFX_FLAT_MAX_POINTS {
                        crossings[count] = (x, delta);
                        count += 1;
                    }
                }
            }
            crossings[..count].sort_unstable_by_key(|c| c.0);
            // Walk intervals between crossings.
            let mut winding = 0i32;
            let mut parity = false;
            for i in 0..count.saturating_sub(1) {
                winding += crossings[i].1;
                parity = !parity;
                let inside = if fill_mode == 1 {
                    winding != 0
                } else {
                    parity
                };
                if !inside {
                    continue;
                }
                let xa = crossings[i].0;
                let xb = crossings[i + 1].0;
                if xb <= xa {
                    continue;
                }
                let px0 = ((xa.div_euclid(256)) as i32).max(row_x0);
                let px1 = ((xb.div_euclid(256)) as i32 + 1).min(row_x1);
                for px in px0..px1 {
                    let overlap = (xb.min((px as i64 + 1) * 256)
                        - xa.max(px as i64 * 256)).clamp(0, 256);
                    coverage[px as usize] +=
                        overlap as u32 * weight / 256;
                }
            }
        }
        for x in row_x0..row_x1 {
            let cov = coverage[x as usize].min(256);
            if cov == 0 {
                continue;
            }
            let (rgb, alpha) = gfx_paint_at(target, paint, x, y);
            let alpha = match opacity {
                Some(brush) => {
                    alpha * gfx_paint_at(target, brush, x, y).1 / 256
                }
                None => alpha,
            };
            gfx_canvas_blend(&canvas, x, y, clip, rgb,
                             alpha * cov / 256);
        }
    }
}

/// Split the flat figures into dash subpaths in the dash
/// scratch.  Solid strokes copy through (closed stays closed);
/// dashed strokes become open subpaths, a zero-length dash a
/// single point.  Force-unstroked segments break subpaths.
fn gfx_dash_split(figure_count: usize, width: i32,
                  style: Option<GfxStrokeStyle>)
    -> Option<(usize, usize)>
{
    let points = flat_points();
    let flags = flat_flags();
    let figures = flat_figures();
    let dash_points = unsafe { &mut *ptr::addr_of_mut!(GFX_DASH_POINTS) };
    let dash_flags = unsafe { &mut *ptr::addr_of_mut!(GFX_DASH_FLAGS) };
    let dash_figures =
        unsafe { &mut *ptr::addr_of_mut!(GFX_DASH_FIGURES) };
    let mut out_points = 0usize;
    let mut out_figures = 0usize;
    let mut push_point = |p: [i32; 2], flag: u32,
                          out_points: &mut usize| -> bool {
        if *out_points >= GFX_FLAT_MAX_POINTS {
            return false;
        }
        dash_points[*out_points] = p;
        dash_flags[*out_points] = flag;
        *out_points += 1;
        true
    };
    for f in 0..figure_count {
        let figure = figures[f];
        let n = figure.count as usize;
        if n == 0 {
            continue;
        }
        let dashed = style.is_some_and(|s| s.dash_style != 0);
        if !dashed {
            // Copy, breaking at force-unstroked segments.
            let segments = if figure.closed { n } else { n - 1 };
            let mut start: Option<usize> = None;
            for i in 0..=segments {
                let at = figure.start as usize + i % n;
                if start.is_none() {
                    if out_figures >= GFX_FLAT_MAX_FIGURES {
                        return None;
                    }
                    start = Some(out_points);
                }
                if !push_point(points[at], flags[at], &mut out_points) {
                    return None;
                }
                let seg_flag = if i < segments {
                    flags[figure.start as usize + (i + 1) % n]
                } else {
                    0
                };
                if i == segments || seg_flag & 1 != 0 {
                    let s = start.take().unwrap();
                    dash_figures[out_figures] = FlatFigure {
                        start: s as u16,
                        count: (out_points - s) as u16,
                        closed: figure.closed && i == segments
                            && s == out_points - n - 1,
                        hollow: false,
                    };
                    // A closed copy repeats its first point at
                    // the end; drop the repeat, closed wraps.
                    if dash_figures[out_figures].closed {
                        dash_figures[out_figures].count -= 1;
                        out_points -= 1;
                    }
                    out_figures += 1;
                }
            }
            continue;
        }
        // Dashed: walk the path cutting at dash boundaries.
        let style = style.unwrap();
        let (pattern, pattern_count) = gfx_dash_pattern(&style);
        let mut lengths = [0i32; 16];
        let mut period = 0i32;
        for i in 0..pattern_count {
            lengths[i] = (pattern[i] as i64 * width as i64 / 256) as i32;
            period += lengths[i];
        }
        if period <= 0 || pattern_count == 0 {
            continue;
        }
        let offset = (gfx_fx(style.dash_offset).unwrap_or(0) as i64
            * width as i64 / 256) as i32;
        let mut phase = offset.rem_euclid(period);
        let mut index = 0usize;
        while phase >= lengths[index] {
            phase -= lengths[index];
            index = (index + 1) % pattern_count;
        }
        let mut left = lengths[index] - phase;
        let segments = if figure.closed { n } else { n - 1 };
        let mut current: Option<usize> = None;
        let mut close_current = |current: &mut Option<usize>,
                                 out_points: usize,
                                 out_figures: &mut usize|
         -> bool {
            if let Some(s) = current.take() {
                if *out_figures >= GFX_FLAT_MAX_FIGURES {
                    return false;
                }
                dash_figures[*out_figures] = FlatFigure {
                    start: s as u16, count: (out_points - s) as u16,
                    closed: false, hollow: false,
                };
                *out_figures += 1;
            }
            true
        };
        for i in 0..segments {
            let a = points[figure.start as usize + i];
            let b = points[figure.start as usize + (i + 1) % n];
            let seg_flag = flags[figure.start as usize + (i + 1) % n];
            let seg_len = gfx_dist(a, b);
            if seg_flag & 1 != 0 {
                // Force-unstroked: break, pattern keeps running.
                if !close_current(&mut current, out_points,
                                  &mut out_figures) {
                    return None;
                }
                let mut rest = seg_len;
                while rest > 0 {
                    let step = rest.min(left);
                    rest -= step;
                    left -= step;
                    if left == 0 {
                        index = (index + 1) % pattern_count;
                        left = lengths[index];
                    }
                }
                continue;
            }
            let mut travelled = 0i32;
            loop {
                let on = index % 2 == 0;
                if on && current.is_none() {
                    let at = if seg_len == 0 {
                        a
                    } else {
                        [a[0] + (b[0] - a[0]) * travelled / seg_len,
                         a[1] + (b[1] - a[1]) * travelled / seg_len]
                    };
                    current = Some(out_points);
                    if !push_point(at, 0, &mut out_points) {
                        return None;
                    }
                    if lengths[index] == 0 {
                        // A dot: single-point subpath.
                        if !close_current(&mut current, out_points,
                                          &mut out_figures) {
                            return None;
                        }
                    }
                }
                let step = (seg_len - travelled).min(left);
                travelled += step;
                left -= step;
                if left == 0 {
                    if on && lengths[index] > 0 {
                        let at = if seg_len == 0 {
                            b
                        } else {
                            [a[0] + (b[0] - a[0]) * travelled
                                / seg_len,
                             a[1] + (b[1] - a[1]) * travelled
                                / seg_len]
                        };
                        if !push_point(at, seg_flag, &mut out_points) {
                            return None;
                        }
                        if !close_current(&mut current, out_points,
                                          &mut out_figures) {
                            return None;
                        }
                    }
                    index = (index + 1) % pattern_count;
                    left = lengths[index];
                    if travelled >= seg_len {
                        break;
                    }
                    continue;
                }
                break;
            }
            if current.is_some() {
                if !push_point(b, seg_flag, &mut out_points) {
                    return None;
                }
            }
        }
        if !close_current(&mut current, out_points, &mut out_figures) {
            return None;
        }
    }
    Some((out_points, out_figures))
}

/// Offset points along one side of a subpath.  `side` is +1 for
/// the left of travel, -1 for the right.  Joins follow the
/// style (force-round-join flags win per vertex); closed
/// subpaths wrap.
fn gfx_offset_side(points: &[[i32; 2]], flags: &[u32], closed: bool,
                   side: i32, half: i32,
                   style: Option<GfxStrokeStyle>,
                   out: &mut [[i32; 2]; 1024]) -> usize {
    let n = points.len();
    if n == 0 {
        return 0;
    }
    let normal = |a: [i32; 2], b: [i32; 2]| -> [i32; 2] {
        let len = gfx_dist(a, b).max(1);
        [-(b[1] - a[1]) * 256 / len, (b[0] - a[0]) * 256 / len]
    };
    let join = style.map(|s| s.line_join).unwrap_or(0);
    let miter_limit = style
        .and_then(|s| gfx_fx(s.miter_limit)).unwrap_or(10 * 256)
        .max(256);
    let mut written = 0usize;
    let mut emit = |p: [i32; 2], written: &mut usize| {
        if *written < out.len() {
            out[*written] = p;
            *written += 1;
        }
    };
    for i in 0..n {
        let p = points[i];
        let prev = if i == 0 {
            if closed { points[n - 1] } else { p }
        } else {
            points[i - 1]
        };
        let next = if i + 1 == n {
            if closed { points[0] } else { p }
        } else {
            points[i + 1]
        };
        let n1 = normal(prev, p);
        let n2 = normal(p, next);
        if (!closed && (i == 0 || i + 1 == n)) || n1 == n2 {
            let nrm = if i == 0 && !closed { n2 } else { n1 };
            emit([p[0] + side * nrm[0] * half / 256,
                  p[1] + side * nrm[1] * half / 256], &mut written);
            continue;
        }
        // Miter direction: normalised sum of the two normals.
        let sum = [n1[0] + n2[0], n1[1] + n2[1]];
        let sum_len = gfx_isqrt(
            sum[0] as i64 * sum[0] as i64
                + sum[1] as i64 * sum[1] as i64) as i32;
        if sum_len < 16 {
            // Hairpin: bevel both sides.
            emit([p[0] + side * n1[0] * half / 256,
                  p[1] + side * n1[1] * half / 256], &mut written);
            emit([p[0] + side * n2[0] * half / 256,
                  p[1] + side * n2[1] * half / 256], &mut written);
            continue;
        }
        let miter = [sum[0] * 256 / sum_len, sum[1] * 256 / sum_len];
        // cos(half-angle) = miter . n1 / 256; miter length is
        // half / cos.  Over the limit, miter-or-bevel bevels and
        // plain miter clamps to the limit.
        let cos_half = (miter[0] * n1[0] + miter[1] * n1[1]) / 256;
        let force_round = flags.get(i).copied().unwrap_or(0) & 2 != 0;
        let effective_join = if force_round { 2 } else { join };
        match effective_join {
            1 => {
                emit([p[0] + side * n1[0] * half / 256,
                      p[1] + side * n1[1] * half / 256], &mut written);
                emit([p[0] + side * n2[0] * half / 256,
                      p[1] + side * n2[1] * half / 256], &mut written);
            }
            2 => {
                // Arc from n1 to n2 around the vertex, on the
                // outside of the turn only; inside is one point.
                let cross = (p[0] - prev[0]) as i64
                    * (next[1] - p[1]) as i64
                    - (p[1] - prev[1]) as i64
                        * (next[0] - p[0]) as i64;
                let outside = (cross > 0) == (side < 0);
                if !outside {
                    emit([p[0] + side * miter[0] * half / 256,
                          p[1] + side * miter[1] * half / 256],
                         &mut written);
                } else {
                    let a0 = gfx_atan2(side * n1[1], side * n1[0]);
                    let a1 = gfx_atan2(side * n2[1], side * n2[0]);
                    let mut delta = a1 - a0;
                    let pi = 205887i32;
                    while delta > pi {
                        delta -= 2 * pi;
                    }
                    while delta < -pi {
                        delta += 2 * pi;
                    }
                    let steps = (delta.abs() / (pi / 8)).clamp(1, 8);
                    for step in 0..=steps {
                        let angle = a0 + delta * step / steps;
                        let (sin, cos) = gfx_sin_cos_rad(angle);
                        emit([p[0] + (half as i64 * cos as i64
                                / 65536) as i32,
                              p[1] + (half as i64 * sin as i64
                                / 65536) as i32], &mut written);
                    }
                }
            }
            _ => {
                let ratio = if cos_half > 0 {
                    256 * 256 / cos_half
                } else {
                    i32::MAX
                };
                if join == 3 && ratio > miter_limit {
                    emit([p[0] + side * n1[0] * half / 256,
                          p[1] + side * n1[1] * half / 256],
                         &mut written);
                    emit([p[0] + side * n2[0] * half / 256,
                          p[1] + side * n2[1] * half / 256],
                         &mut written);
                } else {
                    let len = (half as i64
                        * ratio.min(miter_limit) as i64 / 256) as i32;
                    emit([p[0] + side * miter[0] * len / 256,
                          p[1] + side * miter[1] * len / 256],
                         &mut written);
                }
            }
        }
    }
    written
}

/// Cap points from the left offset to the right offset at an
/// open end.  `dir` is the outward travel direction (unit,
/// 1/256), `centre` the endpoint.
fn gfx_cap_points(cap: u32, centre: [i32; 2], dir: [i32; 2],
                  half: i32, out: &mut [[i32; 2]; 16]) -> usize {
    let normal = [-dir[1], dir[0]];
    let left = [centre[0] + normal[0] * half / 256,
                centre[1] + normal[1] * half / 256];
    let right = [centre[0] - normal[0] * half / 256,
                 centre[1] - normal[1] * half / 256];
    match cap {
        1 => { // square: extend half a width outward
            out[0] = [left[0] + dir[0] * half / 256,
                      left[1] + dir[1] * half / 256];
            out[1] = [right[0] + dir[0] * half / 256,
                      right[1] + dir[1] * half / 256];
            2
        }
        2 => { // round: semicircle
            let a0 = gfx_atan2(normal[1], normal[0]);
            let mut n = 0;
            for step in 1..8 {
                let angle = a0 - step * 205887 / 8;
                let (sin, cos) = gfx_sin_cos_rad(angle);
                // Keep the half that faces outward.
                let p = [centre[0] + (half as i64 * cos as i64
                            / 65536) as i32,
                         centre[1] + (half as i64 * sin as i64
                            / 65536) as i32];
                let outward = (p[0] - centre[0]) as i64 * dir[0] as i64
                    + (p[1] - centre[1]) as i64 * dir[1] as i64;
                if outward >= 0 {
                    out[n] = p;
                    n += 1;
                }
            }
            // Order from left to right around the outside.
            if n > 1 {
                let first = gfx_dist(out[0], left);
                let last = gfx_dist(out[n - 1], left);
                if last < first {
                    out[..n].reverse();
                }
            }
            n
        }
        3 => { // triangle
            out[0] = [centre[0] + dir[0] * half / 256,
                      centre[1] + dir[1] * half / 256];
            1
        }
        _ => 0, // flat
    }
}

/// Build the stroke outline of the flat figures into the out
/// scratch as winding figures.  Returns (points, figures).
fn gfx_stroke_outline(figure_count: usize, width: i32,
                      style: Option<GfxStrokeStyle>)
    -> Option<(usize, usize)>
{
    let (_dash_points, dash_count) =
        gfx_dash_split(figure_count, width, style)?;
    let dash_points = unsafe { &*ptr::addr_of!(GFX_DASH_POINTS) };
    let dash_flags = unsafe { &*ptr::addr_of!(GFX_DASH_FLAGS) };
    let dash_figures = unsafe { &*ptr::addr_of!(GFX_DASH_FIGURES) };
    let half = (width / 2).max(1);
    let mut out_count = 0usize;
    let mut out_figs = 0usize;
    let mut push_figure = |pts: &[[i32; 2]], out_count: &mut usize,
                           out_figs: &mut usize| -> bool {
        if pts.len() < 2 {
            return true;
        }
        if *out_count + pts.len() > GFX_FLAT_MAX_POINTS
            || *out_figs >= GFX_FLAT_MAX_FIGURES
        {
            return false;
        }
        out_points()[*out_count..*out_count + pts.len()]
            .copy_from_slice(pts);
        out_figures()[*out_figs] = FlatFigure {
            start: *out_count as u16, count: pts.len() as u16,
            closed: true, hollow: false,
        };
        *out_count += pts.len();
        *out_figs += 1;
        true
    };
    for f in 0..dash_count {
        let figure = dash_figures[f];
        let n = figure.count as usize;
        let pts = &dash_points[figure.start as usize
            ..figure.start as usize + n];
        let flags = &dash_flags[figure.start as usize
            ..figure.start as usize + n];
        if n == 1 {
            // A dot: shape follows the dash cap.
            let cap = style.map(|s| s.dash_cap).unwrap_or(0);
            let centre = pts[0];
            let mut dot = [[0i32; 2]; 16];
            let count = match cap {
                2 => {
                    for i in 0..16usize {
                        let (sin, cos) = gfx_sin_cos_deg(i as i32 * 360 / 16);
                        dot[i] = [
                            centre[0] + (half as i64 * cos as i64
                                / 65536) as i32,
                            centre[1] + (half as i64 * sin as i64
                                / 65536) as i32,
                        ];
                    }
                    16
                }
                1 => {
                    dot[0] = [centre[0] - half, centre[1] - half];
                    dot[1] = [centre[0] + half, centre[1] - half];
                    dot[2] = [centre[0] + half, centre[1] + half];
                    dot[3] = [centre[0] - half, centre[1] + half];
                    4
                }
                3 => {
                    dot[0] = [centre[0], centre[1] - half];
                    dot[1] = [centre[0] + half, centre[1] + half];
                    dot[2] = [centre[0] - half, centre[1] + half];
                    3
                }
                _ => 0,
            };
            if !push_figure(&dot[..count], &mut out_count, &mut out_figs)
            {
                return None;
            }
            continue;
        }
        let left = unsafe {
            &mut *ptr::addr_of_mut!(GFX_LEFT_POINTS)
        };
        let right = unsafe {
            &mut *ptr::addr_of_mut!(GFX_RIGHT_POINTS)
        };
        let left_n = gfx_offset_side(pts, flags, figure.closed, 1,
                                     half, style, left);
        let right_n = gfx_offset_side(pts, flags, figure.closed, -1,
                                      half, style, right);
        if figure.closed {
            // Ring: left loop one way, right loop back, winding
            // leaves the hole.
            if !push_figure(&left[..left_n], &mut out_count,
                            &mut out_figs)
            {
                return None;
            }
            // Reverse the right loop in place.
            right[..right_n].reverse();
            if !push_figure(&right[..right_n], &mut out_count,
                            &mut out_figs)
            {
                return None;
            }
            continue;
        }
        // Open: left side, end cap, right side back, start cap.
        let outline = unsafe {
            &mut *ptr::addr_of_mut!(GFX_OUTLINE_POINTS)
        };
        let mut m = 0usize;
        let mut add = |p: [i32; 2], m: &mut usize| {
            if *m < outline.len() {
                outline[*m] = p;
                *m += 1;
            }
        };
        for i in 0..left_n {
            add(left[i], &mut m);
        }
        let end_dir = {
            let len = gfx_dist(pts[n - 2], pts[n - 1]).max(1);
            [(pts[n - 1][0] - pts[n - 2][0]) * 256 / len,
             (pts[n - 1][1] - pts[n - 2][1]) * 256 / len]
        };
        let end_cap = style.map(|s| {
            if s.dash_style != 0 { s.dash_cap } else { s.end_cap }
        }).unwrap_or(0);
        let mut cap_pts = [[0i32; 2]; 16];
        let cap_n = gfx_cap_points(end_cap, pts[n - 1], end_dir,
                                   half, &mut cap_pts);
        for i in 0..cap_n {
            add(cap_pts[i], &mut m);
        }
        for i in (0..right_n).rev() {
            add(right[i], &mut m);
        }
        let start_dir = {
            let len = gfx_dist(pts[0], pts[1]).max(1);
            [(pts[0][0] - pts[1][0]) * 256 / len,
             (pts[0][1] - pts[1][1]) * 256 / len]
        };
        let start_cap = style.map(|s| {
            if s.dash_style != 0 { s.dash_cap } else { s.start_cap }
        }).unwrap_or(0);
        let cap_n = gfx_cap_points(start_cap, pts[0], start_dir,
                                   half, &mut cap_pts);
        // Start cap runs right-to-left in outline order.
        for i in (0..cap_n).rev() {
            add(cap_pts[i], &mut m);
        }
        if !push_figure(&outline[..m], &mut out_count, &mut out_figs) {
            return None;
        }
    }
    Some((out_count, out_figs))
}

/// Move the out scratch into the flat scratch for filling.
fn gfx_out_to_flat(out_figs: usize) {
    flat_points().copy_from_slice(out_points());
    flat_figures()[..out_figs]
        .copy_from_slice(&out_figures()[..out_figs]);
    for flag in flat_flags().iter_mut() {
        *flag = 0;
    }
}

/// Transform flat points from DIPs to device fixed point.
fn gfx_flat_to_device(target: &GfxTarget, point_count: usize) {
    for i in 0..point_count {
        let p = flat_points()[i];
        let (x, y) = gfx_device(target, p[0], p[1]);
        flat_points()[i] = [x, y];
    }
}

/// One gradient brush sample in brush space (DIPs, 1/256).
/// Returns straight RGB 0..=255 and alpha 0..=256, brush opacity
/// included.
fn gfx_gradient_at(paint: &GfxPaint, x: i32, y: i32)
    -> ([u32; 3], u32)
{
    let brush = dx().gfx.gradient_brushes[paint.gradient
        - D2D_GRADIENT_BRUSHES];
    let stops = dx().gfx.gradient_stops[brush.collection
        - D2D_GRADIENT_STOPS];
    if stops.count == 0 {
        return ([0; 3], 0);
    }
    // t along the gradient, 1/256 where 256 is the far end.
    let t = if brush.radial {
        // Focal point to ellipse boundary along the ray.
        let focal = [brush.a[0] + brush.b[0], brush.a[1] + brush.b[1]];
        let (dx, dy) = ((x - focal[0]) as i64, (y - focal[1]) as i64);
        let (rx, ry) = (brush.radius[0].max(1) as i64,
                        brush.radius[1].max(1) as i64);
        // Solve |focal + s*(p-focal) - centre|_ellipse = 1 for s;
        // t = 1/s.  In normalised coordinates u = (focal-centre)
        // / radius, v = (p-focal)/radius: |u + s v| = 1.
        let u = [brush.b[0] as i64 * 256 / rx,
                 brush.b[1] as i64 * 256 / ry];
        let v = [dx * 256 / rx, dy * 256 / ry];
        let a = (v[0] * v[0] + v[1] * v[1]) / 256;
        let b = 2 * (u[0] * v[0] + u[1] * v[1]) / 256;
        let c = (u[0] * u[0] + u[1] * u[1]) / 256 - 256;
        if a <= 0 {
            0
        } else {
            let disc = b * b - 4 * a * c;
            let root = gfx_isqrt(disc.max(0));
            let s = (-b + root) * 256 / (2 * a);
            if s <= 0 {
                256
            } else {
                (256 * 256 / s) as i32
            }
        }
    } else {
        let (dx, dy) = ((brush.b[0] - brush.a[0]) as i64,
                        (brush.b[1] - brush.a[1]) as i64);
        let len2 = dx * dx + dy * dy;
        if len2 == 0 {
            256
        } else {
            (((x - brush.a[0]) as i64 * dx
                + (y - brush.a[1]) as i64 * dy) * 256 / len2) as i32
        }
    };
    let t = match stops.extend {
        1 => t.rem_euclid(256),
        2 => {
            let m = t.rem_euclid(512);
            if m > 256 { 512 - m } else { m }
        }
        _ => t.clamp(0, 256),
    };
    // Find the surrounding stops (stored sorted by position).
    let position = |i: usize| -> i32 {
        gfx_fx(stops.stops[i][0]).unwrap_or(0).clamp(0, 256)
    };
    let colour = |i: usize| -> [u32; 4] {
        [
            gfx_component(stops.stops[i][1]),
            gfx_component(stops.stops[i][2]),
            gfx_component(stops.stops[i][3]),
            gfx_component(stops.stops[i][4]),
        ]
    };
    let (mut lo, mut hi) = (0usize, stops.count - 1);
    if t <= position(0) {
        hi = 0;
    } else if t >= position(stops.count - 1) {
        lo = stops.count - 1;
        hi = lo;
    } else {
        for i in 0..stops.count - 1 {
            if t >= position(i) && t <= position(i + 1) {
                lo = i;
                hi = i + 1;
                break;
            }
        }
    }
    let (c0, c1) = (colour(lo), colour(hi));
    let span = position(hi) - position(lo);
    let frac = if span <= 0 {
        0
    } else {
        (t - position(lo)) * 256 / span
    };
    // Premultiplied interpolation; gamma 2.2 in squared space.
    let linear = |c: u32| -> u32 {
        if stops.gamma == 0 { c * c / 255 } else { c }
    };
    let encode = |c: u32| -> u32 {
        if stops.gamma == 0 {
            gfx_isqrt((c * 255) as i64) as u32
        } else {
            c
        }
    };
    let alpha = (c0[3] as i32
        + (c1[3] as i32 - c0[3] as i32) * frac / 256) as u32;
    let mut rgb = [0u32; 3];
    for i in 0..3 {
        let p0 = linear(c0[i]) * c0[3] / 255;
        let p1 = linear(c1[i]) * c1[3] / 255;
        let p = (p0 as i32 + (p1 as i32 - p0 as i32) * frac / 256)
            as u32;
        rgb[i] = if alpha == 0 {
            0
        } else {
            encode((p * 255 / alpha).min(255))
        };
    }
    (rgb, paint.alpha * alpha / 255)
}

fn gfx_free_in(mut range: core::ops::Range<usize>) -> Option<usize> {
    range.find(|&s| !dx().objects[s].used)
}

fn gfx_out_object(process: usize, out: u64, slot: usize,
                  parent: usize) -> u64 {
    let address = gfx_make(process, slot, parent);
    if gfx_out(process, out, address) { S_OK } else { E_POINTER }
}

/// Brush properties (opacity + transform) at `at`, or defaults
/// when null.  None when present but not finite/invertible.
fn gfx_brush_props(process: usize, at: u64)
    -> Option<(u32, [i32; 6])>
{
    if at == 0 {
        return Some((0x3f80_0000, [256, 0, 0, 256, 0, 0]));
    }
    let opacity = gfx_get32(process, at)?;
    if gfx_fx(opacity).is_none() {
        return None;
    }
    let matrix = gfx_matrix_at(process, at + 4)?;
    if !gfx_matrix_affine_ok(matrix) {
        serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
        return None;
    }
    Some((opacity, matrix))
}

fn gfx_style_of(process: usize, at: u64)
    -> Option<Option<GfxStrokeStyle>>
{
    if at == 0 {
        return Some(None);
    }
    let slot = dx_object(process, at)
        .filter(|s| (D2D_STROKE_STYLES..OLE_STORAGES).contains(s))?;
    Some(Some(dx().gfx.stroke_styles[slot - D2D_STROKE_STYLES]))
}

fn gfx_geometry_slot(process: usize, at: u64) -> Option<usize> {
    dx_object(process, at)
        .filter(|s| (D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(s))
}

/// Write flat figures into a destination path geometry through
/// its sink.  The destination must be a Flow sink; anything
/// else is refused by name (no ring-3 callbacks).
fn gfx_write_to_sink(process: usize, sink_at: u64,
                     points: &[[i32; 2]], figures: &[FlatFigure],
                     figure_count: usize, fill_mode: u32) -> u64 {
    let Some(sink_slot) = dx_object(process, sink_at)
        .filter(|s| (D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES)
            .contains(s))
    else {
        serial::write(b"gfx: geometry sink refused, only a Flow path sink can be written\n");
        return E_NOTIMPL;
    };
    let sink = dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS];
    if sink.closed || sink.geometry == DX_NONE
        || !dx().objects[sink.geometry].used
    {
        return E_FAIL;
    }
    let dest = sink.geometry - D2D_GEOMETRIES;
    let mut geom = dx().gfx.geometries[dest];
    let total_points: usize = (0..figure_count)
        .map(|f| figures[f].count as usize).sum();
    if geom.point_count + total_points > GFX_GEOM_MAX_POINTS
        || geom.figure_count + figure_count > GFX_GEOM_MAX_FIGURES
    {
        serial::write(b"gfx: geometry sink refused, path over 1024 points or 16 figures\n");
        return E_OUTOFMEMORY;
    }
    geom.fill_mode = fill_mode;
    for f in 0..figure_count {
        let figure = figures[f];
        let start = geom.point_count;
        for i in 0..figure.count as usize {
            geom.points[geom.point_count] =
                points[figure.start as usize + i];
            geom.point_flags[geom.point_count] = 0;
            geom.point_count += 1;
        }
        geom.figures[geom.figure_count] = GfxFigure {
            start: start as u16, count: figure.count,
            closed: figure.closed, hollow: figure.hollow,
        };
        geom.figure_count += 1;
        geom.segment_count += figure.count as usize;
    }
    dx().gfx.geometries[dest] = geom;
    S_OK
}

fn gfx_put_rect(process: usize, at: u64, rect: [i32; 4]) -> bool {
    for i in 0..4 {
        if !gfx_put32(process, at + i as u64 * 4,
                      gfx_float_bits(rect[i] as i64)) {
            return false;
        }
    }
    true
}

fn gfx_put_point(process: usize, at: u64, point: [i32; 2]) -> bool {
    gfx_put32(process, at, gfx_float_bits(point[0] as i64))
        && gfx_put32(process, at + 4, gfx_float_bits(point[1] as i64))
}

fn gfx_packed_point(point: [i32; 2]) -> u64 {
    gfx_float_bits(point[0] as i64) as u64
        | ((gfx_float_bits(point[1] as i64) as u64) << 32)
}

/// Optional transform pointer argument.
fn gfx_transform_arg(process: usize, at: u64)
    -> Option<[i32; 6]>
{
    if at == 0 {
        return Some([256, 0, 0, 256, 0, 0]);
    }
    let matrix = gfx_matrix_at(process, at)?;
    gfx_matrix_affine_ok(matrix).then_some(matrix)
}

/// Append one point to the sink's path figure.  False records a
/// sink error (reported by Close) when the path is full.
fn sink_add_point(sink_slot: usize, point: [i32; 2]) -> bool {
    let sink = dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS];
    if sink.closed || !sink.in_figure || sink.geometry == DX_NONE {
        dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS].error = true;
        return false;
    }
    let dest = sink.geometry - D2D_GEOMETRIES;
    let mut geom = dx().gfx.geometries[dest];
    if geom.point_count >= GFX_GEOM_MAX_POINTS
        || geom.figure_count == 0
    {
        dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS].error = true;
        serial::write(b"gfx: path refused, over 1024 flattened points\n");
        return false;
    }
    // Skip exact repeats so flattening stays lean.
    if geom.point_count > 0
        && geom.points[geom.point_count - 1] == point
    {
        dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS].current = point;
        return true;
    }
    geom.points[geom.point_count] = point;
    geom.point_flags[geom.point_count] = sink.segment_flags;
    geom.point_count += 1;
    geom.figures[geom.figure_count - 1].count += 1;
    dx().gfx.geometries[dest] = geom;
    dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS].current = point;
    true
}

fn sink_segment_done(sink_slot: usize, count: usize) {
    let sink = dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS];
    if sink.geometry != DX_NONE {
        let dest = sink.geometry - D2D_GEOMETRIES;
        dx().gfx.geometries[dest].segment_count += count;
    }
}

/// Flatten a cubic Bezier by subdivision (de Casteljau) until
/// the control points hug the chord or depth runs out.
fn sink_cubic(sink_slot: usize, p0: [i32; 2], p1: [i32; 2],
              p2: [i32; 2], p3: [i32; 2], depth: u32) {
    let flat = |a: [i32; 2], b: [i32; 2], c: [i32; 2]| -> bool {
        // Twice the triangle area against chord length: the
        // control point's distance to the chord, under 1/4 DIP.
        let area = ((b[0] - a[0]) as i64 * (c[1] - a[1]) as i64
            - (b[1] - a[1]) as i64 * (c[0] - a[0]) as i64).abs();
        area <= gfx_dist(a, c) as i64 * 64
    };
    if depth >= 7 || (flat(p0, p1, p3) && flat(p0, p2, p3)) {
        sink_add_point(sink_slot, p3);
        return;
    }
    let mid = |a: [i32; 2], b: [i32; 2]| [(a[0] + b[0]) / 2,
                                          (a[1] + b[1]) / 2];
    let (a, b, c) = (mid(p0, p1), mid(p1, p2), mid(p2, p3));
    let (d, e) = (mid(a, b), mid(b, c));
    let f = mid(d, e);
    sink_cubic(sink_slot, p0, a, d, f, depth + 1);
    sink_cubic(sink_slot, f, e, c, p3, depth + 1);
}

fn sink_quadratic(sink_slot: usize, p0: [i32; 2], p1: [i32; 2],
                  p2: [i32; 2]) {
    // Elevate to cubic: control points at 2/3 toward p1.
    let c1 = [p0[0] + (p1[0] - p0[0]) * 2 / 3,
              p0[1] + (p1[1] - p0[1]) * 2 / 3];
    let c2 = [p2[0] + (p1[0] - p2[0]) * 2 / 3,
              p2[1] + (p1[1] - p2[1]) * 2 / 3];
    sink_cubic(sink_slot, p0, c1, c2, p2, 0);
}

/// Elliptical arc from the sink's current point, by
/// endpoint-to-centre conversion in fixed point.
fn sink_arc(sink_slot: usize, end: [i32; 2], size: [i32; 2],
            rotation_deg: i32, sweep: u32, large: u32) {
    let start = dx().gfx.sinks[sink_slot - D2D_GEOMETRY_SINKS].current;
    let (mut rx, mut ry) = (size[0].abs(), size[1].abs());
    if rx == 0 || ry == 0 || start == end {
        sink_add_point(sink_slot, end);
        return;
    }
    let phi = rotation_deg * 1144 / 256; // degrees fixed -> rad
    let (sin_phi, cos_phi) = gfx_sin_cos_rad(phi);
    let rotate = |p: [i32; 2], sin: i32, cos: i32| -> [i32; 2] {
        [
            ((p[0] as i64 * cos as i64 - p[1] as i64 * sin as i64)
                / 65536) as i32,
            ((p[0] as i64 * sin as i64 + p[1] as i64 * cos as i64)
                / 65536) as i32,
        ]
    };
    // Half-chord in the ellipse frame.
    let half = [(start[0] - end[0]) / 2, (start[1] - end[1]) / 2];
    let prime = rotate(half, -sin_phi, cos_phi);
    // Grow radii when the chord does not fit.
    let lambda = (prime[0] as i64 * prime[0] as i64
        / (rx as i64 * rx as i64))
        + (prime[1] as i64 * prime[1] as i64
            / (ry as i64 * ry as i64));
    if lambda > 1 {
        let scale = gfx_isqrt(lambda * 65536);
        rx = (rx as i64 * scale / 256) as i32;
        ry = (ry as i64 * scale / 256) as i32;
    }
    let (rx2, ry2) = (rx as i64 * rx as i64, ry as i64 * ry as i64);
    let (x2, y2) = (prime[0] as i64 * prime[0] as i64,
                    prime[1] as i64 * prime[1] as i64);
    let numerator = rx2 * ry2 - rx2 * y2 - ry2 * x2;
    let denominator = rx2 * y2 + ry2 * x2;
    let factor = if denominator <= 0 {
        0
    } else {
        gfx_isqrt((numerator.max(0) * 65536 / denominator).max(0))
    };
    let sign = if (large != 0) == (sweep != 0) { -1 } else { 1 };
    let centre_prime = [
        (sign * factor * rx as i64 * prime[1] as i64
            / (256 * ry as i64)) as i32,
        (-sign * factor * ry as i64 * prime[0] as i64
            / (256 * rx as i64)) as i32,
    ];
    let centre_rot = rotate(centre_prime, sin_phi, cos_phi);
    let centre = [(start[0] + end[0]) / 2 + centre_rot[0],
                  (start[1] + end[1]) / 2 + centre_rot[1]];
    // Start/end angles in normalised ellipse space.
    let angle_of = |p: [i32; 2]| -> i32 {
        let rel = rotate([p[0] - centre[0], p[1] - centre[1]],
                         -sin_phi, cos_phi);
        gfx_atan2((rel[1] as i64 * 256 / ry as i64) as i32,
                  (rel[0] as i64 * 256 / rx as i64) as i32)
    };
    let start_angle = angle_of(start);
    let end_angle = angle_of(end);
    let pi = 205887i32;
    let mut delta = end_angle - start_angle;
    if sweep != 0 {
        while delta <= 0 {
            delta += 2 * pi;
        }
    } else {
        while delta >= 0 {
            delta -= 2 * pi;
        }
    }
    let steps = (delta.abs() / (pi / 16)).clamp(2, 64);
    for step in 1..=steps {
        if step == steps {
            sink_add_point(sink_slot, end);
            break;
        }
        let angle = start_angle + delta * step / steps;
        let (sin, cos) = gfx_sin_cos_rad(angle);
        let local = [
            (rx as i64 * cos as i64 / 65536) as i32,
            (ry as i64 * sin as i64 / 65536) as i32,
        ];
        let rotated = rotate(local, sin_phi, cos_phi);
        sink_add_point(sink_slot,
                       [centre[0] + rotated[0],
                        centre[1] + rotated[1]]);
    }
}

fn gfx_sink_call(process: usize, operation: u64, slot: usize,
                 a: &[u64; 12]) -> u64 {
    let index = slot - D2D_GEOMETRY_SINKS;
    let point_at = |at: u64| -> Option<[i32; 2]> {
        Some([gfx_fx_at(process, at, 0)?, gfx_fx_at(process, at, 4)?])
    };
    match operation {
        813 => { // SetFillMode
            if a[1] as u32 <= 1 {
                dx().gfx.sinks[index].fill_mode = a[1] as u32;
                let sink = dx().gfx.sinks[index];
                if sink.geometry != DX_NONE {
                    dx().gfx.geometries[sink.geometry
                        - D2D_GEOMETRIES].fill_mode = a[1] as u32;
                }
            }
            S_OK
        }
        814 => { // SetSegmentFlags
            if a[1] as u32 & !3 == 0 {
                dx().gfx.sinks[index].segment_flags = a[1] as u32;
            }
            S_OK
        }
        815 => { // BeginFigure(point packed, filled/hollow)
            let (Some(x), Some(y)) = (gfx_fx(a[1] as u32),
                                      gfx_fx((a[1] >> 32) as u32))
            else {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            };
            let sink = dx().gfx.sinks[index];
            if sink.closed || sink.in_figure
                || sink.geometry == DX_NONE
            {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            }
            let dest = sink.geometry - D2D_GEOMETRIES;
            let mut geom = dx().gfx.geometries[dest];
            if geom.figure_count >= GFX_GEOM_MAX_FIGURES
                || geom.point_count >= GFX_GEOM_MAX_POINTS
            {
                dx().gfx.sinks[index].error = true;
                serial::write(b"gfx: path refused, over 16 figures\n");
                return S_OK;
            }
            geom.figures[geom.figure_count] = GfxFigure {
                start: geom.point_count as u16, count: 1,
                closed: false, hollow: a[2] as u32 == 1,
            };
            geom.figure_count += 1;
            geom.points[geom.point_count] = [x, y];
            geom.point_flags[geom.point_count] = 0;
            geom.point_count += 1;
            geom.fill_mode = sink.fill_mode;
            dx().gfx.geometries[dest] = geom;
            dx().gfx.sinks[index].in_figure = true;
            dx().gfx.sinks[index].current = [x, y];
            S_OK
        }
        816 => { // AddLines(points, count)
            let count = (a[2] as u32 as usize).min(1024);
            for i in 0..count {
                let Some(p) = point_at(a[1] + i as u64 * 8) else {
                    dx().gfx.sinks[index].error = true;
                    return S_OK;
                };
                sink_add_point(slot, p);
            }
            sink_segment_done(slot, count);
            S_OK
        }
        817 => { // AddBeziers(segments, count): 24 bytes each
            let count = (a[2] as u32 as usize).min(256);
            for i in 0..count {
                let at = a[1] + i as u64 * 24;
                let (Some(p1), Some(p2), Some(p3)) = (
                    point_at(at), point_at(at + 8), point_at(at + 16),
                ) else {
                    dx().gfx.sinks[index].error = true;
                    return S_OK;
                };
                let p0 = dx().gfx.sinks[index].current;
                sink_cubic(slot, p0, p1, p2, p3, 0);
            }
            sink_segment_done(slot, count);
            S_OK
        }
        818 => { // EndFigure(open/closed)
            let sink = dx().gfx.sinks[index];
            if sink.in_figure && sink.geometry != DX_NONE {
                let dest = sink.geometry - D2D_GEOMETRIES;
                let mut geom = dx().gfx.geometries[dest];
                if geom.figure_count > 0 {
                    geom.figures[geom.figure_count - 1].closed =
                        a[1] as u32 == 1;
                }
                dx().gfx.geometries[dest] = geom;
                dx().gfx.sinks[index].in_figure = false;
            }
            S_OK
        }
        819 => { // Close
            let sink = dx().gfx.sinks[index];
            if sink.closed {
                return E_FAIL;
            }
            dx().gfx.sinks[index].closed = true;
            dx().gfx.sinks[index].in_figure = false;
            if sink.geometry != DX_NONE
                && dx().objects[sink.geometry].used
            {
                dx().gfx.geometries[sink.geometry - D2D_GEOMETRIES]
                    .path_state = 2;
            }
            if sink.error {
                serial::write(b"gfx: path Close reports an earlier sink error\n");
                E_FAIL
            } else {
                S_OK
            }
        }
        820 => { // AddLine(point packed)
            let (Some(x), Some(y)) = (gfx_fx(a[1] as u32),
                                      gfx_fx((a[1] >> 32) as u32))
            else {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            };
            sink_add_point(slot, [x, y]);
            sink_segment_done(slot, 1);
            S_OK
        }
        821 => { // AddBezier(segment*)
            let (Some(p1), Some(p2), Some(p3)) = (
                point_at(a[1]), point_at(a[1] + 8),
                point_at(a[1] + 16),
            ) else {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            };
            let p0 = dx().gfx.sinks[index].current;
            sink_cubic(slot, p0, p1, p2, p3, 0);
            sink_segment_done(slot, 1);
            S_OK
        }
        822 => { // AddQuadraticBezier(segment*)
            let (Some(p1), Some(p2)) =
                (point_at(a[1]), point_at(a[1] + 8))
            else {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            };
            let p0 = dx().gfx.sinks[index].current;
            sink_quadratic(slot, p0, p1, p2);
            sink_segment_done(slot, 1);
            S_OK
        }
        823 => { // AddQuadraticBeziers(segments, count)
            let count = (a[2] as u32 as usize).min(256);
            for i in 0..count {
                let at = a[1] + i as u64 * 16;
                let (Some(p1), Some(p2)) =
                    (point_at(at), point_at(at + 8))
                else {
                    dx().gfx.sinks[index].error = true;
                    return S_OK;
                };
                let p0 = dx().gfx.sinks[index].current;
                sink_quadratic(slot, p0, p1, p2);
            }
            sink_segment_done(slot, count);
            S_OK
        }
        824 => { // AddArc(segment*)
            let (Some(end), Some(size), Some(rotation)) = (
                point_at(a[1]), point_at(a[1] + 8),
                gfx_fx_at(process, a[1], 16),
            ) else {
                dx().gfx.sinks[index].error = true;
                return S_OK;
            };
            let sweep = gfx_get32(process, a[1] + 20).unwrap_or(0);
            let large = gfx_get32(process, a[1] + 24).unwrap_or(0);
            sink_arc(slot, end, size, rotation, sweep, large);
            sink_segment_done(slot, 1);
            S_OK
        }
        _ => E_NOTIMPL,
    }
}

fn gfx_create_geometry(process: usize, operation: u64,
                       a: &[u64; 12]) -> u64 {
    let mut geom = NO_GFX_GEOMETRY;
    let out = match operation {
        757 => { // CreateRectangleGeometry(rect*, out)
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            geom.kind = GFX_GEOM_RECT;
            geom.rect = rect;
            a[2]
        }
        758 => { // CreateRoundedRectangleGeometry(rounded*, out)
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let (Some(rx), Some(ry)) = (
                gfx_fx_at(process, a[1], 16),
                gfx_fx_at(process, a[1], 20),
            ) else {
                return E_INVALIDARG;
            };
            if rx < 0 || ry < 0 {
                return E_INVALIDARG;
            }
            geom.kind = GFX_GEOM_ROUNDED;
            geom.rect = rect;
            geom.radius = [rx, ry];
            a[2]
        }
        759 => { // CreateEllipseGeometry(ellipse*, out)
            let Some(shape) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            if shape[2] < 0 || shape[3] < 0 {
                return E_INVALIDARG;
            }
            geom.kind = GFX_GEOM_ELLIPSE;
            geom.center = [shape[0], shape[1]];
            geom.radius = [shape[2], shape[3]];
            a[2]
        }
        760 => { // CreateGeometryGroup(fill mode, geometries,
            // count, out)
            if a[1] as u32 > 1 {
                return E_INVALIDARG;
            }
            let count = a[3] as u32 as usize;
            if count == 0 || count > 4 {
                serial::write(b"gfx: CreateGeometryGroup refused, one to four source geometries\n");
                return E_INVALIDARG;
            }
            geom.kind = GFX_GEOM_GROUP;
            geom.fill_mode = a[1] as u32;
            for i in 0..count {
                let at = gfx_get64(process, a[2] + i as u64 * 8)
                    .unwrap_or(0);
                let Some(source) = gfx_geometry_slot(process, at)
                else {
                    return E_INVALIDARG;
                };
                geom.sources[i] = source;
            }
            geom.source_count = count;
            a[4]
        }
        761 => { // CreateTransformedGeometry(source, transform, out)
            let Some(source) = gfx_geometry_slot(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some(matrix) = gfx_transform_arg(process, a[2])
            else {
                return E_INVALIDARG;
            };
            geom.kind = GFX_GEOM_TRANSFORMED;
            geom.sources[0] = source;
            geom.source_count = 1;
            geom.transform = matrix;
            a[3]
        }
        762 => { // CreatePathGeometry(out)
            geom.kind = GFX_GEOM_PATH;
            a[1]
        }
        763 => { // CreateStrokeStyle(props, dashes, count, out)
            return gfx_create_stroke_style(process, a);
        }
        _ => return E_NOTIMPL,
    };
    if out == 0 {
        return E_POINTER;
    }
    gfx_out(process, out, 0);
    let Some(free) = gfx_free_in(D2D_GEOMETRIES..D2D_GRADIENT_STOPS)
    else {
        serial::write(b"gfx: CreateGeometry refused, four geometries at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.geometries[free - D2D_GEOMETRIES] = geom;
    for i in 0..geom.source_count {
        dx_addref(geom.sources[i]);
    }
    gfx_out_object(process, out, free, D2D_FACTORY)
}

fn gfx_create_stroke_style(process: usize, a: &[u64; 12]) -> u64 {
    if a[4] == 0 {
        return E_POINTER;
    }
    gfx_out(process, a[4], 0);
    let mut style = NO_GFX_STROKE_STYLE;
    if a[1] != 0 {
        let get = |offset: u64| gfx_get32(process, a[1] + offset);
        let (Some(start), Some(end), Some(dash_cap), Some(join),
             Some(miter), Some(dash_style), Some(dash_offset)) = (
            get(0), get(4), get(8), get(12), get(16), get(20), get(24),
        ) else {
            return E_INVALIDARG;
        };
        if start > 3 || end > 3 || dash_cap > 3 || join > 3
            || dash_style > 5
            || gfx_fx(miter).is_none_or(|v| v < 256)
            || gfx_fx(dash_offset).is_none()
        {
            return E_INVALIDARG;
        }
        style.start_cap = start;
        style.end_cap = end;
        style.dash_cap = dash_cap;
        style.line_join = join;
        style.miter_limit = miter;
        style.dash_style = dash_style;
        style.dash_offset = dash_offset;
    }
    let count = a[3] as u32 as usize;
    if count > 16 {
        serial::write(b"gfx: CreateStrokeStyle refused, at most 16 custom dashes\n");
        return E_INVALIDARG;
    }
    for i in 0..count {
        let Some(dash) = gfx_get32(process, a[2] + i as u64 * 4)
        else {
            return E_INVALIDARG;
        };
        if gfx_fx(dash).is_none_or(|v| v < 0) {
            return E_INVALIDARG;
        }
        style.dashes[i] = dash;
    }
    style.dash_count = count;
    let Some(free) = gfx_free_in(D2D_STROKE_STYLES..OLE_STORAGES) else {
        serial::write(b"gfx: CreateStrokeStyle refused, two stroke styles at a time\n");
        return E_OUTOFMEMORY;
    };
    dx().gfx.stroke_styles[free - D2D_STROKE_STYLES] = style;
    gfx_out_object(process, a[4], free, D2D_FACTORY)
}

fn gfx_geometry_method(process: usize, operation: u64, slot: usize,
                       a: &[u64; 12]) -> u64 {
    let geom = dx().gfx.geometries[slot - D2D_GEOMETRIES];
    match operation {
        796 | 797 => { // GetBounds / GetWidenedBounds(transform,
            // [width, style, tolerance,] out)
            let (transform_at, out) = if operation == 796 {
                (a[1], a[2])
            } else {
                (a[3], a[5])
            };
            if out == 0 {
                return E_POINTER;
            }
            let Some(transform) = gfx_transform_arg(process,
                                                    transform_at)
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let Some(mut bounds) = flat_bounds(
                flat_points(), flat_figures(), figures)
            else {
                // Empty geometry: inverted infinities, as
                // Direct2D reports them.
                for (i, bits) in [0x7f80_0000u32, 0x7f80_0000,
                                  0xff80_0000, 0xff80_0000]
                    .iter().enumerate()
                {
                    gfx_put32(process, out + i as u64 * 4, *bits);
                }
                return S_OK;
            };
            if operation == 797 {
                let width = gfx_fx(a[1] as u32).unwrap_or(0).max(0);
                let grow = width / 2 + width / 2;
                bounds = [bounds[0] - grow, bounds[1] - grow,
                          bounds[2] + grow, bounds[3] + grow];
            }
            if gfx_put_rect(process, out, bounds) {
                S_OK
            } else {
                E_POINTER
            }
        }
        798 => { // StrokeContainsPoint(point, width, style,
            // transform, out)
            if a[5] == 0 {
                return E_POINTER;
            }
            let (Some(x), Some(y)) = (gfx_fx(a[1] as u32),
                                      gfx_fx((a[1] >> 32) as u32))
            else {
                return E_INVALIDARG;
            };
            let width = gfx_fx(a[2] as u32).unwrap_or(0);
            if width < 0 {
                return E_INVALIDARG;
            }
            let Some(style) = gfx_style_of(process, a[3]) else {
                return E_INVALIDARG;
            };
            let Some(transform) = gfx_transform_arg(process, a[4])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let inside = flat_stroke_contains(
                flat_points(), flat_figures(), figures, [x, y],
                width, style);
            gfx_out(process, a[5], inside as u64);
            S_OK
        }
        799 => { // FillContainsPoint(point, transform, tolerance,
            // out)
            if a[4] == 0 {
                return E_POINTER;
            }
            let (Some(x), Some(y)) = (gfx_fx(a[1] as u32),
                                      gfx_fx((a[1] >> 32) as u32))
            else {
                return E_INVALIDARG;
            };
            let Some(transform) = gfx_transform_arg(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, fill_mode)) =
                gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let inside = flat_fill_contains(
                flat_points(), flat_figures(), figures, fill_mode,
                [x, y]);
            gfx_out(process, a[4], inside as u64);
            S_OK
        }
        800 => { // CompareWithGeometry(other, transform,
            // tolerance, out relation)
            if a[4] == 0 {
                return E_POINTER;
            }
            let Some(other) = gfx_geometry_slot(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some(transform) = gfx_transform_arg(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let Some((a_points, a_figures, a_fill)) =
                gfx_flatten(slot, [256, 0, 0, 256, 0, 0])
            else {
                return E_OUTOFMEMORY;
            };
            let cmp_points = unsafe {
                &mut *ptr::addr_of_mut!(GFX_CMP_POINTS)
            };
            let cmp_figures = unsafe {
                &mut *ptr::addr_of_mut!(GFX_CMP_FIGURES)
            };
            cmp_points[..a_points]
                .copy_from_slice(&flat_points()[..a_points]);
            cmp_figures[..a_figures]
                .copy_from_slice(&flat_figures()[..a_figures]);
            let Some((_, b_figures, b_fill)) =
                gfx_flatten(other, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let relation = flat_compare(
                cmp_points, cmp_figures, a_figures, a_fill,
                flat_points(), flat_figures(), b_figures, b_fill);
            gfx_out(process, a[4], relation as u64);
            S_OK
        }
        801 => { // Simplify(option, transform, tolerance, sink)
            if a[1] as u32 > 1 {
                return E_INVALIDARG;
            }
            let Some(transform) = gfx_transform_arg(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, fill_mode)) =
                gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            // Lines-only output is a valid simplification for
            // both options; curves are already flattened.
            gfx_write_to_sink(process, a[4], flat_points(),
                              flat_figures(), figures, fill_mode)
        }
        802 => {
            serial::write(b"gfx: Tessellate refused, no tessellation sink Flow can call\n");
            E_NOTIMPL
        }
        803 => {
            serial::write(b"gfx: CombineWithGeometry refused, boolean geometry clipping is not built\n");
            E_NOTIMPL
        }
        804 => { // Outline(transform, tolerance, sink)
            let Some(transform) = gfx_transform_arg(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, fill_mode)) =
                gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            gfx_write_to_sink(process, a[3], flat_points(),
                              flat_figures(), figures, fill_mode)
        }
        805 => { // ComputeArea(transform, tolerance, out float)
            if a[3] == 0 {
                return E_POINTER;
            }
            let Some(transform) = gfx_transform_arg(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let area2 = flat_area2(flat_points(), flat_figures(),
                                   figures).abs();
            // area * 256 = area2 / 512.
            gfx_put32(process, a[3],
                      gfx_float_bits(area2 / 512));
            S_OK
        }
        806 => { // ComputeLength(transform, tolerance, out float)
            if a[3] == 0 {
                return E_POINTER;
            }
            let Some(transform) = gfx_transform_arg(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let length = flat_length(flat_points(), flat_figures(),
                                     figures);
            gfx_put32(process, a[3],
                      gfx_float_bits(length as i64));
            S_OK
        }
        807 => { // ComputePointAtLength(length, transform,
            // tolerance, point out, tangent out)
            let length = gfx_fx(a[1] as u32).unwrap_or(0);
            let Some(transform) = gfx_transform_arg(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(
                slot, [256, 0, 0, 256, 0, 0])
            else {
                return E_OUTOFMEMORY;
            };
            let Some((point, tangent)) = flat_point_at(
                flat_points(), flat_figures(), figures, length)
            else {
                return E_FAIL;
            };
            let (px, py) = gfx_apply_affine(transform, point[0],
                                            point[1]);
            if a[4] != 0 && !gfx_put_point(process, a[4], [px, py]) {
                return E_POINTER;
            }
            if a[5] != 0 {
                let (tx, ty) = gfx_apply_affine(
                    [transform[0], transform[1], transform[2],
                     transform[3], 0, 0], tangent[0], tangent[1]);
                let len = gfx_dist([0, 0], [tx, ty]).max(1);
                if !gfx_put_point(process, a[5],
                                  [tx * 256 / len, ty * 256 / len]) {
                    return E_POINTER;
                }
            }
            S_OK
        }
        808 => { // Widen(width, style, transform, tolerance, sink)
            let width = gfx_fx(a[1] as u32).unwrap_or(0);
            if width <= 0 {
                return E_INVALIDARG;
            }
            let Some(style) = gfx_style_of(process, a[2]) else {
                return E_INVALIDARG;
            };
            let Some(transform) = gfx_transform_arg(process, a[3])
            else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(slot, transform)
            else {
                return E_OUTOFMEMORY;
            };
            let Some((_, out_figs)) =
                gfx_stroke_outline(figures, width, style)
            else {
                return E_OUTOFMEMORY;
            };
            gfx_write_to_sink(process, a[5], out_points(),
                              out_figures(), out_figs, 1)
        }
        809 => { // Specific 17 by kind
            match geom.kind {
                GFX_GEOM_RECT => {
                    if gfx_put_rect(process, a[1], geom.rect) {
                        S_OK
                    } else {
                        E_POINTER
                    }
                }
                GFX_GEOM_ROUNDED => {
                    if !gfx_put_rect(process, a[1], geom.rect) {
                        return E_POINTER;
                    }
                    gfx_put32(process, a[1] + 16,
                              gfx_float_bits(geom.radius[0] as i64));
                    gfx_put32(process, a[1] + 20,
                              gfx_float_bits(geom.radius[1] as i64));
                    S_OK
                }
                GFX_GEOM_ELLIPSE => {
                    if !gfx_put_point(process, a[1], geom.center) {
                        return E_POINTER;
                    }
                    gfx_put32(process, a[1] + 8,
                              gfx_float_bits(geom.radius[0] as i64));
                    gfx_put32(process, a[1] + 12,
                              gfx_float_bits(geom.radius[1] as i64));
                    S_OK
                }
                GFX_GEOM_GROUP => geom.fill_mode as u64,
                GFX_GEOM_TRANSFORMED => {
                    if a[1] == 0 {
                        return E_POINTER;
                    }
                    dx_addref(geom.sources[0]);
                    gfx_out(process, a[1],
                            dx_address(geom.sources[0]));
                    S_OK
                }
                GFX_GEOM_PATH => { // Open(sink out)
                    if a[1] == 0 {
                        return E_POINTER;
                    }
                    gfx_out(process, a[1], 0);
                    if geom.path_state != 0 {
                        serial::write(b"gfx: path Open refused, the path was already opened\n");
                        return E_FAIL;
                    }
                    let Some(free) = gfx_free_in(
                        D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES)
                    else {
                        serial::write(b"gfx: path Open refused, two sinks at a time\n");
                        return E_OUTOFMEMORY;
                    };
                    dx().gfx.sinks[free - D2D_GEOMETRY_SINKS] =
                        GfxSink {
                            geometry: slot, fill_mode: geom.fill_mode,
                            segment_flags: 0, in_figure: false,
                            current: [0; 2], closed: false,
                            error: false,
                        };
                    dx().gfx.geometries[slot - D2D_GEOMETRIES]
                        .path_state = 1;
                    gfx_out_object(process, a[1], free, D2D_FACTORY)
                }
                _ => E_NOTIMPL,
            }
        }
        810 => { // Specific 18 by kind
            match geom.kind {
                GFX_GEOM_GROUP => geom.source_count as u64,
                GFX_GEOM_TRANSFORMED => {
                    if gfx_put_matrix(process, a[1], geom.transform) {
                        S_OK
                    } else {
                        E_POINTER
                    }
                }
                GFX_GEOM_PATH => { // Stream(sink)
                    let Some((_, figures, fill_mode)) = gfx_flatten(
                        slot, [256, 0, 0, 256, 0, 0])
                    else {
                        return E_OUTOFMEMORY;
                    };
                    gfx_write_to_sink(process, a[1], flat_points(),
                                      flat_figures(), figures,
                                      fill_mode)
                }
                _ => E_NOTIMPL,
            }
        }
        811 => { // Specific 19: group GetSourceGeometries,
            // path GetSegmentCount
            if geom.kind == GFX_GEOM_PATH {
                return geom.segment_count as u64;
            }
            if geom.kind != GFX_GEOM_GROUP {
                return E_NOTIMPL;
            }
            let count = (a[2] as u32 as usize).min(geom.source_count);
            for i in 0..count {
                dx_addref(geom.sources[i]);
                if !gfx_out(process, a[1] + i as u64 * 8,
                            dx_address(geom.sources[i])) {
                    return E_POINTER;
                }
            }
            S_OK
        }
        812 => { // Specific 20: path GetFigureCount
            if geom.kind == GFX_GEOM_PATH {
                geom.figure_count as u64
            } else {
                E_NOTIMPL
            }
        }
        _ => E_NOTIMPL,
    }
}

fn gfx_target_geometry(process: usize, operation: u64,
                       target_slot: usize, target: &GfxTarget,
                       a: &[u64; 12]) -> u64 {
    match operation {
        764 => { // CreateGradientStopCollection(stops, count,
            // gamma, extend, out)
            if a[5] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[5], 0);
            let count = a[2] as u32 as usize;
            if count == 0 || count > 16 || a[3] as u32 > 1
                || a[4] as u32 > 2
            {
                serial::write(b"gfx: CreateGradientStopCollection refused, one to 16 stops\n");
                return E_INVALIDARG;
            }
            let mut collection = NO_GFX_GRADIENT_STOPS;
            collection.count = count;
            collection.gamma = a[3] as u32;
            collection.extend = a[4] as u32;
            for i in 0..count {
                for j in 0..5 {
                    let Some(bits) = gfx_get32(
                        process, a[1] + (i * 20 + j * 4) as u64)
                    else {
                        return E_INVALIDARG;
                    };
                    if gfx_fx(bits).is_none() {
                        return E_INVALIDARG;
                    }
                    collection.stops[i][j] = bits;
                }
            }
            // Direct2D paints stops sorted by position.
            for i in 1..count {
                let mut j = i;
                while j > 0
                    && gfx_fx(collection.stops[j][0]).unwrap_or(0)
                        < gfx_fx(collection.stops[j - 1][0])
                            .unwrap_or(0)
                {
                    collection.stops.swap(j, j - 1);
                    j -= 1;
                }
            }
            let Some(free) = gfx_free_in(
                D2D_GRADIENT_STOPS..D2D_GRADIENT_BRUSHES)
            else {
                serial::write(b"gfx: CreateGradientStopCollection refused, two collections at a time\n");
                return E_OUTOFMEMORY;
            };
            dx().gfx.gradient_stops[free - D2D_GRADIENT_STOPS] =
                collection;
            gfx_out_object(process, a[5], free, D2D_FACTORY)
        }
        765 | 766 => { // CreateLinear/RadialGradientBrush(props,
            // brush props, collection, out)
            if a[4] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[4], 0);
            let Some(collection) = dx_object(process, a[3])
                .filter(|s| (D2D_GRADIENT_STOPS
                    ..D2D_GRADIENT_BRUSHES).contains(s))
            else {
                return E_INVALIDARG;
            };
            let Some((opacity, transform)) =
                gfx_brush_props(process, a[2])
            else {
                return E_INVALIDARG;
            };
            let mut brush = NO_GFX_GRADIENT_BRUSH;
            brush.radial = operation == 766;
            brush.collection = collection;
            brush.opacity = opacity;
            brush.transform = transform;
            let point = |offset: u64| -> Option<[i32; 2]> {
                Some([gfx_fx_at(process, a[1], offset)?,
                      gfx_fx_at(process, a[1], offset + 4)?])
            };
            let (Some(pa), Some(pb)) = (point(0), point(8)) else {
                return E_INVALIDARG;
            };
            brush.a = pa;
            brush.b = pb;
            if brush.radial {
                let (Some(rx), Some(ry)) = (
                    gfx_fx_at(process, a[1], 16),
                    gfx_fx_at(process, a[1], 20),
                ) else {
                    return E_INVALIDARG;
                };
                if rx < 0 || ry < 0 {
                    return E_INVALIDARG;
                }
                brush.radius = [rx, ry];
            }
            let Some(free) = gfx_free_in(D2D_GRADIENT_BRUSHES..D2D_LAYERS)
            else {
                serial::write(b"gfx: CreateGradientBrush refused, two gradient brushes at a time\n");
                return E_OUTOFMEMORY;
            };
            dx().gfx.gradient_brushes[free - D2D_GRADIENT_BRUSHES] =
                brush;
            dx_addref(collection);
            gfx_out_object(process, a[4], free, D2D_FACTORY)
        }
        767 => { // CreateLayer(size*, out)
            if a[2] == 0 {
                return E_POINTER;
            }
            gfx_out(process, a[2], 0);
            let mut layer = NO_GFX_LAYER;
            if a[1] != 0 {
                let (Some(w), Some(h)) = (
                    gfx_fx_at(process, a[1], 0),
                    gfx_fx_at(process, a[1], 4),
                ) else {
                    return E_INVALIDARG;
                };
                if w < 0 || h < 0 || w > 4096 * 256 || h > 4096 * 256
                {
                    return E_INVALIDARG;
                }
                layer.size = [w, h];
            }
            let Some(free) = gfx_free_in(D2D_LAYERS..D2D_GEOMETRY_SINKS)
            else {
                serial::write(b"gfx: CreateLayer refused, two layers at a time\n");
                return E_OUTOFMEMORY;
            };
            dx().gfx.layers[free - D2D_LAYERS] = layer;
            gfx_out_object(process, a[2], free, D2D_FACTORY)
        }
        768 => { // DrawGeometry(geometry, brush, width, style)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let Some(geometry) = gfx_geometry_slot(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some(paint) = gfx_paint(process, a[2]) else {
                return E_INVALIDARG;
            };
            let width = gfx_fx(a[3] as u32).unwrap_or(256).max(1);
            let Some(style) = gfx_style_of(process, a[4]) else {
                return E_INVALIDARG;
            };
            let Some((_, figures, _)) = gfx_flatten(
                geometry, [256, 0, 0, 256, 0, 0])
            else {
                serial::write(b"gfx: DrawGeometry refused, geometry over 4096 flattened points\n");
                return E_OUTOFMEMORY;
            };
            let Some((points, out_figs)) =
                gfx_stroke_outline(figures, width, style)
            else {
                serial::write(b"gfx: DrawGeometry refused, stroke outline over bounds\n");
                return E_OUTOFMEMORY;
            };
            gfx_out_to_flat(out_figs);
            gfx_flat_to_device(target, points);
            gfx_fill_flat(target, &paint, None, out_figs, 1);
            S_OK
        }
        769 => { // FillGeometry(geometry, brush, opacity brush)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let Some(geometry) = gfx_geometry_slot(process, a[1])
            else {
                return E_INVALIDARG;
            };
            let Some(paint) = gfx_paint(process, a[2]) else {
                return E_INVALIDARG;
            };
            let opacity = if a[3] == 0 {
                None
            } else {
                match gfx_paint(process, a[3]) {
                    Some(p) => Some(p),
                    None => return E_INVALIDARG,
                }
            };
            let Some((points, figures, fill_mode)) = gfx_flatten(
                geometry, [256, 0, 0, 256, 0, 0])
            else {
                serial::write(b"gfx: FillGeometry refused, geometry over 4096 flattened points\n");
                return E_OUTOFMEMORY;
            };
            gfx_flat_to_device(target, points);
            gfx_fill_flat(target, &paint, opacity.as_ref(), figures,
                          fill_mode);
            S_OK
        }
        770 => { // FillOpacityMask(bitmap, brush, content, dest*,
            // source*)
            if !target.drawing {
                return DXGI_ERROR_INVALID_CALL;
            }
            let Some(bitmap_slot) = dx_object(process, a[1])
                .filter(|s| (D2D_BITMAPS..D2D_BITMAP_BRUSHES)
                    .contains(s))
            else {
                return E_INVALIDARG;
            };
            let Some(paint) = gfx_paint(process, a[2]) else {
                return E_INVALIDARG;
            };
            if a[3] as u32 > 2 {
                return E_INVALIDARG;
            }
            let bitmap = dx().gfx.bitmaps[bitmap_slot - D2D_BITMAPS];
            let (sx0, sy0, sx1, sy1) = if a[5] == 0 {
                (0, 0,
                 bitmap.w * 256 * 96 * 256 / bitmap.dpi_x.max(1),
                 bitmap.h * 256 * 96 * 256 / bitmap.dpi_y.max(1))
            } else {
                let Some(rect) = gfx_rect_at(process, a[5]) else {
                    return E_INVALIDARG;
                };
                (rect[0], rect[1], rect[2], rect[3])
            };
            let (dx0, dy0, dx1, dy1) = if a[4] == 0 {
                (0, 0, sx1 - sx0, sy1 - sy0)
            } else {
                let Some(rect) = gfx_rect_at(process, a[4]) else {
                    return E_INVALIDARG;
                };
                (rect[0], rect[1], rect[2], rect[3])
            };
            if sx1 <= sx0 || sy1 <= sy0 || dx1 <= dx0 || dy1 <= dy0 {
                return S_OK;
            }
            let (ex0, ey0) = gfx_device(target, dx0, dy0);
            let (ex1, ey1) = gfx_device(target, dx1, dy1);
            let canvas = gfx_canvas(target);
            let clip = gfx_clip_px(target, &canvas);
            let x0 = (ex0 / 256).max(clip[0]);
            let y0 = (ey0 / 256).max(clip[1]);
            let x1 = ((ex1 + 255) / 256).min(clip[2]);
            let y1 = ((ey1 + 255) / 256).min(clip[3]);
            for y in y0..y1 {
                for x in x0..x1 {
                    let u = sx0 as i64 + (x as i64 * 256 + 128
                        - ex0 as i64) * (sx1 - sx0) as i64
                        / (ex1 - ex0).max(1) as i64;
                    let v = sy0 as i64 + (y as i64 * 256 + 128
                        - ey0 as i64) * (sy1 - sy0) as i64
                        / (ey1 - ey0).max(1) as i64;
                    let fx = (u * bitmap.dpi_x as i64
                        / (96 * 256)) as i32;
                    let fy = (v * bitmap.dpi_y as i64
                        / (96 * 256)) as i32;
                    if fx < 0 || fy < 0 || fx >= bitmap.w * 256
                        || fy >= bitmap.h * 256
                    {
                        continue;
                    }
                    let px = gfx_bitmap_sample(bitmap_slot, fx, fy,
                                               0, 0, 0);
                    let mask_alpha = match a[3] as u32 {
                        // Graphics content: alpha; text natural /
                        // GDI compatible: the colour channels
                        // carry coverage on Flow's bitmaps.
                        0 => px[3] as u32,
                        _ => (px[0] as u32 + px[1] as u32
                            + px[2] as u32) / 3,
                    };
                    let (rgb, alpha) = gfx_paint_at(target, &paint,
                                                    x, y);
                    gfx_canvas_blend(&canvas, x, y, clip, rgb,
                                     alpha * mask_alpha / 255);
                }
            }
            S_OK
        }
        771 => gfx_push_layer(process, target_slot, target, a),
        772 => gfx_pop_layer(process, target_slot, target),
        _ => E_NOTIMPL,
    }
}

/// PushLayer(params*, layer): a real offscreen buffer over the
/// content bounds.  Void in Direct2D; a refusal is logged and
/// nothing is pushed.
fn gfx_push_layer(process: usize, target_slot: usize,
                  target: &GfxTarget, a: &[u64; 12]) -> u64 {
    if !target.drawing {
        serial::write(b"gfx: PushLayer refused, not drawing\n");
        return S_OK;
    }
    if target.layer_depth >= 2 {
        serial::write(b"gfx: PushLayer refused, two layers deep\n");
        return S_OK;
    }
    if a[1] == 0 {
        serial::write(b"gfx: PushLayer refused, no parameters\n");
        return S_OK;
    }
    // D2D1_LAYER_PARAMETERS: contentBounds 0, geometricMask 16,
    // maskAntialiasMode 24, maskTransform 28, opacity 52,
    // opacityBrush 56, layerOptions 64.
    let raw = |offset: u64| gfx_get32(process, a[1] + offset)
        .unwrap_or(0);
    let infinite = raw(0) == 0xff80_0000 && raw(4) == 0xff80_0000
        && raw(8) == 0x7f80_0000 && raw(12) == 0x7f80_0000;
    let underlying = gfx_canvas_underlying(target);
    let bounds = if infinite {
        [0, 0, underlying.w, underlying.h]
    } else {
        let Some(rect) = gfx_rect_at(process, a[1]) else {
            serial::write(b"gfx: PushLayer refused, content bounds not finite\n");
            return S_OK;
        };
        let (x0, y0) = gfx_device(target, rect[0], rect[1]);
        let (x1, y1) = gfx_device(target, rect[2], rect[3]);
        [x0.min(x1) / 256, y0.min(y1) / 256,
         (x0.max(x1) + 255) / 256, (y0.max(y1) + 255) / 256]
    };
    // Intersect with the canvas below and the current clip.
    let below = gfx_canvas(target);
    let clip = gfx_clip_px(target, &below);
    let bounds = [
        bounds[0].max(clip[0]).max(below.ox),
        bounds[1].max(clip[1]).max(below.oy),
        bounds[2].min(clip[2]).min(below.ox + below.w),
        bounds[3].min(clip[3]).min(below.oy + below.h),
    ];
    let w = (bounds[2] - bounds[0]).clamp(0, GFX_LAYER_MAX_W);
    let h = (bounds[3] - bounds[1]).clamp(0, GFX_LAYER_MAX_H);
    let mask_at = gfx_get64(process, a[1] + 16).unwrap_or(0);
    let mask = if mask_at == 0 {
        DX_NONE
    } else {
        match gfx_geometry_slot(process, mask_at) {
            Some(slot) => slot,
            None => {
                serial::write(b"gfx: PushLayer refused, mask is not a geometry\n");
                return S_OK;
            }
        }
    };
    let mask_antialias = raw(24);
    if mask_antialias > 1 {
        return S_OK;
    }
    let mask_transform = match gfx_matrix_at(process, a[1] + 28) {
        Some(matrix) if gfx_matrix_affine_ok(matrix) => matrix,
        _ if mask == DX_NONE => [256, 0, 0, 256, 0, 0],
        _ => {
            serial::write(b"gfx: PushLayer refused, mask transform not invertible\n");
            return S_OK;
        }
    };
    let opacity = gfx_fx(raw(52)).unwrap_or(256).clamp(0, 256);
    let opacity_brush_at = gfx_get64(process, a[1] + 56).unwrap_or(0);
    let opacity_brush = if opacity_brush_at == 0 {
        DX_NONE
    } else {
        match dx_object(process, opacity_brush_at)
            .filter(|s| gfx_paint(process, dx_address(*s)).is_some())
        {
            Some(slot) => slot,
            None => {
                serial::write(b"gfx: PushLayer refused, opacity brush is not a brush\n");
                return S_OK;
            }
        }
    };
    if raw(64) & !1 != 0 {
        serial::write(b"gfx: PushLayer refused, unknown layer options\n");
        return S_OK;
    }
    let layer = if a[2] == 0 {
        DX_NONE
    } else {
        match dx_object(process, a[2])
            .filter(|s| (D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(s))
        {
            Some(slot) => slot,
            None => {
                serial::write(b"gfx: PushLayer refused, not a layer\n");
                return S_OK;
            }
        }
    };
    if layer != DX_NONE
        && dx().gfx.layers[layer - D2D_LAYERS].in_use
    {
        serial::write(b"gfx: PushLayer refused, layer already pushed\n");
        return S_OK;
    }
    let depth = target.layer_depth;
    // Clear the layer buffer over its bounds.
    let pool = unsafe { &mut *ptr::addr_of_mut!(GFX_LAYER_PIXELS) };
    let base = depth * 1600 * 854 * 4;
    for y in 0..h {
        let row = base + (y * GFX_LAYER_MAX_W) as usize * 4;
        pool[row..row + w as usize * 4].fill(0);
    }
    for held in [mask, opacity_brush, layer] {
        if held != DX_NONE {
            dx_addref(held);
        }
    }
    if layer != DX_NONE {
        dx().gfx.layers[layer - D2D_LAYERS].in_use = true;
    }
    let held = gfx_target_mut(target_slot).unwrap();
    held.layer_stack[depth] = GfxLayerUse {
        bounds: [bounds[0], bounds[1], bounds[0] + w, bounds[1] + h],
        w, h,
        prev_clip: held.clip,
        prev_clip_depth: held.clip_depth,
        opacity,
        mask,
        mask_transform,
        mask_antialias,
        opacity_brush,
        layer,
    };
    held.layer_depth = depth + 1;
    // Drawing inside the layer clips to its bounds.
    held.clip = Some([
        bounds[0] * 256, bounds[1] * 256,
        (bounds[0] + w) * 256, (bounds[1] + h) * 256,
    ]);
    held.clip_stack = [None; 4];
    held.clip_depth = 0;
    S_OK
}

/// PopLayer: composite the layer over what is below it with
/// layer opacity, opacity brush and geometric mask.
fn gfx_pop_layer(process: usize, target_slot: usize,
                 target: &GfxTarget) -> u64 {
    if target.layer_depth == 0 {
        serial::write(b"gfx: PopLayer refused, no layer is pushed\n");
        return S_OK;
    }
    let depth = target.layer_depth - 1;
    let use_ = *target.layer_stack.get(depth).unwrap();
    // Mask geometry flattened to device space once.
    let mask_figures = if use_.mask != DX_NONE {
        match gfx_flatten(use_.mask, use_.mask_transform) {
            Some((points, figures, fill_mode)) => {
                gfx_flat_to_device(target, points);
                Some((figures, fill_mode))
            }
            None => None,
        }
    } else {
        None
    };
    let opacity_paint = if use_.opacity_brush != DX_NONE {
        gfx_paint(process, dx_address(use_.opacity_brush))
    } else {
        None
    };
    // Destination: the outer layer, or the underlying canvas.
    let mut below_target = *target;
    below_target.layer_depth = depth;
    below_target.clip = use_.prev_clip;
    let dest = gfx_canvas(&below_target);
    let clip = gfx_clip_px(&below_target, &dest);
    let layer_canvas = GfxCanvas {
        kind: GFX_TARGET_LAYER, wic_slot: depth,
        w: use_.w, h: use_.h, ox: use_.bounds[0], oy: use_.bounds[1],
    };
    for y in use_.bounds[1]..use_.bounds[1] + use_.h {
        // Mask coverage for this row from scanline intervals.
        let mask_coverage = unsafe {
            &mut *ptr::addr_of_mut!(GFX_COVERAGE)
        };
        mask_coverage[..1600].fill(0);
        if let Some((figures, fill_mode)) = mask_figures {
            let subrows: &[i32] = if use_.mask_antialias == 0 {
                &[64, 192]
            } else {
                &[128]
            };
            let weight = 256 / subrows.len() as u32;
            for &sub in subrows {
                let sy = y * 256 + sub;
                let crossings = unsafe {
                    &mut *ptr::addr_of_mut!(GFX_CROSSINGS)
                };
                let mut count = 0usize;
                for f in 0..figures {
                    let figure = flat_figures()[f];
                    if figure.hollow || figure.count < 2 {
                        continue;
                    }
                    let n = figure.count as usize;
                    for i in 0..n {
                        let a = flat_points()
                            [figure.start as usize + i];
                        let b = flat_points()
                            [figure.start as usize + (i + 1) % n];
                        if a[1] == b[1] {
                            continue;
                        }
                        let (lo, hi, delta) = if a[1] < b[1] {
                            (a[1], b[1], 1)
                        } else {
                            (b[1], a[1], -1)
                        };
                        if sy < lo || sy >= hi {
                            continue;
                        }
                        let x = a[0] as i64 + (sy - a[1]) as i64
                            * (b[0] - a[0]) as i64
                            / (b[1] - a[1]) as i64;
                        if count < GFX_FLAT_MAX_POINTS {
                            crossings[count] = (x, delta);
                            count += 1;
                        }
                    }
                }
                crossings[..count].sort_unstable_by_key(|c| c.0);
                let mut winding = 0i32;
                let mut parity = false;
                for i in 0..count.saturating_sub(1) {
                    winding += crossings[i].1;
                    parity = !parity;
                    let inside = if fill_mode == 1 {
                        winding != 0
                    } else {
                        parity
                    };
                    if !inside {
                        continue;
                    }
                    let xa = crossings[i].0;
                    let xb = crossings[i + 1].0;
                    let px0 = ((xa.div_euclid(256)) as i32)
                        .max(use_.bounds[0]).max(0);
                    let px1 = ((xb.div_euclid(256)) as i32 + 1)
                        .min(use_.bounds[0] + use_.w).min(1600);
                    for px in px0..px1 {
                        let overlap = (xb.min((px as i64 + 1) * 256)
                            - xa.max(px as i64 * 256)).clamp(0, 256);
                        mask_coverage[px as usize] +=
                            overlap as u32 * weight / 256;
                    }
                }
            }
        }
        for x in use_.bounds[0]..use_.bounds[0] + use_.w {
            let px = gfx_canvas_get(&layer_canvas, x, y);
            if px[3] == 0 {
                continue;
            }
            let mut alpha = px[3] as u32 * use_.opacity as u32 / 255;
            if mask_figures.is_some() {
                let cov = if (0..1600).contains(&x) {
                    mask_coverage[x as usize].min(256)
                } else {
                    0
                };
                alpha = alpha * cov / 256;
            }
            if let Some(brush) = &opacity_paint {
                alpha = alpha
                    * gfx_paint_at(target, brush, x, y).1 / 256;
            }
            if alpha > 0 {
                gfx_canvas_blend(&dest, x, y, clip,
                                 [px[0] as u32, px[1] as u32,
                                  px[2] as u32], alpha);
            }
        }
    }
    // Restore clip state and give the references back.
    let held = gfx_target_mut(target_slot).unwrap();
    held.layer_depth = depth;
    held.clip = use_.prev_clip;
    held.clip_depth = use_.prev_clip_depth;
    held.layer_stack[depth] = NO_GFX_LAYER_USE;
    if use_.layer != DX_NONE {
        dx().gfx.layers[use_.layer - D2D_LAYERS].in_use = false;
    }
    for held_slot in [use_.mask, use_.opacity_brush, use_.layer] {
        if held_slot != DX_NONE && dx().objects[held_slot].used {
            dx_release(process, held_slot);
        }
    }
    S_OK
}

/// DrawLine with a stroke style: a one-segment stroke outline.
fn gfx_stroke_line(process: usize, target: &GfxTarget,
                   p0: [i32; 2], p1: [i32; 2], paint: &GfxPaint,
                   width: i32, style_at: u64) -> u64 {
    let Some(style) = gfx_style_of(process, style_at) else {
        return E_INVALIDARG;
    };
    flat_points()[0] = p0;
    flat_points()[1] = p1;
    flat_flags()[0] = 0;
    flat_flags()[1] = 0;
    flat_figures()[0] = FlatFigure {
        start: 0, count: 2, closed: false, hollow: false,
    };
    let Some((points, out_figs)) = gfx_stroke_outline(1, width, style)
    else {
        return E_OUTOFMEMORY;
    };
    gfx_out_to_flat(out_figs);
    gfx_flat_to_device(target, points);
    gfx_fill_flat(target, paint, None, out_figs, 1);
    S_OK
}

/// DrawRectangle/RoundedRectangle/Ellipse with a stroke style:
/// the shape outline stroked as a closed figure.
fn gfx_stroke_shape(process: usize, operation: u64,
                    target: &GfxTarget, a: &[u64; 12],
                    paint: &GfxPaint, width: i32) -> u64 {
    let Some(style) = gfx_style_of(process, a[4]) else {
        return E_INVALIDARG;
    };
    let count = match operation {
        535 => {
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            flat_points()[0] = [rect[0], rect[1]];
            flat_points()[1] = [rect[2], rect[1]];
            flat_points()[2] = [rect[2], rect[3]];
            flat_points()[3] = [rect[0], rect[3]];
            4
        }
        537 => {
            let Some(rect) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let (Some(rx), Some(ry)) = (
                gfx_fx_at(process, a[1], 16),
                gfx_fx_at(process, a[1], 20),
            ) else {
                return E_INVALIDARG;
            };
            let pts = gfx_rounded_points(rect, [rx, ry]);
            flat_points()[..40].copy_from_slice(&pts);
            40
        }
        _ => {
            let Some(shape) = gfx_rect_at(process, a[1]) else {
                return E_INVALIDARG;
            };
            let pts = gfx_ellipse_points([shape[0], shape[1]],
                                         [shape[2], shape[3]]);
            flat_points()[..64].copy_from_slice(&pts);
            64
        }
    };
    for flag in flat_flags()[..count].iter_mut() {
        *flag = 0;
    }
    flat_figures()[0] = FlatFigure {
        start: 0, count: count as u16, closed: true, hollow: false,
    };
    let Some((points, out_figs)) = gfx_stroke_outline(1, width, style)
    else {
        return E_OUTOFMEMORY;
    };
    gfx_out_to_flat(out_figs);
    gfx_flat_to_device(target, points);
    gfx_fill_flat(target, paint, None, out_figs, 1);
    S_OK
}

/// Every geometry/gradient/layer method, routed from gfx_call
/// and from the factory/target/brush arms of gfx_d2d_call.
fn gfx_geometry_call(process: usize, _state: &mut State,
                     operation: u64, slot: usize,
                     a: &[u64; 12]) -> u64 {
    match operation {
        757..=763 => {
            if slot != D2D_FACTORY {
                return E_NOTIMPL;
            }
            gfx_create_geometry(process, operation, a)
        }
        764..=772 => {
            let Some(target) = gfx_target_of(slot) else {
                return E_NOTIMPL;
            };
            gfx_target_geometry(process, operation, slot, &target, a)
        }
        773..=776 => { // gradient-stop collection getters
            if !(D2D_GRADIENT_STOPS..D2D_GRADIENT_BRUSHES)
                .contains(&slot)
            {
                return E_NOTIMPL;
            }
            let collection =
                dx().gfx.gradient_stops[slot - D2D_GRADIENT_STOPS];
            match operation {
                773 => collection.count as u64,
                774 => { // GetGradientStops(out, count)
                    let count = (a[2] as u32 as usize)
                        .min(collection.count);
                    for i in 0..count {
                        for j in 0..5 {
                            if !gfx_put32(
                                process,
                                a[1] + (i * 20 + j * 4) as u64,
                                collection.stops[i][j])
                            {
                                return E_POINTER;
                            }
                        }
                    }
                    S_OK
                }
                775 => collection.gamma as u64,
                _ => collection.extend as u64,
            }
        }
        777..=785 | 523 | 525..=528 => {
            // Gradient brush methods, brush base included.
            if !(D2D_GRADIENT_BRUSHES..D2D_LAYERS).contains(&slot) {
                return E_NOTIMPL;
            }
            let index = slot - D2D_GRADIENT_BRUSHES;
            let brush = dx().gfx.gradient_brushes[index];
            match operation {
                523 => gfx_get_factory(process, a),
                525 => {
                    if gfx_fx(a[1] as u32).is_some() {
                        dx().gfx.gradient_brushes[index].opacity =
                            a[1] as u32;
                    }
                    S_OK
                }
                526 => brush.opacity as u64,
                527 => {
                    if let Some(matrix) = gfx_matrix_at(process, a[1])
                    {
                        if gfx_matrix_affine_ok(matrix) {
                            dx().gfx.gradient_brushes[index]
                                .transform = matrix;
                        } else {
                            serial::write(b"gfx: brush transform refused, not invertible or out of bounds\n");
                        }
                    }
                    S_OK
                }
                528 => {
                    if gfx_put_matrix(process, a[1], brush.transform) {
                        S_OK
                    } else {
                        E_POINTER
                    }
                }
                777 => { // SetStartPoint / SetCenter (packed)
                    let (Some(x), Some(y)) = (
                        gfx_fx(a[1] as u32),
                        gfx_fx((a[1] >> 32) as u32),
                    ) else {
                        return S_OK;
                    };
                    dx().gfx.gradient_brushes[index].a = [x, y];
                    S_OK
                }
                778 => { // SetEndPoint / SetGradientOriginOffset
                    let (Some(x), Some(y)) = (
                        gfx_fx(a[1] as u32),
                        gfx_fx((a[1] >> 32) as u32),
                    ) else {
                        return S_OK;
                    };
                    dx().gfx.gradient_brushes[index].b = [x, y];
                    S_OK
                }
                779 => gfx_packed_point(brush.a),
                780 => gfx_packed_point(brush.b),
                781 => { // GetGradientStopCollection(out)
                    if a[1] == 0 {
                        return E_POINTER;
                    }
                    dx_addref(brush.collection);
                    gfx_out(process, a[1], dx_address(brush.collection));
                    S_OK
                }
                782 | 783 => { // SetRadiusX / SetRadiusY
                    if !brush.radial {
                        return E_NOTIMPL;
                    }
                    if let Some(radius) = gfx_fx(a[1] as u32) {
                        if radius >= 0 {
                            dx().gfx.gradient_brushes[index]
                                .radius[operation as usize - 782] =
                                radius;
                        }
                    }
                    S_OK
                }
                _ => { // GetRadiusX / GetRadiusY (float return)
                    if !brush.radial {
                        return E_NOTIMPL;
                    }
                    gfx_float_bits(
                        brush.radius[operation as usize - 784] as i64)
                        as u64
                }
            }
        }
        786 => { // layer GetSize, packed
            if !(D2D_LAYERS..D2D_GEOMETRY_SINKS).contains(&slot) {
                return E_NOTIMPL;
            }
            gfx_packed_point(dx().gfx.layers[slot - D2D_LAYERS].size)
        }
        787..=795 => { // stroke style getters
            if !(D2D_STROKE_STYLES..OLE_STORAGES).contains(&slot) {
                return E_NOTIMPL;
            }
            let style = dx().gfx.stroke_styles[slot - D2D_STROKE_STYLES];
            match operation {
                787 => style.start_cap as u64,
                788 => style.end_cap as u64,
                789 => style.dash_cap as u64,
                790 => style.miter_limit as u64,
                791 => style.line_join as u64,
                792 => style.dash_offset as u64,
                793 => style.dash_style as u64,
                794 => style.dash_count as u64,
                _ => { // GetDashes(out, count)
                    let count = (a[2] as u32 as usize)
                        .min(style.dash_count);
                    for i in 0..count {
                        if !gfx_put32(process, a[1] + i as u64 * 4,
                                      style.dashes[i]) {
                            return E_POINTER;
                        }
                    }
                    S_OK
                }
            }
        }
        796..=812 => {
            if !(D2D_GEOMETRIES..D2D_GRADIENT_STOPS).contains(&slot) {
                return E_NOTIMPL;
            }
            if operation == 796 || operation == 797
                || operation == 798 || operation == 799
                || operation == 800 || operation == 801
                || operation == 802 || operation == 803
                || operation == 804 || operation == 805
                || operation == 806 || operation == 807
                || operation == 808 || operation == 809
                || operation == 810 || operation == 811
                || operation == 812
            {
                gfx_geometry_method(process, operation, slot, a)
            } else {
                E_NOTIMPL
            }
        }
        813..=824 => {
            if !(D2D_GEOMETRY_SINKS..D2D_STROKE_STYLES).contains(&slot)
            {
                return E_NOTIMPL;
            }
            gfx_sink_call(process, operation, slot, a)
        }
        _ => E_NOTIMPL,
    }
}
