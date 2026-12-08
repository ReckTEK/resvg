// Copyright 2020 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::{ImageRefMut, f32_bound};
use rgb::RGBA8;
use usvg::filtra_types::{ConvolveMatrix, EdgeMode};

/// Applies a convolve matrix. Returns `false` if the kernel parameters are invalid
/// (caller clears the destination to transparent black).
///
/// Input image pixels should have a **premultiplied alpha** when `preserve_alpha=false`.
///
/// # Allocations
///
/// This method will allocate a copy of the `src` image as a back buffer.
pub fn apply(matrix: &ConvolveMatrix, src: ImageRefMut) -> bool {
    fn bound(min: i32, val: i32, max: i32) -> i32 {
        core::cmp::max(min, core::cmp::min(max, val))
    }

    fn mirror(mut v: i32, len: i32) -> i32 {
        if len <= 1 {
            return 0;
        }
        let period = 2 * len;
        v = v.rem_euclid(period);
        if v >= len {
            period - 1 - v
        } else {
            v
        }
    }

    let columns = matrix.order_x;
    let rows = matrix.order_y;
    if columns == 0 || rows == 0 || u64::from(columns) * u64::from(rows) != matrix.kernel.len() as u64
    {
        return false;
    }

    let target_x = matrix.target_x.unwrap_or((columns / 2) as i32);
    let target_y = matrix.target_y.unwrap_or((rows / 2) as i32);
    if target_x < 0 || target_x as u32 >= columns || target_y < 0 || target_y as u32 >= rows {
        return false;
    }

    let divisor = match matrix.divisor {
        Some(d) if d == 0.0 => return false,
        Some(d) => d,
        None => {
            let sum: f32 = matrix.kernel.iter().copied().sum();
            if sum == 0.0 { 1.0 } else { sum }
        }
    };

    let width_max = src.width as i32 - 1;
    let height_max = src.height as i32 - 1;

    let mut buf = vec![RGBA8::default(); src.data.len()];
    let mut buf = ImageRefMut::new(src.width, src.height, &mut buf);
    let mut x = 0;
    let mut y = 0;
    for in_p in src.data.iter() {
        let mut new_r = 0.0;
        let mut new_g = 0.0;
        let mut new_b = 0.0;
        let mut new_a = 0.0;
        for oy in 0..rows {
            for ox in 0..columns {
                let mut tx = x as i32 - target_x + ox as i32;
                let mut ty = y as i32 - target_y + oy as i32;

                match matrix.edge_mode {
                    EdgeMode::None => {
                        if tx < 0 || tx > width_max || ty < 0 || ty > height_max {
                            continue;
                        }
                    }
                    EdgeMode::Duplicate => {
                        tx = bound(0, tx, width_max);
                        ty = bound(0, ty, height_max);
                    }
                    EdgeMode::Wrap => {
                        tx = tx.rem_euclid(src.width as i32);
                        ty = ty.rem_euclid(src.height as i32);
                    }
                    EdgeMode::Mirror => {
                        tx = mirror(tx, src.width as i32);
                        ty = mirror(ty, src.height as i32);
                    }
                }

                let kx = columns - ox - 1;
                let ky = rows - oy - 1;
                let k = matrix.kernel[(ky * columns + kx) as usize];

                let p = src.pixel_at(tx as u32, ty as u32);
                new_r += (p.r as f32) / 255.0 * k;
                new_g += (p.g as f32) / 255.0 * k;
                new_b += (p.b as f32) / 255.0 * k;

                if !matrix.preserve_alpha {
                    new_a += (p.a as f32) / 255.0 * k;
                }
            }
        }

        if matrix.preserve_alpha {
            new_a = in_p.a as f32 / 255.0;
        } else {
            new_a = new_a / divisor + matrix.bias;
        }

        let bounded_new_a = f32_bound(0.0, new_a, 1.0);

        let calc = |x| {
            let x = x / divisor + matrix.bias * new_a;

            let x = if matrix.preserve_alpha {
                f32_bound(0.0, x, 1.0) * bounded_new_a
            } else {
                f32_bound(0.0, x, bounded_new_a)
            };

            (x * 255.0 + 0.5) as u8
        };

        let out_p = buf.pixel_at_mut(x, y);
        out_p.r = calc(new_r);
        out_p.g = calc(new_g);
        out_p.b = calc(new_b);
        out_p.a = (bounded_new_a * 255.0 + 0.5) as u8;

        x += 1;
        if x == src.width {
            x = 0;
            y += 1;
        }
    }

    // Do not use `mem::swap` because `data` referenced via FFI.
    src.data.copy_from_slice(buf.data);
    true
}
