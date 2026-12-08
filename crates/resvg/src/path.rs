// Copyright 2019 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use crate::render::Context;

pub fn render(
    path: &usvg::Path,
    blend_mode: tiny_skia::BlendMode,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    if !path.is_visible() {
        return;
    }

    if path.paint_order() == usvg::PaintOrder::FillAndStroke {
        fill_path(path, blend_mode, ctx, transform, pixmap);
        stroke_path(path, blend_mode, ctx, transform, pixmap);
    } else {
        stroke_path(path, blend_mode, ctx, transform, pixmap);
        fill_path(path, blend_mode, ctx, transform, pixmap);
    }
}

pub fn fill_path(
    path: &usvg::Path,
    blend_mode: tiny_skia::BlendMode,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let fill = path.fill()?;

    // Horizontal and vertical lines cannot be filled. Skip.
    if path.data().bounds().width() == 0.0 || path.data().bounds().height() == 0.0 {
        return None;
    }

    let rule = match fill.rule() {
        usvg::FillRule::NonZero => tiny_skia::FillRule::Winding,
        usvg::FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
    };

    let pattern_tile;
    let mut paint = tiny_skia::Paint::default();
    match fill.paint() {
        usvg::Paint::Color(c) => {
            paint.set_color_rgba8(c.red, c.green, c.blue, fill.opacity().to_u8());
        }
        usvg::Paint::LinearGradient(lg) => {
            paint.shader = convert_linear_gradient(lg, fill.opacity())?;
        }
        usvg::Paint::RadialGradient(rg) => {
            paint.shader = convert_radial_gradient(rg, fill.opacity())?;
        }
        usvg::Paint::Pattern(pattern) => {
            pattern_tile = render_pattern_pixmap(pattern, ctx, transform)?;
            paint.shader = tiny_skia::Pattern::new(
                pattern_tile.pixmap.as_ref(),
                tiny_skia::SpreadMode::Repeat,
                tiny_skia::FilterQuality::Bicubic,
                fill.opacity().get(),
                pattern_tile.transform,
            );
        }
    }
    paint.anti_alias = path.rendering_mode().use_shape_antialiasing();
    paint.blend_mode = blend_mode;

    pixmap.fill_path(path.data(), &paint, rule, transform, None);
    Some(())
}

fn stroke_path(
    path: &usvg::Path,
    blend_mode: tiny_skia::BlendMode,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let stroke = path.stroke()?;
    let pattern_tile;
    let mut paint = tiny_skia::Paint::default();
    match stroke.paint() {
        usvg::Paint::Color(c) => {
            paint.set_color_rgba8(c.red, c.green, c.blue, stroke.opacity().to_u8());
        }
        usvg::Paint::LinearGradient(lg) => {
            paint.shader = convert_linear_gradient(lg, stroke.opacity())?;
        }
        usvg::Paint::RadialGradient(rg) => {
            paint.shader = convert_radial_gradient(rg, stroke.opacity())?;
        }
        usvg::Paint::Pattern(pattern) => {
            pattern_tile = render_pattern_pixmap(pattern, ctx, transform)?;
            paint.shader = tiny_skia::Pattern::new(
                pattern_tile.pixmap.as_ref(),
                tiny_skia::SpreadMode::Repeat,
                tiny_skia::FilterQuality::Bicubic,
                stroke.opacity().get(),
                pattern_tile.transform,
            );
        }
    }
    paint.anti_alias = path.rendering_mode().use_shape_antialiasing();
    paint.blend_mode = blend_mode;

    let stroke = stroke.to_tiny_skia();
    if stroke.width < 0.0 {
        return None;
    }

    // `PixmapMut::stroke_path` draws a thin stroke as a hairline and turns any other into an outline (dashed first) that it
    // fills. The outline depends only on the path and the resolution scale, so it is made once and kept, and filled here as
    // `stroke_path` fills it: the same bytes.
    if treat_as_hairline(&paint, &stroke, transform) {
        pixmap.stroke_path(path.data(), &paint, &stroke, transform, None);
        return Some(());
    }

    let res_scale = tiny_skia::PathStroker::compute_resolution_scale(&transform);
    let key = (path as *const usvg::Path as usize, res_scale.to_bits());
    let outline = match ctx.cache.outline(key) {
        Some(outline) => outline,
        None => {
            let dashed;
            let source = match stroke.dash {
                Some(ref dash) => {
                    dashed = path.data().dash(dash, res_scale)?;
                    &dashed
                }
                None => path.data(),
            };
            let outline = std::sync::Arc::new(source.stroke(&stroke, res_scale)?);
            ctx.cache.insert_outline(key, outline.clone());
            outline
        }
    };
    pixmap.fill_path(&outline, &paint, tiny_skia::FillRule::Winding, transform, None);

    Some(())
}

