// Copyright 2019 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use crate::render::Context;

pub fn apply(
    mask: &usvg::Mask,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::Pixmap,
) {
    if mask.root().children().is_empty() {
        pixmap.fill(tiny_skia::Color::TRANSPARENT);
        return;
    }

    let mut mask_pixmap = tiny_skia::Pixmap::new(pixmap.width(), pixmap.height()).unwrap();

    {
        // TODO: only when needed
        // Mask has to be clipped by mask.region
        let mut alpha_mask = tiny_skia::Mask::new(pixmap.width(), pixmap.height()).unwrap();
        alpha_mask.fill_path(
            &tiny_skia::PathBuilder::from_rect(mask.rect().to_rect()),
            tiny_skia::FillRule::Winding,
            true,
            transform,
        );

        crate::render::render_nodes(mask.root(), ctx, transform, &mut mask_pixmap.as_mut());

        mask_pixmap.apply_mask(&alpha_mask);
    }

    if let Some(mask) = mask.mask() {
        self::apply(mask, ctx, transform, pixmap);
    }

    let mask_type = match mask.kind() {
        usvg::MaskType::Luminance => tiny_skia::MaskType::Luminance,
        usvg::MaskType::Alpha => tiny_skia::MaskType::Alpha,
    };

    if mask.linear_rgb() && mask_type == tiny_skia::MaskType::Luminance {
        into_linear_rgb(&mut mask_pixmap);
    }

    let mask = tiny_skia::Mask::from_pixmap(mask_pixmap.as_ref(), mask_type);
    pixmap.apply_mask(&mask);
}

/// Converts the colours of a premultiplied pixmap from sRGB to linearRGB (the alpha stays).
fn into_linear_rgb(pixmap: &mut tiny_skia::Pixmap) {
    let mut table = [0u8; 256];
    for (i, v) in table.iter_mut().enumerate() {
        let c = i as f32 / 255.0;
        let linear = if c <= 0.04045 {
            c / 12.92
        } else {
            libm::powf((c + 0.055) / 1.055, 2.4)
        };
        *v = (linear * 255.0 + 0.5) as u8;
    }
    for p in pixmap.pixels_mut() {
        let a = p.alpha();
        if a == 0 {
            continue;
        }
        let af = a as f32 / 255.0;
        let convert = |c: u8| {
            let straight = ((c as f32 / af) + 0.5).min(255.0) as usize;
            ((table[straight] as f32 * af) + 0.5) as u8
        };
        let (r, g, b) = (convert(p.red()), convert(p.green()), convert(p.blue()));
        *p = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(*p);
    }
}
