// Copyright 2019 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use crate::render::{Context, Layer};

pub(crate) fn apply(clip: &usvg::ClipPath, transform: tiny_skia::Transform, layer: &mut Layer) {
    let Some(mut clip_layer) = Layer::new(layer.window, layer.canvas) else {
        return;
    };
    clip_layer.pixmap.fill(tiny_skia::Color::BLACK);

    if let Some(mut target) = clip_layer.as_mut() {
        draw_children(
            clip.root(),
            tiny_skia::BlendMode::Clear,
            transform.pre_concat(clip.transform()),
            &mut target,
        );
    }

    if let Some(clip) = clip.clip_path() {
        apply(clip, transform, layer);
    }

    let mut mask =
        tiny_skia::Mask::from_pixmap(clip_layer.pixmap.as_ref(), tiny_skia::MaskType::Alpha);
    mask.invert();
    layer.pixmap.apply_mask(&mask);
}

fn draw_children(
    parent: &usvg::Group,
    mode: tiny_skia::BlendMode,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    for child in parent.children() {
        match child {
            usvg::Node::Path(path) => {
                if !path.is_visible() {
                    continue;
                }

                // We could use any values here. They will not be used anyway.
                let cache = crate::render::RenderCache::default();
                let ctx = Context::new(
                    tiny_skia::IntRect::from_xywh(0, 0, 1, 1).unwrap(),
                    u64::MAX,
                    &cache,
                );

                crate::path::fill_path(path, mode, &ctx, transform, pixmap);
            }
            usvg::Node::Text(text) => {
                draw_children(text.flattened(), mode, transform, pixmap);
            }
            usvg::Node::Group(group) => {
                let transform = transform.pre_concat(group.transform());

                if let Some(clip) = group.clip_path() {
                    // If a `clipPath` child also has a `clip-path`
                    // then we should render this child on a new canvas,
                    // clip it, and only then draw it to the `clipPath`.
                    clip_group(group, clip, transform, pixmap);
                } else {
                    draw_children(group, mode, transform, pixmap);
                }
            }
            _ => {}
        }
    }
}

fn clip_group(
    children: &usvg::Group,
    clip: &usvg::ClipPath,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let mut clip_layer = Layer::like(pixmap)?;

    draw_children(
        children,
        tiny_skia::BlendMode::SourceOver,
        transform,
        &mut clip_layer.as_mut()?,
    );
    apply(clip, transform, &mut clip_layer);

    let window = clip_layer.window;
    let mut paint = tiny_skia::PixmapPaint::default();
    paint.blend_mode = tiny_skia::BlendMode::Xor;
    pixmap.draw_pixmap(
        window.x(),
        window.y(),
        clip_layer.pixmap.as_ref(),
        &paint,
        tiny_skia::Transform::identity(),
        None,
    );

    Some(())
}