/// Whether `tiny-skia` draws a stroke of this width as a hairline (the same test as its `treat_as_hairline`).
fn treat_as_hairline(
    paint: &tiny_skia::Paint,
    stroke: &tiny_skia::Stroke,
    mut ts: tiny_skia::Transform,
) -> bool {
    fn fast_len(p: tiny_skia::Point) -> f32 {
        let mut x = p.x.abs();
        let mut y = p.y.abs();
        if x < y {
            std::mem::swap(&mut x, &mut y);
        }
        x + y * 0.5
    }

    if stroke.width == 0.0 {
        return true;
    }
    if !paint.anti_alias {
        return false;
    }

    ts.tx = 0.0;
    ts.ty = 0.0;
    let mut points = [
        tiny_skia::Point::from_xy(stroke.width, 0.0),
        tiny_skia::Point::from_xy(0.0, stroke.width),
    ];
    ts.map_points(&mut points);
    fast_len(points[0]) <= 1.0 && fast_len(points[1]) <= 1.0
}

fn convert_linear_gradient(
    gradient: &usvg::LinearGradient,
    opacity: usvg::Opacity,
) -> Option<tiny_skia::Shader<'_>> {
    let (mode, points) = convert_base_gradient(gradient, opacity)?;

    let shader = tiny_skia::LinearGradient::new(
        (gradient.x1(), gradient.y1()).into(),
        (gradient.x2(), gradient.y2()).into(),
        points,
        mode,
        gradient.transform(),
    )?;

    Some(shader)
}

fn convert_radial_gradient(
    gradient: &usvg::RadialGradient,
    opacity: usvg::Opacity,
) -> Option<tiny_skia::Shader<'_>> {
    let (mode, points) = convert_base_gradient(gradient, opacity)?;

    let shader = tiny_skia::RadialGradient::new(
        (gradient.fx(), gradient.fy()).into(),
        gradient.fr().get(),
        (gradient.cx(), gradient.cy()).into(),
        gradient.r().get(),
        points,
        mode,
        gradient.transform(),
    )?;

    Some(shader)
}

fn convert_base_gradient(
    gradient: &usvg::BaseGradient,
    opacity: usvg::Opacity,
) -> Option<(tiny_skia::SpreadMode, Vec<tiny_skia::GradientStop>)> {
    let mode = match gradient.spread_method() {
        usvg::SpreadMethod::Pad => tiny_skia::SpreadMode::Pad,
        usvg::SpreadMethod::Reflect => tiny_skia::SpreadMode::Reflect,
        usvg::SpreadMethod::Repeat => tiny_skia::SpreadMode::Repeat,
    };

    let mut points = Vec::with_capacity(gradient.stops().len());
    for stop in gradient.stops() {
        let alpha = stop.opacity() * opacity;
        let color = tiny_skia::Color::from_rgba8(
            stop.color().red,
            stop.color().green,
            stop.color().blue,
            alpha.to_u8(),
        );
        points.push((stop.offset().get(), color));
    }

    if gradient.color_interpolation() == usvg::ColorInterpolation::LinearRGB {
        points = linear_rgb_stops(&points);
    }

    let points = points
        .into_iter()
        .map(|(offset, color)| tiny_skia::GradientStop::new(offset, color))
        .collect();

    Some((mode, points))
}

