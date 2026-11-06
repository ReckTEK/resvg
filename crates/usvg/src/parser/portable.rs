// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Transform lists parsed with maths that gives the same bits on every target.
//!
//! `svgtypes::Transform::from_str` turns `rotate`, `skewX` and `skewY` into numbers with the platform's `sin`, `cos` and `tan`,
//! and platforms differ in the last bit (Windows, glibc and WebAssembly each answer a little differently). Here the list is read
//! with the same parser and put together the same way, with `libm` for the three functions.

use svgtypes::{Error, Transform, TransformListParser, TransformListToken};

/// Reads a `transform` attribute like `svgtypes::Transform::from_str`, with the same numbers on every target.
pub(crate) fn parse_transform(text: &str) -> Result<Transform, Error> {
    let mut ts = Transform::default();
    for token in TransformListParser::from(text) {
        let next = match token? {
            TransformListToken::Matrix { a, b, c, d, e, f } => Transform::new(a, b, c, d, e, f),
            TransformListToken::Translate { tx, ty } => Transform::new(1.0, 0.0, 0.0, 1.0, tx, ty),
            TransformListToken::Scale { sx, sy } => Transform::new(sx, 0.0, 0.0, sy, 0.0, 0.0),
            TransformListToken::Rotate { angle } => {
                let v = angle.to_radians();
                let a = libm::cos(v);
                let b = libm::sin(v);
                Transform::new(a, b, -b, a, 0.0, 0.0)
            }
            TransformListToken::SkewX { angle } => Transform::new(1.0, 0.0, libm::tan(angle.to_radians()), 1.0, 0.0, 0.0),
            TransformListToken::SkewY { angle } => Transform::new(1.0, libm::tan(angle.to_radians()), 0.0, 1.0, 0.0, 0.0),
        };
        ts = multiply(&ts, &next);
    }
    Ok(ts)
}

// The same products and sums, in the same order, as svgtypes (so the same bits).
fn multiply(ts1: &Transform, ts2: &Transform) -> Transform {
    Transform {
        a: ts1.a * ts2.a + ts1.c * ts2.b,
        b: ts1.b * ts2.a + ts1.d * ts2.b,
        c: ts1.a * ts2.c + ts1.c * ts2.d,
        d: ts1.b * ts2.c + ts1.d * ts2.d,
        e: ts1.a * ts2.e + ts1.c * ts2.f + ts1.e,
        f: ts1.b * ts2.e + ts1.d * ts2.f + ts1.f,
    }
}
