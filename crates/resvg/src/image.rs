// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

pub fn render(
    image: &usvg::Image,
    cache: &crate::RenderCache,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    if !image.is_visible() {
        return;
    }

    render_inner(
        image.kind(),
        Some(cache),
        transform,
        image.rendering_mode(),
        pixmap,
    );
}

pub fn render_inner(
    image_kind: &usvg::ImageKind,
    #[allow(unused_variables)] cache: Option<&crate::RenderCache>,
    transform: tiny_skia::Transform,
    #[allow(unused_variables)] rendering_mode: usvg::ImageRendering,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    match image_kind {
        usvg::ImageKind::SVG(tree) => {
            render_vector(tree, transform, pixmap);
        }
        usvg::ImageKind::Decoded(image) => {
            render_decoded(image, transform, rendering_mode, pixmap);
        }
        #[cfg(feature = "png-images")]
        usvg::ImageKind::PNG(data) => {
            render_png(data, cache, transform, rendering_mode, pixmap);
        }
        #[cfg(feature = "raster-images")]
        _ => {
            raster_images::render_raster(image_kind, transform, rendering_mode, pixmap);
        }
        #[cfg(not(feature = "raster-images"))]
        _ => {
            log::warn!("Images decoding was disabled by a build feature.");
        }
    }
}

/// Draws a PNG, decoded once: the cache keeps the pixels by the address of the shared bytes, so
/// a glyph drawn many times, in many bands, is decoded the first time only.
#[cfg(feature = "png-images")]
fn render_png(
    data: &std::sync::Arc<Vec<u8>>,
    cache: Option<&crate::RenderCache>,
    transform: tiny_skia::Transform,
    rendering_mode: usvg::ImageRendering,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    use crate::OptionLog;

    let decoded = match cache {
        Some(cache) => cache.png(data),
        None => decode_png(data),
    };
    let decoded = decoded.log_none(|| log::warn!("Failed to decode a PNG image."))?;
    draw_raster(decoded.as_ref().as_ref(), transform, rendering_mode, pixmap)
}

/// Decodes a PNG into premultiplied pixels.
#[cfg(feature = "png-images")]
pub(crate) fn decode_png(data: &[u8]) -> Option<std::sync::Arc<tiny_skia::Pixmap>> {
    tiny_skia::Pixmap::decode_png(data)
        .ok()
        .map(std::sync::Arc::new)
}

/// Draws pixels the caller decoded, straight from the shared bytes: nothing is decoded or copied.
fn render_decoded(
    image: &usvg::DecodedImage,
    transform: tiny_skia::Transform,
    rendering_mode: usvg::ImageRendering,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    if !image.is_valid() {
        log::warn!("A decoded image has pixels that do not match its size.");
        return None;
    }

    let raster = tiny_skia::PixmapRef::from_bytes(&image.pixels, image.width, image.height)?;
    draw_raster(raster, transform, rendering_mode, pixmap)
}

/// Draws a decoded picture as a rectangle of its own size under `transform`.
fn draw_raster(
    raster: tiny_skia::PixmapRef<'_>,
    transform: tiny_skia::Transform,
    rendering_mode: usvg::ImageRendering,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    use usvg::ImageRendering;

    let rect = tiny_skia::Size::from_wh(raster.width() as f32, raster.height() as f32)?
        .to_rect(0.0, 0.0)?;

    let quality = match rendering_mode {
        ImageRendering::OptimizeQuality => tiny_skia::FilterQuality::Bicubic,
        ImageRendering::OptimizeSpeed => tiny_skia::FilterQuality::Nearest,
        ImageRendering::Smooth => tiny_skia::FilterQuality::Bilinear,
        ImageRendering::HighQuality => tiny_skia::FilterQuality::Bicubic,
        ImageRendering::CrispEdges => tiny_skia::FilterQuality::Nearest,
        ImageRendering::Pixelated => tiny_skia::FilterQuality::Nearest,
    };

    let pattern = tiny_skia::Pattern::new(
        raster,
        tiny_skia::SpreadMode::Pad,
        quality,
        1.0,
        tiny_skia::Transform::default(),
    );
    let mut paint = tiny_skia::Paint::default();
    paint.shader = pattern;

    pixmap.fill_rect(rect, &paint, transform, None);

    Some(())
}

fn render_vector(
    tree: &usvg::Tree,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let mut sub_layer = crate::render::Layer::like(pixmap)?;
    crate::render(tree, transform, &mut sub_layer.as_mut()?);
    let window = sub_layer.window;
    pixmap.draw_pixmap(
        window.x(),
        window.y(),
        sub_layer.pixmap.as_ref(),
        &tiny_skia::PixmapPaint::default(),
        tiny_skia::Transform::default(),
        None,
    );

    Some(())
}