fn linear_rgb_stops(stops: &[(f32, tiny_skia::Color)]) -> Vec<(f32, tiny_skia::Color)> {
    const MAX_DEPTH: u8 = 8;
    const TOLERANCE: f32 = 0.5 / 255.0;

    type Rgba = [f32; 4];

    fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    fn to_linear(c: Rgba) -> Rgba {
        let f = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                libm::powf((v + 0.055) / 1.055, 2.4)
            }
        };
        [f(c[0]), f(c[1]), f(c[2]), c[3]]
    }

    fn to_srgb(c: Rgba) -> Rgba {
        let f = |v: f32| {
            if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * libm::powf(v, 1.0 / 2.4) - 0.055
            }
        };
        [f(c[0]), f(c[1]), f(c[2]), c[3]]
    }

    fn split(
        (a, b): (Rgba, Rgba),
        (pos_a, pos_b): (f32, f32),
        (t0, c0): (f32, Rgba),
        (t1, c1): (f32, Rgba),
        depth: u8,
        out: &mut Vec<(f32, tiny_skia::Color)>,
    ) {
        let t = (t0 + t1) / 2.0;
        let exact = to_srgb(mix(a, b, t));
        let approx = mix(c0, c1, 0.5);
        let close = (0..3).all(|i| (exact[i] - approx[i]).abs() <= TOLERANCE);
        if close || depth == MAX_DEPTH {
            return;
        }

        split((a, b), (pos_a, pos_b), (t0, c0), (t, exact), depth + 1, out);
        if let Some(color) = tiny_skia::Color::from_rgba(exact[0], exact[1], exact[2], exact[3]) {
            out.push((pos_a + (pos_b - pos_a) * t, color));
        }
        split((a, b), (pos_a, pos_b), (t, exact), (t1, c1), depth + 1, out);
    }

    let rgba = |c: tiny_skia::Color| [c.red(), c.green(), c.blue(), c.alpha()];

    let mut out = Vec::with_capacity(stops.len());
    for pair in stops.windows(2) {
        let (c0, c1) = (rgba(pair[0].1), rgba(pair[1].1));
        let positions = (pair[0].0, pair[1].0);
        out.push(pair[0]);
        if positions.0 < positions.1 {
            let colors = (to_linear(c0), to_linear(c1));
            split(colors, positions, (0.0, c0), (1.0, c1), 0, &mut out);
        }
    }
    out.extend(stops.last());
    out
}

fn render_pattern_pixmap(
    pattern: &usvg::Pattern,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
) -> Option<std::sync::Arc<crate::render::PatternTile>> {
    let (sx, sy) = {
        let ts2 = transform.pre_concat(pattern.transform());
        ts2.get_scale()
    };

    // The tile depends on the pattern and the scale only, not on where the path is.
    let key = crate::render::pattern_key(pattern, sx, sy, ctx.max_bbox);
    if let Some(tile) = ctx.cache.pattern(key) {
        return Some(tile);
    }

    let rect = pattern.rect();
    let img_size = tiny_skia::IntSize::from_wh(
        (rect.width() * sx).round() as u32,
        (rect.height() * sy).round() as u32,
    )?;

    let tile_pixels = u64::from(img_size.width()) * u64::from(img_size.height());
    if tile_pixels > ctx.max_layer_pixels {
        log::warn!(
            "A pattern tile of {} pixels is over the limit of {}. Skipped.",
            tile_pixels,
            ctx.max_layer_pixels
        );
        return None;
    }

    let mut pixmap = tiny_skia::Pixmap::new(img_size.width(), img_size.height())?;

    let sx = img_size.width() as f32 / rect.width();
    let sy = img_size.height() as f32 / rect.height();
    let transform = tiny_skia::Transform::from_scale(sx, sy);
    let pattern_ctx = Context {
        max_bbox: ctx.max_bbox,
        needed_bbox: tiny_skia::IntRect::from_xywh(0, 0, pixmap.width(), pixmap.height())?,
        max_layer_pixels: ctx.max_layer_pixels,
        cache: ctx.cache,
        prepared: None,
    };
    crate::render::render_nodes(pattern.root(), &pattern_ctx, transform, &mut pixmap.as_mut());

    let mut ts = tiny_skia::Transform::default();
    ts = ts.pre_concat(pattern.transform());
    ts = ts.pre_translate(rect.x(), rect.y());
    ts = ts.pre_scale(1.0 / sx, 1.0 / sy);

    let tile = std::sync::Arc::new(crate::render::PatternTile {
        pixmap,
        transform: ts,
    });
    ctx.cache.insert_pattern(key, tile.clone());
    Some(tile)
}
