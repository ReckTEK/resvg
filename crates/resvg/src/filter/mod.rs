// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::rc::Rc;

use filtra::cpu;
use rgb::{FromSlice, RGBA8};
use tiny_skia::IntRect;
use usvg::filtra_types as ft;
use usvg::{ApproxEqUlps, ApproxZeroUlps};

mod color_matrix;
mod component_transfer;
mod composite;
mod convolve_matrix;
mod displacement_map;
mod lighting;
mod morphology;
mod spec_blur;
mod turbulence;

/// An image reference.
///
/// Image pixels should be stored in RGBA order.
///
/// Some filters will require premultiplied channels, some not.
/// See specific filter documentation for details.
#[derive(Clone, Copy)]
pub struct ImageRef<'a> {
    data: &'a [RGBA8],
    width: u32,
    height: u32,
}

impl<'a> ImageRef<'a> {
    /// Creates a new image reference.
    ///
    /// Doesn't clone the provided data.
    #[inline]
    pub fn new(width: u32, height: u32, data: &'a [RGBA8]) -> Self {
        ImageRef {
            data,
            width,
            height,
        }
    }

    #[inline]
    fn alpha_at(&self, x: u32, y: u32) -> i16 {
        self.data[(self.width * y + x) as usize].a as i16
    }
}

/// A mutable `ImageRef` variant.
pub struct ImageRefMut<'a> {
    data: &'a mut [RGBA8],
    width: u32,
    height: u32,
}

impl<'a> ImageRefMut<'a> {
    /// Creates a new mutable image reference.
    ///
    /// Doesn't clone the provided data.
    #[inline]
    pub fn new(width: u32, height: u32, data: &'a mut [RGBA8]) -> Self {
        ImageRefMut {
            data,
            width,
            height,
        }
    }

    #[inline]
    fn pixel_at(&self, x: u32, y: u32) -> RGBA8 {
        self.data[(self.width * y + x) as usize]
    }

