// SPDX-License-Identifier: Apache-2.0 OR MIT

// The blur the Filter Effects specification describes for `feGaussianBlur`, which browsers draw for every deviation: three box
// blurs per axis whose width is `d = floor(sigma * 3 * sqrt(2 * pi) / 4 + 0.5)`. An odd `d` gives three boxes of `d` centred on
// the pixel; an even `d` gives a box of `d` centred on the edge between the pixel and the one before it, a box of `d` centred on
// the edge after it, and a box of `d + 1` centred on the pixel. Pixels beyond the picture are transparent. Each pass rounds to
// 8 bits, as browsers do.
//
// A line is independent of the lines beside it, so the work goes line by line: the scratch is two lines long whatever the size of
// the picture and however wide the boxes are, and a line with nothing on it costs one look.
//
// Only used with `Filter::modern`; without it the upstream blurs (a five pass box blur, and an IIR blur under a deviation of 2)
// draw as the reference pictures of the upstream suite show.

use super::ImageRefMut;
use rgb::RGBA8;

/// 3 * sqrt(2 * pi) / 4.
const BOX_FACTOR: f64 = 1.879_971_205_973_250_3;

/// The widest box: wider than any picture, and small enough for the fixed point division below to stay exact.
const MAX_BOX: f64 = 1_000_000.0;

/// How many columns are taken out of the picture at a time. One row's part of them is one short read of memory in order, and the block
/// stays in the CPU's cache, where taking one column at a time would miss the cache on every pixel.
const COLUMNS: usize = 32;

const CLEAR: RGBA8 = RGBA8::new(0, 0, 0, 0);

/// Applies the specification's blur. Input pixels must be **premultiplied**. A deviation of zero or less leaves that axis alone.
pub fn apply(sigma_x: f64, sigma_y: f64, src: ImageRefMut) {
    let width = src.width as usize;
    let height = src.height as usize;
    if width == 0 || height == 0 {
        return;
    }
    if let Some(passes) = boxes(sigma_x) {
        rows(&Line::new(&passes, width), src.data, width);
    }
    if let Some(passes) = boxes(sigma_y) {
        columns(&Line::new(&passes, height), src.data, width, height);
    }
}

/// The three windows `(pixels before, pixels after)` of one axis, or `None` when the axis is not blurred.
fn boxes(sigma: f64) -> Option<[(usize, usize); 3]> {
    if sigma.is_nan() || sigma <= 0.0 {
        return None;
    }
    let d = libm::floor((sigma * BOX_FACTOR).min(MAX_BOX) + 0.5) as usize;
    if d <= 1 {
        return None;
    }
    Some(if d % 2 == 1 {
        let r = (d - 1) / 2;
        [(r, r); 3]
    } else {
        let h = d / 2;
        [(h, h - 1), (h - 1, h), (h, h)]
    })
}

/// How one axis is blurred. A line sits in the middle of a transparent margin as wide as the three boxes reach, so what the first
/// passes spread beyond its end is still there for the later ones, as it is on a browser's canvas.
struct Line {
    passes: [(usize, usize, Divider); 3],
    length: usize,
    margin: usize,
}

impl Line {
    fn new(passes: &[(usize, usize); 3], length: usize) -> Self {
        // A margin wider than the picture only reaches pixels that have lost nearly everything; it is cut there to bound memory.
        let margin = passes
            .iter()
            .map(|&(before, after)| before.max(after))
            .sum::<usize>()
            .min(length * 2 + 16);
        Line {
            passes: passes.map(|(before, after)| (before, after, Divider::new(before + after + 1))),
            length,
            margin,
        }
    }

    /// The line with both its margins.
    fn padded(&self) -> usize {
        self.length + 2 * self.margin
    }

    /// Blurs the line in the middle of `a` (its margins need not be clear) and leaves it there. `a` and `b` are `padded` long.
    fn blur(&self, a: &mut [RGBA8], b: &mut [RGBA8]) {
        a[..self.margin].fill(CLEAR);
        a[self.margin + self.length..].fill(CLEAR);
        let [first, second, third] = &self.passes;
        pass(a, b, first);
        pass(b, a, second);
        pass(a, b, third);
        a[self.margin..self.margin + self.length]
            .copy_from_slice(&b[self.margin..self.margin + self.length]);
    }
}

fn rows(line: &Line, data: &mut [RGBA8], width: usize) {
    let mut a = vec![CLEAR; line.padded()];
    let mut b = vec![CLEAR; line.padded()];
    for row in data.chunks_exact_mut(width) {
        if row.iter().all(|&p| p == CLEAR) {
            continue;
        }
        a[line.margin..line.margin + width].copy_from_slice(row);
        line.blur(&mut a, &mut b);
        row.copy_from_slice(&a[line.margin..line.margin + width]);
    }
}

fn columns(line: &Line, data: &mut [RGBA8], width: usize, height: usize) {
    let padded = line.padded();
    let mut block = vec![CLEAR; padded * COLUMNS.min(width)];
    let mut b = vec![CLEAR; padded];
    let mut left = 0;
    while left < width {
        let count = COLUMNS.min(width - left);
        // The columns become lines of the block, a row at a time.
        for (y, row) in data.chunks_exact(width).enumerate() {
            for (x, &p) in row[left..left + count].iter().enumerate() {
                block[x * padded + line.margin + y] = p;
            }
        }
        for a in block[..count * padded].chunks_exact_mut(padded) {
            if a[line.margin..line.margin + height].iter().any(|&p| p != CLEAR) {
                line.blur(a, &mut b);
            }
        }
        for (y, row) in data.chunks_exact_mut(width).enumerate() {
            for (x, p) in row[left..left + count].iter_mut().enumerate() {
                *p = block[x * padded + line.margin + y];
            }
        }
        left += count;
    }
}

/// `n / size` rounded to the nearest, as a multiplication: exact while `n * size` stays under 2^48.
#[derive(Clone, Copy)]
struct Divider {
    half: u64,
    inverse: u64,
}

impl Divider {
    fn new(size: usize) -> Self {
        Divider {
            half: (size / 2) as u64,
            inverse: ((1u64 << 48) / size as u64) + 1,
        }
    }

    #[inline(always)]
    fn divide(self, sum: u32) -> u8 {
        (((sum as u64 + self.half) * self.inverse) >> 48) as u8
    }
}

/// One box along a line: each pixel of `to` is the rounded average of the window around that pixel of `from`, where beyond the line
/// is transparent.
fn pass(from: &[RGBA8], to: &mut [RGBA8], &(before, after, divider): &(usize, usize, Divider)) {
    let length = from.len();
    let mut sum = [0u32; 4];
    for p in &from[..=after.min(length - 1)] {
        add(&mut sum, p);
    }
    for x in 0..length {
        to[x] = RGBA8::new(
            divider.divide(sum[0]),
            divider.divide(sum[1]),
            divider.divide(sum[2]),
            divider.divide(sum[3]),
        );
        if x + 1 + after < length {
            add(&mut sum, &from[x + 1 + after]);
        }
        if x >= before {
            sub(&mut sum, &from[x - before]);
        }
    }
}

#[inline(always)]
fn add(sum: &mut [u32; 4], p: &RGBA8) {
    sum[0] += p.r as u32;
    sum[1] += p.g as u32;
    sum[2] += p.b as u32;
    sum[3] += p.a as u32;
}

#[inline(always)]
fn sub(sum: &mut [u32; 4], p: &RGBA8) {
    sum[0] -= p.r as u32;
    sum[1] -= p.g as u32;
    sum[2] -= p.b as u32;
    sum[3] -= p.a as u32;
}