#[cfg(feature = "raster-images")]
mod raster_images {
    use crate::OptionLog;
    use std::io::Cursor;

    fn decode_raster(image: &usvg::ImageKind) -> Option<tiny_skia::Pixmap> {
        match image {
            usvg::ImageKind::SVG(_) | usvg::ImageKind::Decoded(_) => None,
            usvg::ImageKind::JPEG(data) => {
                decode_jpeg(data).log_none(|| log::warn!("Failed to decode a JPEG image."))
            }
            usvg::ImageKind::PNG(data) => tiny_skia::Pixmap::decode_png(data)
                .ok()
                .log_none(|| log::warn!("Failed to decode a PNG image.")),
            usvg::ImageKind::GIF(data) => {
                decode_gif(data).log_none(|| log::warn!("Failed to decode a GIF image."))
            }
            usvg::ImageKind::WEBP(data) => {
                decode_webp(data).log_none(|| log::warn!("Failed to decode a WebP image."))
            }
        }
    }

    fn decode_jpeg(data: &[u8]) -> Option<tiny_skia::Pixmap> {
        use zune_jpeg::zune_core::colorspace::ColorSpace;
        use zune_jpeg::zune_core::options::DecoderOptions;

        let cursor = Cursor::new(data);
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(cursor, options);
        decoder.decode_headers().ok()?;
        let output_cs = decoder.output_colorspace()?;

        let img_data = {
            let data = decoder.decode().ok()?;
            match output_cs {
                ColorSpace::RGBA => data,
                _ => return None,
            }
        };

        let info = decoder.info()?;

        let size = tiny_skia::IntSize::from_wh(info.width as u32, info.height as u32)?;
        tiny_skia::Pixmap::from_vec(img_data, size)
    }

    fn decode_gif(data: &[u8]) -> Option<tiny_skia::Pixmap> {
        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = decoder.read_info(data).ok()?;
        let first_frame = decoder.read_next_frame().ok()??;

        let size = tiny_skia::IntSize::from_wh(
            u32::from(first_frame.width),
            u32::from(first_frame.height),
        )?;

        let (w, h) = size.dimensions();
        let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
        rgba_to_pixmap(&first_frame.buffer, &mut pixmap);
        Some(pixmap)
    }

    fn decode_webp(data: &[u8]) -> Option<tiny_skia::Pixmap> {
        let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(data)).ok()?;
        let mut first_frame = vec![0; decoder.output_buffer_size()?];
        decoder.read_image(&mut first_frame).ok()?;

        let (w, h) = decoder.dimensions();
        let mut pixmap = tiny_skia::Pixmap::new(w, h)?;

        if decoder.has_alpha() {
            rgba_to_pixmap(&first_frame, &mut pixmap);
        } else {
            rgb_to_pixmap(&first_frame, &mut pixmap);
        }

        Some(pixmap)
    }

    fn rgb_to_pixmap(data: &[u8], pixmap: &mut tiny_skia::Pixmap) {
        use rgb::FromSlice;

        let mut i = 0;
        let dst = pixmap.data_mut();
        for p in data.as_rgb() {
            dst[i + 0] = p.r;
            dst[i + 1] = p.g;
            dst[i + 2] = p.b;
            dst[i + 3] = 255;

            i += tiny_skia::BYTES_PER_PIXEL;
        }
    }

    fn rgba_to_pixmap(data: &[u8], pixmap: &mut tiny_skia::Pixmap) {
        use rgb::FromSlice;

        let mut i = 0;
        let dst = pixmap.data_mut();
        for p in data.as_rgba() {
            let a = p.a as f64 / 255.0;
            dst[i + 0] = (p.r as f64 * a + 0.5) as u8;
            dst[i + 1] = (p.g as f64 * a + 0.5) as u8;
            dst[i + 2] = (p.b as f64 * a + 0.5) as u8;
            dst[i + 3] = p.a;

            i += tiny_skia::BYTES_PER_PIXEL;
        }
    }

    pub(crate) fn render_raster(
        image: &usvg::ImageKind,
        transform: tiny_skia::Transform,
        rendering_mode: usvg::ImageRendering,
        pixmap: &mut tiny_skia::PixmapMut,
    ) -> Option<()> {
        let raster = decode_raster(image)?;

        super::draw_raster(raster.as_ref(), transform, rendering_mode, pixmap)
    }
}