    #[inline]
    fn pixel_at_mut(&mut self, x: u32, y: u32) -> &mut RGBA8 {
        &mut self.data[(self.width * y + x) as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorSpace {
    SRGB,
    LinearRGB,
}

impl From<ft::ColorInterpolation> for ColorSpace {
    fn from(ci: ft::ColorInterpolation) -> Self {
        match ci {
            ft::ColorInterpolation::Srgb => ColorSpace::SRGB,
            ft::ColorInterpolation::Auto | ft::ColorInterpolation::LinearRgb => {
                ColorSpace::LinearRGB
            }
        }
    }
}

#[derive(Debug)]
pub(crate) enum Error {
    InvalidRegion,
    NoResults,
}

trait PixmapExt: Sized {
    fn try_create(width: u32, height: u32) -> Result<tiny_skia::Pixmap, Error>;
    fn copy_region(&self, region: IntRect) -> Result<tiny_skia::Pixmap, Error>;
    fn clear(&mut self);
    fn into_srgb(&mut self);
    fn into_linear_rgb(&mut self);
}

impl PixmapExt for tiny_skia::Pixmap {
    fn try_create(width: u32, height: u32) -> Result<tiny_skia::Pixmap, Error> {
        tiny_skia::Pixmap::new(width, height).ok_or(Error::InvalidRegion)
    }

    fn copy_region(&self, region: IntRect) -> Result<tiny_skia::Pixmap, Error> {
        let rect = IntRect::from_xywh(region.x(), region.y(), region.width(), region.height())
            .ok_or(Error::InvalidRegion)?;
        self.clone_rect(rect).ok_or(Error::InvalidRegion)
    }

    fn clear(&mut self) {
        self.fill(tiny_skia::Color::TRANSPARENT);
    }

    fn into_srgb(&mut self) {
        demultiply_alpha(self.data_mut().as_rgba_mut());
        from_linear_rgb(self.data_mut().as_rgba_mut());
        multiply_alpha(self.data_mut().as_rgba_mut());
    }

    fn into_linear_rgb(&mut self) {
        demultiply_alpha(self.data_mut().as_rgba_mut());
        into_linear_rgb(self.data_mut().as_rgba_mut());
        multiply_alpha(self.data_mut().as_rgba_mut());
    }
}

/// Multiplies provided pixels alpha.
fn multiply_alpha(data: &mut [RGBA8]) {
    for p in data {
        let a = p.a as f32 / 255.0;
        p.b = (p.b as f32 * a + 0.5) as u8;
        p.g = (p.g as f32 * a + 0.5) as u8;
        p.r = (p.r as f32 * a + 0.5) as u8;
    }
}

/// Demultiplies provided pixels alpha.
fn demultiply_alpha(data: &mut [RGBA8]) {
    for p in data {
        let a = p.a as f32 / 255.0;
        p.b = (p.b as f32 / a + 0.5) as u8;
        p.g = (p.g as f32 / a + 0.5) as u8;
        p.r = (p.r as f32 / a + 0.5) as u8;
    }
}

/// Precomputed sRGB to LinearRGB table.
#[rustfmt::skip]
const SRGB_TO_LINEAR_RGB_TABLE: &[u8; 256] = &[
    0,   0,   0,   0,   0,   0,  0,    1,   1,   1,   1,   1,   1,   1,   1,   1,
    1,   1,   2,   2,   2,   2,  2,    2,   2,   2,   3,   3,   3,   3,   3,   3,
    4,   4,   4,   4,   4,   5,  5,    5,   5,   6,   6,   6,   6,   7,   7,   7,
    8,   8,   8,   8,   9,   9,  9,   10,  10,  10,  11,  11,  12,  12,  12,  13,
    13,  13,  14,  14,  15,  15,  16,  16,  17,  17,  17,  18,  18,  19,  19,  20,
    20,  21,  22,  22,  23,  23,  24,  24,  25,  25,  26,  27,  27,  28,  29,  29,
    30,  30,  31,  32,  32,  33,  34,  35,  35,  36,  37,  37,  38,  39,  40,  41,
    41,  42,  43,  44,  45,  45,  46,  47,  48,  49,  50,  51,  51,  52,  53,  54,
    55,  56,  57,  58,  59,  60,  61,  62,  63,  64,  65,  66,  67,  68,  69,  70,
    71,  72,  73,  74,  76,  77,  78,  79,  80,  81,  82,  84,  85,  86,  87,  88,
    90,  91,  92,  93,  95,  96,  97,  99, 100, 101, 103, 104, 105, 107, 108, 109,
    111, 112, 114, 115, 116, 118, 119, 121, 122, 124, 125, 127, 128, 130, 131, 133,
    134, 136, 138, 139, 141, 142, 144, 146, 147, 149, 151, 152, 154, 156, 157, 159,
    161, 163, 164, 166, 168, 170, 171, 173, 175, 177, 179, 181, 183, 184, 186, 188,
    190, 192, 194, 196, 198, 200, 202, 204, 206, 208, 210, 212, 214, 216, 218, 220,
    222, 224, 226, 229, 231, 233, 235, 237, 239, 242, 244, 246, 248, 250, 253, 255,
];

/// Precomputed LinearRGB to sRGB table.
#[rustfmt::skip]
const LINEAR_RGB_TO_SRGB_TABLE: &[u8; 256] = &[
    0,  13,  22,  28,  34,  38,  42,  46,  50,  53,  56,  59,  61,  64,  66,  69,
    71,  73,  75,  77,  79,  81,  83,  85,  86,  88,  90,  92,  93,  95,  96,  98,
    99, 101, 102, 104, 105, 106, 108, 109, 110, 112, 113, 114, 115, 117, 118, 119,
    120, 121, 122, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136,
    137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 148, 149, 150, 151,
    152, 153, 154, 155, 155, 156, 157, 158, 159, 159, 160, 161, 162, 163, 163, 164,
    165, 166, 167, 167, 168, 169, 170, 170, 171, 172, 173, 173, 174, 175, 175, 176,
    177, 178, 178, 179, 180, 180, 181, 182, 182, 183, 184, 185, 185, 186, 187, 187,
    188, 189, 189, 190, 190, 191, 192, 192, 193, 194, 194, 195, 196, 196, 197, 197,
    198, 199, 199, 200, 200, 201, 202, 202, 203, 203, 204, 205, 205, 206, 206, 207,
    208, 208, 209, 209, 210, 210, 211, 212, 212, 213, 213, 214, 214, 215, 215, 216,
    216, 217, 218, 218, 219, 219, 220, 220, 221, 221, 222, 222, 223, 223, 224, 224,
    225, 226, 226, 227, 227, 228, 228, 229, 229, 230, 230, 231, 231, 232, 232, 233,
    233, 234, 234, 235, 235, 236, 236, 237, 237, 238, 238, 238, 239, 239, 240, 240,
    241, 241, 242, 242, 243, 243, 244, 244, 245, 245, 246, 246, 246, 247, 247, 248,
    248, 249, 249, 250, 250, 251, 251, 251, 252, 252, 253, 253, 254, 254, 255, 255,
];

fn into_linear_rgb(data: &mut [RGBA8]) {
    for p in data {
        p.r = SRGB_TO_LINEAR_RGB_TABLE[p.r as usize];
        p.g = SRGB_TO_LINEAR_RGB_TABLE[p.g as usize];
        p.b = SRGB_TO_LINEAR_RGB_TABLE[p.b as usize];
    }
}

fn from_linear_rgb(data: &mut [RGBA8]) {
    for p in data {
        p.r = LINEAR_RGB_TO_SRGB_TABLE[p.r as usize];
        p.g = LINEAR_RGB_TO_SRGB_TABLE[p.g as usize];
        p.b = LINEAR_RGB_TO_SRGB_TABLE[p.b as usize];
    }
}

#[inline]
fn f32_bound(min: f32, val: f32, max: f32) -> f32 {
    debug_assert!(min.is_finite());
    debug_assert!(max.is_finite());

    if val > max {
        max
    } else if val >= min {
        val
    } else {
        // Catches `val < min` as well as a NaN `val`.
        min
    }
}

#[inline]
fn channel_u8(v: f32) -> u8 {
    (f32_bound(0.0, v, 1.0) * 255.0 + 0.5) as u8
}

#[inline]
pub(crate) fn to_usvg_color(c: ft::Color) -> usvg::Color {
    usvg::Color::new_rgb(channel_u8(c.r), channel_u8(c.g), channel_u8(c.b))
}

#[inline]
fn to_skia_color(c: ft::Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(
        channel_u8(c.r),
        channel_u8(c.g),
        channel_u8(c.b),
        channel_u8(c.a),
    )
}

#[derive(Clone)]
struct Image {
    /// Filter primitive result.
    ///
    /// All images have the same size which is equal to the current filter region.
    image: Rc<tiny_skia::Pixmap>,

    /// Image's region that has actual data.
    ///
    /// Region is in filter-region coordinates and not in global ones.
    ///
    /// Currently used only for `feTile`.
    region: IntRect,

    /// The current color space.
    color_space: ColorSpace,
}

impl Image {
    fn from_image(image: tiny_skia::Pixmap, color_space: ColorSpace) -> Self {
        let (w, h) = (image.width(), image.height());
        Image {
            image: Rc::new(image),
            region: IntRect::from_xywh(0, 0, w, h).unwrap(),
            color_space,
        }
    }

    fn into_color_space(self, color_space: ColorSpace) -> Result<Self, Error> {
        if color_space != self.color_space {
            let region = self.region;
            let mut image = self.take()?;

            match color_space {
                ColorSpace::SRGB => image.into_srgb(),
                ColorSpace::LinearRGB => image.into_linear_rgb(),
            }

            Ok(Image {
                image: Rc::new(image),
                region,
                color_space,
            })
        } else {
            Ok(self)
        }
    }

    fn take(self) -> Result<tiny_skia::Pixmap, Error> {
        match Rc::try_unwrap(self.image) {
            Ok(v) => Ok(v),
            Err(v) => Ok((*v).clone()),
        }
    }

    fn width(&self) -> u32 {
        self.image.width()
    }

    fn height(&self) -> u32 {
        self.image.height()
    }

    fn as_ref(&self) -> &tiny_skia::Pixmap {
        &self.image
    }
}

pub fn apply(
    filter: &usvg::filter::Filter,
    ctx: &crate::render::Context<'_>,
    ts: tiny_skia::Transform,
    source: &mut tiny_skia::Pixmap,
) {
    if !filter.modern() {
        apply_filtra(filter, ctx, ts, source);
        return;
    }

    let result = apply_modern(filter, ctx, ts, source);
    let result = result.and_then(|(image, region)| apply_to_canvas(image, region, source));

    // Clear on error.
    if result.is_err() {
        source.fill(tiny_skia::Color::TRANSPARENT);
    }

    match result {
        Ok(_) => {}
        Err(Error::InvalidRegion) => {
            log::warn!("Filter has an invalid region.");
        }
        Err(Error::NoResults) => {}
    }
}

/// Upstream `filtra`-backed filter execution when `Options::modern_units` is off.
fn apply_filtra(
    filter: &usvg::filter::Filter,
    ctx: &crate::render::Context<'_>,
    ts: tiny_skia::Transform,
    source: &mut tiny_skia::Pixmap,
) {
    let (sx, sy) = ts.get_scale();
    let transform = filtra::Transform::new(sx, sy, ts.tx, ts.ty);

    let (width, height) = (source.width(), source.height());
    let pixmap = cpu::PixmapMut::from_data(source.data_mut(), width, height);
    let mut pool = cpu::BufferPool::new(0);
    filtra::apply(
        filter,
        pixmap,
        &mut pool,
        transform,
        |root, subregion, rect, data| {
            render_filtra_image(root, ctx, subregion, transform, rect, data);
        },
    );
}

fn render_filtra_image(
    root: &usvg::Group,
    parent_ctx: &crate::render::Context<'_>,
    subregion: ft::Rect,
    transform: filtra::Transform,
    rect: filtra::IntRect,
    data: &mut [u8],
) {
    let (width, height) = (rect.width(), rect.height());
    let Some(mut target) = tiny_skia::PixmapMut::from_bytes(data, width, height) else {
        return;
    };

    // usvg places the content relative to the top-left corner of the subregion.
    let ts = tiny_skia::Transform::from_row(
        transform.sx,
        0.0,
        0.0,
        transform.sy,
        subregion.x * transform.sx + transform.tx - rect.x0 as f32,
        subregion.y * transform.sy + transform.ty - rect.y0 as f32,
    );
    let bbox = tiny_skia::IntRect::from_xywh(0, 0, width, height).unwrap();
    let ctx = crate::render::Context::new(bbox, bbox, parent_ctx.max_layer_pixels, parent_ctx.cache);

    crate::render::render_nodes(root, &ctx, ts, &mut target);
}

/// Portable, browser-compatible (`spec_blur`, `i + 1` turbulence, `libm`-only) filter execution
/// used when `Options::modern_units` is enabled.
fn apply_modern(
    filter: &usvg::filter::Filter,
    ctx: &crate::render::Context<'_>,
    ts: usvg::Transform,
    source: &tiny_skia::Pixmap,
) -> Result<(Image, IntRect), Error> {
    let region = filter
        .rect()
        .transform(ts)
        .map(|r| r.to_int_rect())
        .ok_or(Error::InvalidRegion)?;

    // The source pixmap is clamped to `max_bbox` in `render_layer`, so the filter
    // region (derived directly from the unclamped filter rect) can be larger than
    // the buffer we actually render into.
    let source_rect =
        IntRect::from_xywh(0, 0, source.width(), source.height()).ok_or(Error::InvalidRegion)?;
    let region = crate::geom::fit_to_rect(region, source_rect).ok_or(Error::InvalidRegion)?;

    let cropped_source = if region != source_rect {
        Some(source.copy_region(region)?)
    } else {
        None
    };
    let source = cropped_source.as_ref().unwrap_or(source);
    let output_region = region;
    let ts = ts.post_translate(-region.x() as f32, -region.y() as f32);
    let region = region.translate_to(0, 0).ok_or(Error::InvalidRegion)?;

    let user_subregions = filter.subregions();
    let mut results: Vec<Image> = Vec::with_capacity(filter.nodes().len());

    for (node, user_subregion) in filter.nodes().iter().zip(user_subregions) {
        let subregion = usvg::NonZeroRect::from_xywh(
            user_subregion.x,
            user_subregion.y,
            user_subregion.width,
            user_subregion.height,
        )
        .and_then(|r| r.transform(ts))
        .map(|r| r.to_int_rect())
        .ok_or(Error::InvalidRegion)?;

        let cs = ColorSpace::from(node.color_interpolation);
        let input0 = || {
            let input = node.inputs.first().copied().unwrap_or(ft::Input::SourceGraphic);
            get_input(input, region, source, &results)
        };
        let input1 = || {
            let input = node.inputs.get(1).copied().unwrap_or(ft::Input::SourceGraphic);
            get_input(input, region, source, &results)
        };

        let mut result = match &node.primitive {
            ft::Primitive::Blend(fe) => apply_blend(fe, cs, region, input0()?, input1()?),
            ft::Primitive::DropShadow(fe) => apply_drop_shadow(fe, cs, ts, input0()?),
            ft::Primitive::Flood(fe) => apply_flood(fe, region),
            ft::Primitive::GaussianBlur(fe) => apply_blur(fe, cs, ts, input0()?),
            ft::Primitive::Offset(fe) => apply_offset(fe, ts, input0()?),
            ft::Primitive::Composite(fe) => apply_composite(fe, cs, region, input0()?, input1()?),
            ft::Primitive::Merge(_) => apply_merge(&node.inputs, cs, region, source, &results),
            ft::Primitive::Tile(_) => apply_tile(input0()?, region),
            ft::Primitive::Image(root) => apply_image(root, ctx, region, subregion, ts),
            ft::Primitive::ComponentTransfer(fe) => apply_component_transfer(fe, cs, input0()?),
            ft::Primitive::ColorMatrix(fe) => apply_color_matrix(fe, cs, input0()?),
            ft::Primitive::ConvolveMatrix(fe) => apply_convolve_matrix(fe, cs, input0()?),
            ft::Primitive::Morphology(fe) => apply_morphology(fe, cs, ts, input0()?),
            ft::Primitive::DisplacementMap(fe) => {
                apply_displacement_map(fe, region, cs, ts, input0()?, input1()?)
            }
            ft::Primitive::Turbulence(fe) => apply_turbulence(fe, region, cs, ts),
            ft::Primitive::DiffuseLighting(fe) => {
                apply_diffuse_lighting(fe, region, cs, ts, input0()?)
            }
            ft::Primitive::SpecularLighting(fe) => {
                apply_specular_lighting(fe, region, cs, ts, input0()?)
            }
        }?;

        if region != subregion {
            let subregion2 = subregion.translate(-region.x(), -region.y()).unwrap();
            let color_space = result.color_space;

            let pixmap = {
                // This is cropping by clearing the pixels outside the subregion.
                let mut paint = tiny_skia::Paint::default();
                paint.set_color(tiny_skia::Color::BLACK);
                paint.blend_mode = tiny_skia::BlendMode::Clear;

                let mut pixmap = result.take()?;
                let w = pixmap.width() as f32;
                let h = pixmap.height() as f32;

                if let Some(rect) =
                    tiny_skia::Rect::from_ltrb(0.0, 0.0, w, (subregion2.y() as f32).min(h))
                {
                    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                }

                if let Some(rect) =
                    tiny_skia::Rect::from_ltrb(0.0, 0.0, (subregion2.x() as f32).min(w), h)
                {
                    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                }

                if let Some(rect) =
                    tiny_skia::Rect::from_ltrb((subregion2.right() as f32).max(0.0), 0.0, w, h)
                {
                    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                }

                if let Some(rect) =
                    tiny_skia::Rect::from_ltrb(0.0, (subregion2.bottom() as f32).max(0.0), w, h)
                {
                    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                }

                pixmap
            };

            result = Image {
                image: Rc::new(pixmap),
                region: subregion,
                color_space,
            };
        }

        results.push(result);
    }

    if let Some(image) = results.pop() {
        Ok((image, output_region))
    } else {
        Err(Error::NoResults)
    }
}

fn get_input(
    input: ft::Input,
    region: IntRect,
    source: &tiny_skia::Pixmap,
    results: &[Image],
) -> Result<Image, Error> {
    match input {
        ft::Input::SourceGraphic => Ok(Image {
            image: Rc::new(source.clone()),
            region,
            color_space: ColorSpace::SRGB,
        }),
        ft::Input::SourceAlpha => {
            let mut image = source.clone();
            // Set RGB to black. Keep alpha as is.
            for p in image.data_mut().as_rgba_mut() {
                p.r = 0;
                p.g = 0;
                p.b = 0;
            }

            Ok(Image {
                image: Rc::new(image),
                region,
                color_space: ColorSpace::SRGB,
            })
        }
        ft::Input::Result(index) => match results.get(index) {
            Some(v) => Ok(v.clone()),
            None => get_input(ft::Input::SourceGraphic, region, source, results),
        },
    }
}

trait PixmapToImageRef<'a> {
    fn as_image_ref(&'a self) -> ImageRef<'a>;
    fn as_image_ref_mut(&'a mut self) -> ImageRefMut<'a>;
}

impl<'a> PixmapToImageRef<'a> for tiny_skia::Pixmap {
    fn as_image_ref(&'a self) -> ImageRef<'a> {
        ImageRef::new(self.width(), self.height(), self.data().as_rgba())
    }

    fn as_image_ref_mut(&'a mut self) -> ImageRefMut<'a> {
        ImageRefMut::new(self.width(), self.height(), self.data_mut().as_rgba_mut())
    }
}

fn apply_drop_shadow(
    fe: &ft::DropShadow,
    cs: ColorSpace,
    ts: usvg::Transform,
    input: Image,
) -> Result<Image, Error> {
    let (dx, dy) = match scale_coordinates(fe.dx, fe.dy, ts) {
        Some(v) => v,
        None => return Ok(input),
    };

    let mut pixmap = tiny_skia::Pixmap::try_create(input.width(), input.height())?;
    let input_pixmap = input.into_color_space(cs)?.take()?;
    let mut shadow_pixmap = input_pixmap.clone();

    if let Some((std_dx, std_dy)) = resolve_std_dev(fe.std_dev_x, fe.std_dev_y, ts) {
        spec_blur::apply(std_dx, std_dy, shadow_pixmap.as_image_ref_mut());
    }

    // flood
    let color = to_skia_color(fe.color.with_opacity(fe.opacity));
    for p in shadow_pixmap.pixels_mut() {
        let mut color = color;
        color.apply_opacity(p.alpha() as f32 / 255.0);
        *p = color.premultiply().to_color_u8();
    }

    match cs {
        ColorSpace::SRGB => shadow_pixmap.into_srgb(),
        ColorSpace::LinearRGB => shadow_pixmap.into_linear_rgb(),
    }

    pixmap.draw_pixmap(
        dx as i32,
        dy as i32,
        shadow_pixmap.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    pixmap.draw_pixmap(
        0,
        0,
        input_pixmap.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    Ok(Image::from_image(pixmap, cs))
}

fn apply_blur(
    fe: &ft::GaussianBlur,
    cs: ColorSpace,
    ts: usvg::Transform,
    input: Image,
) -> Result<Image, Error> {
    let (std_dx, std_dy) = match resolve_std_dev(fe.std_dev_x, fe.std_dev_y, ts) {
        Some(v) => v,
        None => return Ok(input),
    };

    let mut pixmap = input.into_color_space(cs)?.take()?;
    spec_blur::apply(std_dx, std_dy, pixmap.as_image_ref_mut());

    Ok(Image::from_image(pixmap, cs))
}

fn apply_offset(fe: &ft::Offset, ts: usvg::Transform, input: Image) -> Result<Image, Error> {
    let (dx, dy) = match scale_coordinates(fe.dx, fe.dy, ts) {
        Some(v) => v,
        None => return Ok(input),
    };

    if dx.approx_zero_ulps(4) && dy.approx_zero_ulps(4) {
        return Ok(input);
    }

    let mut pixmap = tiny_skia::Pixmap::try_create(input.width(), input.height())?;
    pixmap.draw_pixmap(
        dx as i32,
        dy as i32,
        input.as_ref().as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    Ok(Image::from_image(pixmap, input.color_space))
}

fn convert_filter_blend_mode(mode: ft::BlendMode) -> tiny_skia::BlendMode {
    match mode {
        ft::BlendMode::Normal => tiny_skia::BlendMode::SourceOver,
        ft::BlendMode::Multiply => tiny_skia::BlendMode::Multiply,
        ft::BlendMode::Screen => tiny_skia::BlendMode::Screen,
        ft::BlendMode::Overlay => tiny_skia::BlendMode::Overlay,
        ft::BlendMode::Darken => tiny_skia::BlendMode::Darken,
        ft::BlendMode::Lighten => tiny_skia::BlendMode::Lighten,
        ft::BlendMode::ColorDodge => tiny_skia::BlendMode::ColorDodge,
        ft::BlendMode::ColorBurn => tiny_skia::BlendMode::ColorBurn,
        ft::BlendMode::HardLight => tiny_skia::BlendMode::HardLight,
        ft::BlendMode::SoftLight => tiny_skia::BlendMode::SoftLight,
        ft::BlendMode::Difference => tiny_skia::BlendMode::Difference,
        ft::BlendMode::Exclusion => tiny_skia::BlendMode::Exclusion,
        ft::BlendMode::Hue => tiny_skia::BlendMode::Hue,
        ft::BlendMode::Saturation => tiny_skia::BlendMode::Saturation,
        ft::BlendMode::Color => tiny_skia::BlendMode::Color,
        ft::BlendMode::Luminosity => tiny_skia::BlendMode::Luminosity,
    }
}

fn apply_blend(
    fe: &ft::Blend,
    cs: ColorSpace,
    region: IntRect,
    input1: Image,
    input2: Image,
) -> Result<Image, Error> {
    let input1 = input1.into_color_space(cs)?;
    let input2 = input2.into_color_space(cs)?;

    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    pixmap.draw_pixmap(
        0,
        0,
        input2.as_ref().as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    pixmap.draw_pixmap(
        0,
        0,
        input1.as_ref().as_ref(),
        &tiny_skia::PixmapPaint {
            blend_mode: convert_filter_blend_mode(fe.mode),
            ..tiny_skia::PixmapPaint::default()
        },
        tiny_skia::Transform::identity(),
        None,
    );

    Ok(Image::from_image(pixmap, cs))
}

fn apply_composite(
    fe: &ft::Composite,
    cs: ColorSpace,
    region: IntRect,
    input1: Image,
    input2: Image,
) -> Result<Image, Error> {
    use ft::CompositeOperator as Operator;

    let input1 = input1.into_color_space(cs)?;
    let input2 = input2.into_color_space(cs)?;

    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    if let Operator::Arithmetic { k1, k2, k3, k4 } = fe.operator {
        let pixmap1 = input1.take()?;
        let pixmap2 = input2.take()?;

        composite::arithmetic(
            k1,
            k2,
            k3,
            k4,
            pixmap1.as_image_ref(),
            pixmap2.as_image_ref(),
            pixmap.as_image_ref_mut(),
        );

        return Ok(Image::from_image(pixmap, cs));
    }

    pixmap.draw_pixmap(
        0,
        0,
        input2.as_ref().as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    let blend_mode = match fe.operator {
        Operator::Over => tiny_skia::BlendMode::SourceOver,
        Operator::In => tiny_skia::BlendMode::SourceIn,
        Operator::Out => tiny_skia::BlendMode::SourceOut,
        Operator::Atop => tiny_skia::BlendMode::SourceAtop,
        Operator::Xor => tiny_skia::BlendMode::Xor,
        Operator::Lighter => tiny_skia::BlendMode::Plus,
        Operator::Arithmetic { .. } => tiny_skia::BlendMode::SourceOver,
    };

    pixmap.draw_pixmap(
        0,
        0,
        input1.as_ref().as_ref(),
        &tiny_skia::PixmapPaint {
            blend_mode,
            ..tiny_skia::PixmapPaint::default()
        },
        tiny_skia::Transform::identity(),
        None,
    );

    Ok(Image::from_image(pixmap, cs))
}

fn apply_merge(
    inputs: &[ft::Input],
    cs: ColorSpace,
    region: IntRect,
    source: &tiny_skia::Pixmap,
    results: &[Image],
) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    for &input in inputs {
        let input = get_input(input, region, source, results)?;
        let input = input.into_color_space(cs)?;
        pixmap.draw_pixmap(
            0,
            0,
            input.as_ref().as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }

    Ok(Image::from_image(pixmap, cs))
}

fn apply_flood(fe: &ft::Flood, region: IntRect) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;
    pixmap.fill(to_skia_color(fe.color.with_opacity(fe.opacity)));

    Ok(Image::from_image(pixmap, ColorSpace::SRGB))
}

fn apply_tile(input: Image, region: IntRect) -> Result<Image, Error> {
    let subregion = input.region.translate(-region.x(), -region.y()).unwrap();

    let tile_pixmap = input.image.copy_region(subregion)?;
    let mut paint = tiny_skia::Paint::default();
    paint.shader = tiny_skia::Pattern::new(
        tile_pixmap.as_ref(),
        tiny_skia::SpreadMode::Repeat,
        tiny_skia::FilterQuality::Bicubic,
        1.0,
        tiny_skia::Transform::from_translate(subregion.x() as f32, subregion.y() as f32),
    );

    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;
    let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, region.width() as f32, region.height() as f32)
        .unwrap();
    pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);

    Ok(Image::from_image(pixmap, ColorSpace::SRGB))
}

fn apply_image(
    root: &usvg::Group,
    parent_ctx: &crate::render::Context<'_>,
    region: IntRect,
    subregion: IntRect,
    ts: usvg::Transform,
) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    let (sx, sy) = ts.get_scale();
    let transform = tiny_skia::Transform::from_row(
        sx,
        0.0,
        0.0,
        sy,
        subregion.x() as f32,
        subregion.y() as f32,
    );

    let bbox = tiny_skia::IntRect::from_xywh(0, 0, region.width(), region.height()).unwrap();
    let ctx = crate::render::Context::new(bbox, bbox, parent_ctx.max_layer_pixels, parent_ctx.cache);

    crate::render::render_nodes(root, &ctx, transform, &mut pixmap.as_mut());

    Ok(Image::from_image(pixmap, ColorSpace::SRGB))
}

fn apply_component_transfer(
    fe: &ft::ComponentTransfer,
    cs: ColorSpace,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = input.into_color_space(cs)?.take()?;

    demultiply_alpha(pixmap.data_mut().as_rgba_mut());
    component_transfer::apply(fe, pixmap.as_image_ref_mut());
    multiply_alpha(pixmap.data_mut().as_rgba_mut());

    Ok(Image::from_image(pixmap, cs))
}

fn apply_color_matrix(
    fe: &ft::ColorMatrix,
    cs: ColorSpace,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = input.into_color_space(cs)?.take()?;

    demultiply_alpha(pixmap.data_mut().as_rgba_mut());
    color_matrix::apply(fe, pixmap.as_image_ref_mut());
    multiply_alpha(pixmap.data_mut().as_rgba_mut());

    Ok(Image::from_image(pixmap, cs))
}

fn apply_convolve_matrix(
    fe: &ft::ConvolveMatrix,
    cs: ColorSpace,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = input.into_color_space(cs)?.take()?;

    if fe.preserve_alpha {
        demultiply_alpha(pixmap.data_mut().as_rgba_mut());
    }

    if !convolve_matrix::apply(fe, pixmap.as_image_ref_mut()) {
        pixmap.clear();
    }

    Ok(Image::from_image(pixmap, cs))
}

fn apply_morphology(
    fe: &ft::Morphology,
    cs: ColorSpace,
    ts: usvg::Transform,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = input.into_color_space(cs)?.take()?;

    if !(fe.radius_x > 0.0 && fe.radius_y > 0.0) {
        return Ok(Image::from_image(pixmap, cs));
    }

    let (rx, ry) = match scale_coordinates(fe.radius_x, fe.radius_y, ts) {
        Some(v) => v,
        None => return Ok(Image::from_image(pixmap, cs)),
    };

    if !(rx > 0.0 && ry > 0.0) {
        return Ok(Image::from_image(pixmap, cs));
    }

    morphology::apply(fe.operator, rx, ry, pixmap.as_image_ref_mut());

    Ok(Image::from_image(pixmap, cs))
}

fn apply_displacement_map(
    fe: &ft::DisplacementMap,
    region: IntRect,
    cs: ColorSpace,
    ts: usvg::Transform,
    input1: Image,
    input2: Image,
) -> Result<Image, Error> {
    let pixmap1 = input1.into_color_space(cs)?.take()?;
    let mut pixmap2 = input2.into_color_space(cs)?.take()?;

    // The displacement map must be read using non-premultiplied color values.
    demultiply_alpha(pixmap2.data_mut().as_rgba_mut());

    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    let (sx, sy) = match scale_coordinates(fe.scale, fe.scale, ts) {
        Some(v) => v,
        None => return Ok(Image::from_image(pixmap1, cs)),
    };

    displacement_map::apply(
        fe,
        sx,
        sy,
        pixmap1.as_image_ref(),
        pixmap2.as_image_ref(),
        pixmap.as_image_ref_mut(),
    );

    Ok(Image::from_image(pixmap, cs))
}

fn apply_turbulence(
    fe: &ft::Turbulence,
    region: IntRect,
    cs: ColorSpace,
    ts: usvg::Transform,
) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    let (sx, sy) = ts.get_scale();
    if sx.approx_zero_ulps(4) || sy.approx_zero_ulps(4) {
        return Ok(Image::from_image(pixmap, cs));
    }

    let (bfx, bfy) = if fe.base_frequency_x >= 0.0 && fe.base_frequency_y >= 0.0 {
        (fe.base_frequency_x as f64, fe.base_frequency_y as f64)
    } else {
        (0.0, 0.0)
    };
    let num_octaves = if fe.num_octaves < 0 {
        0
    } else {
        fe.num_octaves as u32
    };
    let seed = fe.seed.trunc() as i32;

    turbulence::apply(
        region.x() as f64 - ts.tx as f64,
        region.y() as f64 - ts.ty as f64,
        sx as f64,
        sy as f64,
        bfx,
        bfy,
        num_octaves,
        seed,
        fe.stitch_tiles,
        true,
        fe.kind == ft::TurbulenceType::FractalNoise,
        pixmap.as_image_ref_mut(),
    );

    multiply_alpha(pixmap.data_mut().as_rgba_mut());

    Ok(Image::from_image(pixmap, cs))
}

fn apply_diffuse_lighting(
    fe: &ft::DiffuseLighting,
    region: IntRect,
    cs: ColorSpace,
    ts: usvg::Transform,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    let light_source = transform_light_source(fe.light_source, region, ts);

    lighting::diffuse_lighting(
        fe,
        light_source,
        input.as_ref().as_image_ref(),
        pixmap.as_image_ref_mut(),
    );

    Ok(Image::from_image(pixmap, cs))
}

fn apply_specular_lighting(
    fe: &ft::SpecularLighting,
    region: IntRect,
    cs: ColorSpace,
    ts: usvg::Transform,
    input: Image,
) -> Result<Image, Error> {
    let mut pixmap = tiny_skia::Pixmap::try_create(region.width(), region.height())?;

    let light_source = transform_light_source(fe.light_source, region, ts);

    lighting::specular_lighting(
        fe,
        light_source,
        input.as_ref().as_image_ref(),
        pixmap.as_image_ref_mut(),
    );

    Ok(Image::from_image(pixmap, cs))
}

fn transform_light_source(
    mut source: ft::LightSource,
    region: IntRect,
    ts: usvg::Transform,
) -> ft::LightSource {
    use std::f32::consts::SQRT_2;

    match &mut source {
        ft::LightSource::Distant(..) => {}
        ft::LightSource::Point(light) => {
            let mut point = tiny_skia::Point::from_xy(light.x, light.y);
            ts.map_point(&mut point);
            light.x = point.x - region.x() as f32;
            light.y = point.y - region.y() as f32;
            light.z = light.z * (ts.sx * ts.sx + ts.sy * ts.sy).sqrt() / SQRT_2;
        }
        ft::LightSource::Spot(light) => {
            let sz = (ts.sx * ts.sx + ts.sy * ts.sy).sqrt() / SQRT_2;

            let mut point = tiny_skia::Point::from_xy(light.x, light.y);
            ts.map_point(&mut point);
            light.x = point.x - region.x() as f32;
            light.y = point.y - region.y() as f32;
            light.z *= sz;

            let mut point = tiny_skia::Point::from_xy(light.points_at_x, light.points_at_y);
            ts.map_point(&mut point);
            light.points_at_x = point.x - region.x() as f32;
            light.points_at_y = point.y - region.y() as f32;
            light.points_at_z *= sz;
        }
    }

    source
}

fn apply_to_canvas(
    input: Image,
    region: IntRect,
    pixmap: &mut tiny_skia::Pixmap,
) -> Result<(), Error> {
    let input = input.into_color_space(ColorSpace::SRGB)?;

    pixmap.fill(tiny_skia::Color::TRANSPARENT);
    pixmap.draw_pixmap(
        region.x(),
        region.y(),
        input.as_ref().as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::identity(),
        None,
    );

    Ok(())
}

/// Calculates Gaussian blur sigmas for the current world transform.
fn resolve_std_dev(std_dx: f32, std_dy: f32, ts: usvg::Transform) -> Option<(f64, f64)> {
    let std_dx = std_dx.max(0.0);
    let std_dy = std_dy.max(0.0);
    let (mut std_dx, mut std_dy) = scale_coordinates(std_dx, std_dy, ts)?;

    // 'A negative value or a value of zero disables the effect of the given filter primitive
    // (i.e., the result is the filter input image).'
    if std_dx.approx_eq_ulps(&0.0, 4) && std_dy.approx_eq_ulps(&0.0, 4) {
        return None;
    }

    if std_dx < 0.05 {
        std_dx = 0.0;
    }

    if std_dy < 0.05 {
        std_dy = 0.0;
    }

    Some((std_dx as f64, std_dy as f64))
}

fn scale_coordinates(x: f32, y: f32, ts: usvg::Transform) -> Option<(f32, f32)> {
    let (sx, sy) = ts.get_scale();
    Some((x * sx, y * sy))
}

#[cfg(test)]
mod tests {
    /// Under `modern_units`, `feGaussianBlur` uses the three-box-blur specification (matching browsers).
    #[test]
    fn modern_gaussian_blur_matches_spec_three_box() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">
                <feGaussianBlur stdDeviation="1"/>
            </filter>
            <rect x="0" y="20" width="100" height="60" fill="black" filter="url(#f)"/>
        </svg>"##;
        let opts = usvg::Options {
            modern_units: true,
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_str(svg, &opts, &usvg::Resolvers::default()).unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(100, 100).unwrap();
        crate::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());

        // For stdDeviation=1, d = floor(1 * 3*sqrt(2*pi)/4 + 0.5) = 2:
        // three passes of (2, 2, 3) on a step at y=20 yield exact alphas 21, 85, 170, 234, 255.
        let alphas: Vec<u8> = (18..=22)
            .map(|y| pixmap.pixel(50, y).unwrap().alpha())
            .collect();
        assert_eq!(alphas, vec![21, 85, 170, 234, 255]);
    }

    /// Under `modern_units`, `feConvolveMatrix` with `divisor="0"` uses the sum of the kernel.
    #[test]
    fn modern_convolve_divisor_zero_is_kernel_sum() {
        let make = |attrs: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">
                    <filter id="f"><feConvolveMatrix kernelMatrix="0.1 0.2 0.1 0.2 0.3 0.2 0.1 0.2 0.1" {attrs}/></filter>
                    <rect x="8" y="8" width="24" height="24" fill="green" filter="url(#f)"/>
                </svg>"##
            );
            let opts = usvg::Options {
                modern_units: true,
                ..usvg::Options::default()
            };
            let tree = usvg::Tree::from_str(&svg, &opts, &usvg::Resolvers::default()).unwrap();
            let mut pixmap = tiny_skia::Pixmap::new(40, 40).unwrap();
            crate::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            pixmap
        };
        let a = make(r#"divisor="0""#);
        let b = make("");
        assert_eq!(a.data(), b.data());
        assert!(a.pixel(20, 20).unwrap().alpha() > 0);
    }

    /// Hostile filter inputs under `modern_units` finish cleanly without panicking or hanging.
    #[test]
    fn modern_hostile_filters_do_not_panic_or_hang() {
        let primitives = [
            r#"<feTurbulence baseFrequency="1e38 1e38" numOctaves="4294967295" seed="2147483647" type="fractalNoise" stitchTiles="stitch"/>"#,
            r#"<feTurbulence baseFrequency="1e-38" numOctaves="3" seed="-2147483648"/>"#,
            r#"<feGaussianBlur stdDeviation="3e38"/>"#,
            r#"<feDropShadow dx="1e30" dy="-1e30" stdDeviation="1e20"/>"#,
            r#"<feMorphology radius="1e30" operator="dilate"/>"#,
            r#"<feConvolveMatrix order="1000000" kernelMatrix="1"/>"#,
            r#"<feConvolveMatrix order="4294967295 1" kernelMatrix="1" edgeMode="wrap"/>"#,
            r#"<feConvolveMatrix order="3" kernelMatrix="1 0 0 0 1 0 0 0 1" divisor="0"/>"#,
        ];
        let opts = usvg::Options {
            modern_units: true,
            ..usvg::Options::default()
        };
        let resolvers = usvg::Resolvers::default();
        for prim in primitives {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><filter id="f">{prim}</filter><rect width="10" height="10" filter="url(#f)"/></svg>"##
            );
            let tree = usvg::Tree::from_str(&svg, &opts, &resolvers).unwrap();
            let mut pixmap = tiny_skia::Pixmap::new(20, 20).unwrap();
            crate::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        }
    }
}
