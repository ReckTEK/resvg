// Copyright 2020 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::ImageRefMut;
use rgb::RGBA8;
use usvg::filtra_types::MorphologyOperator;

/// Applies a morphology filter.
///
/// `src` pixels should have a **premultiplied alpha**.
///
/// # Allocations
///
/// This method will allocate a copy of the `src` image as a back buffer.
pub fn apply(operator: MorphologyOperator, rx: f32, ry: f32, src: ImageRefMut) {
    let width_max = src.width - 1;
    let height_max = src.height - 1;
    let rx = (rx.round() as u32).min(width_max);
    let ry = (ry.round() as u32).min(height_max);

    // The window is a rectangle and the minimum (or maximum) of a rectangle is the minimum of the minimums of its rows, so
    // the two directions go one after the other: a row pass then a column pass, which costs a radius per pixel, not a
    // radius squared, and gives the same bytes.
    let erode = operator == MorphologyOperator::Erode;
    let pick = |a: RGBA8, b: RGBA8| {
        if erode {
            RGBA8::new(a.r.min(b.r), a.g.min(b.g), a.b.min(b.b), a.a.min(b.a))
        } else {
            RGBA8::new(a.r.max(b.r), a.g.max(b.g), a.b.max(b.b), a.a.max(b.a))
        }
    };
    let start = if erode {
        RGBA8::new(255, 255, 255, 255)
    } else {
        RGBA8::default()
    };

    let (width, height) = (src.width as usize, src.height as usize);
    let (rx, ry) = (rx as usize, ry as usize);
    let mut rows = vec![RGBA8::default(); src.data.len()];
    for y in 0..height {
        let row = &src.data[y * width..(y + 1) * width];
        for x in 0..width {
            let mut p = start;
            for tx in x.saturating_sub(rx)..=(x + rx).min(width - 1) {
                p = pick(p, row[tx]);
            }
            rows[y * width + x] = p;
        }
    }
    for y in 0..height {
        for x in 0..width {
            let mut p = start;
            for ty in y.saturating_sub(ry)..=(y + ry).min(height - 1) {
                p = pick(p, rows[ty * width + x]);
            }
            src.data[y * width + x] = p;
        }
    }
}
