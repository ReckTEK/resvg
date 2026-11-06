// Copyright 2025 the ReckTEK authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The basic shapes of CSS Shapes in `clip-path`: `circle()`, `ellipse()`, `inset()`, `polygon()` and `path()`, with a reference
//! box (`fill-box`, `stroke-box`, `view-box`, and the CSS names that mean one of those). Only read with `Options::modern_units`.
//!
//! A shape becomes an ordinary `ClipPath` with one path in the coordinates of the element's content, so everything after this
//! sees what a `clipPath` element would have made.

use std::str::FromStr;
use std::sync::Arc;

use svgtypes::Length;

use super::converter;
use super::shapes;
use super::svgtree::{AId, SvgNode};
use super::units;
use crate::{
    ClipPath, Fill, FillRule, Group, Node, NonEmptyString, PaintOrder, Path, Rect, ShapeRendering, Transform,
};

/// What a `clip-path` value that is not a `url()` turned out to be.
pub(crate) enum Shape {
    /// Not a basic shape or a box: the value is for the link code (or is invalid and ignored).
    NotShape,
    /// A shape that clips everything away (an empty area, or a box that does not exist).
    Empty,
    /// A shape.
    Clip(Arc<ClipPath>),
}

#[derive(Clone, Copy, PartialEq)]
enum RefBox {
    Fill,
    Stroke,
    View,
}

/// The tokens of `value` split at spaces that are not inside brackets or quotes.
fn tokens(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start: Option<usize> = None;
    for (i, c) in value.char_indices() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                continue;
            }
            None => {}
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                start.get_or_insert(i);
            }
            '(' => {
                depth += 1;
                start.get_or_insert(i);
            }
            ')' => depth -= 1,
            c if c.is_whitespace() && depth <= 0 => {
                if let Some(s) = start.take() {
                    out.push(&value[s..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(&value[s..]);
    }
    out
}

/// `name(args)` as the name and the text between the brackets.
fn function(token: &str) -> Option<(String, &str)> {
    let open = token.find('(')?;
    if !token.ends_with(')') {
        return None;
    }
    Some((token[..open].trim().to_ascii_lowercase(), &token[open + 1..token.len() - 1]))
}

fn box_keyword(token: &str) -> Option<RefBox> {
    match token.to_ascii_lowercase().as_str() {
        // An element without a CSS box uses the fill box for these two,
        "content-box" | "padding-box" | "fill-box" => Some(RefBox::Fill),
        // and the stroke box for these two.
        "border-box" | "margin-box" | "stroke-box" => Some(RefBox::Stroke),
        "view-box" => Some(RefBox::View),
        _ => None,
    }
}

/// Whether `value` looks like a basic shape or a reference box on its own.
pub(crate) fn is_shape(value: &str) -> bool {
    let v = value.trim_start().to_ascii_lowercase();
    ["circle(", "ellipse(", "inset(", "polygon(", "path(", "rect(", "xywh("]
        .iter()
        .any(|f| v.starts_with(f))
        || tokens(&v).first().is_some_and(|t| box_keyword(t).is_some())
}

/// The reference box in the element's content coordinates.
struct Frame {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct Lens<'a, 'b> {
    node: SvgNode<'a, 'a>,
    state: &'b converter::State<'a>,
}

impl Lens<'_, '_> {
    /// A length or a percentage of `base`.
    fn length(&self, token: &str, base: f32) -> Option<f32> {
        let length = Length::from_str(token).ok()?;
        Some(if length.unit == svgtypes::LengthUnit::Percent {
            base * length.number as f32 / 100.0
        } else {
            units::convert_user_length(length, self.node, AId::Cx, self.state)
        })
    }
}

/// Reads `value` and makes the clip path for the content `group` of `node`.
pub(crate) fn convert<'a>(
    value: &str,
    node: SvgNode<'a, 'a>,
    state: &converter::State<'a>,
    group: &mut Group,
    cache: &mut converter::Cache,
) -> Shape {
    let toks = tokens(value);
    let mut shape: Option<(String, &str)> = None;
    let mut reference: Option<RefBox> = None;
    for t in &toks {
        if let Some(b) = box_keyword(t) {
            if reference.replace(b).is_some() {
                return Shape::NotShape;
            }
        } else if let Some(f) = function(t) {
            if shape.replace(f).is_some() {
                return Shape::NotShape;
            }
        } else {
            return Shape::NotShape;
        }
    }
    if shape.is_none() && reference.is_none() {
        return Shape::NotShape;
    }
    // The reference box of an SVG element without a CSS box is its stroke box (CSS Masking: `border-box`).
    let reference = reference.unwrap_or(RefBox::Stroke);

    let frame = match reference {
        RefBox::View => {
            let vb = state.view_box;
            Some(Frame { x: vb.x(), y: vb.y(), w: vb.width(), h: vb.height() })
        }
        RefBox::Fill => group.calculate_object_bbox().map(|r| Frame { x: r.x(), y: r.y(), w: r.width(), h: r.height() }),
        RefBox::Stroke => {
            group.calculate_bounding_boxes();
            let r = group.stroke_bounding_box;
            Some(Frame { x: r.x(), y: r.y(), w: r.width(), h: r.height() })
        }
    };
    let Some(frame) = frame else {
        return Shape::Empty;
    };
    let lens = Lens { node, state };

    let built = match &shape {
        None => Rect::from_xywh(frame.x, frame.y, frame.w, frame.h)
            .map(|r| (Arc::new(tiny_skia_path::PathBuilder::from_rect(r)), FillRule::NonZero))
            .into(),
        Some((name, args)) => match name.as_str() {
            "circle" => circle(args, &frame, &lens),
            "ellipse" => ellipse(args, &frame, &lens),
            "inset" => inset(args, &frame, &lens),
            "polygon" => polygon(args, &frame, &lens),
            "path" => path(args, &frame),
            "xywh" => xywh(args, &frame, &lens),
            "rect" => rect(args, &frame, &lens),
            _ => return Shape::NotShape,
        },
    };
    let (data, rule) = match built {
        Built::Shape(data, rule) => (data, rule),
        Built::Empty => return Shape::Empty,
        Built::Invalid => return Shape::NotShape,
    };

    let fill = Fill { rule, ..Fill::default() };
    let Some(path) = Path::new(
        String::new(),
        true,
        Some(fill),
        None,
        PaintOrder::default(),
        ShapeRendering::default(),
        data,
        Transform::default(),
    ) else {
        return Shape::Empty;
    };
    let mut root = Group::empty();
    root.children.push(Node::Path(Box::new(path)));
    root.calculate_bounding_boxes();
    let id: NonEmptyString = cache.gen_clip_path_id();
    Shape::Clip(Arc::new(ClipPath { id, transform: Transform::default(), clip_path: None, root }))
}

enum Built {
    Shape(Arc<tiny_skia_path::Path>, FillRule),
    Empty,
    Invalid,
}

impl From<Option<(Arc<tiny_skia_path::Path>, FillRule)>> for Built {
    fn from(v: Option<(Arc<tiny_skia_path::Path>, FillRule)>) -> Self {
        match v {
            Some((p, r)) => Built::Shape(p, r),
            None => Built::Empty,
        }
    }
}

/// Splits `circle(<radius> at <position>)` into the words before `at` and the words after it.
fn split_at_keyword<'a>(words: &[&'a str]) -> (Vec<&'a str>, Vec<&'a str>) {
    match words.iter().position(|w| w.eq_ignore_ascii_case("at")) {
        Some(i) => (words[..i].to_vec(), words[i + 1..].to_vec()),
        None => (words.to_vec(), Vec::new()),
    }
}

/// A position as `x, y` inside the frame. No words is the centre.
fn position(words: &[&str], frame: &Frame, lens: &Lens) -> Option<(f32, f32)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Key {
        Left,
        Right,
        Top,
        Bottom,
        Center,
    }
    let key = |w: &str| match w.to_ascii_lowercase().as_str() {
        "left" => Some(Key::Left),
        "right" => Some(Key::Right),
        "top" => Some(Key::Top),
        "bottom" => Some(Key::Bottom),
        "center" => Some(Key::Center),
        _ => None,
    };
    let (w, h) = (frame.w, frame.h);
    // A coordinate along an axis: from the near edge by default, from the far edge for `right` and `bottom`.
    let along = |key: Option<Key>, offset: Option<f32>, size: f32, far: Key| -> f32 {
        match key {
            Some(k) if k == far => size - offset.unwrap_or(0.0),
            Some(Key::Center) => size / 2.0,
            Some(_) => offset.unwrap_or(0.0),
            None => offset.unwrap_or(size / 2.0),
        }
    };
    let (x, y) = match words.len() {
        0 => (w / 2.0, h / 2.0),
        1 => match key(words[0]) {
            Some(Key::Top) | Some(Key::Bottom) => (w / 2.0, along(key(words[0]), None, h, Key::Bottom)),
            Some(k) => (along(Some(k), None, w, Key::Right), h / 2.0),
            None => (lens.length(words[0], w)?, h / 2.0),
        },
        2 => {
            let (a, b) = (key(words[0]), key(words[1]));
            let swapped = matches!(a, Some(Key::Top) | Some(Key::Bottom)) || matches!(b, Some(Key::Left) | Some(Key::Right));
            let (xw, yw) = if swapped { (words[1], words[0]) } else { (words[0], words[1]) };
            let x = match key(xw) {
                Some(k) => along(Some(k), None, w, Key::Right),
                None => lens.length(xw, w)?,
            };
            let y = match key(yw) {
                Some(k) => along(Some(k), None, h, Key::Bottom),
                None => lens.length(yw, h)?,
            };
            (x, y)
        }
        3 | 4 => {
            let mut x = None;
            let mut y = None;
            let mut i = 0;
            while i < words.len() {
                let k = key(words[i])?;
                let offset = match words.get(i + 1) {
                    Some(next) if key(next).is_none() => {
                        i += 1;
                        Some(*next)
                    }
                    _ => None,
                };
                let horizontal = matches!(k, Key::Left | Key::Right);
                let vertical = matches!(k, Key::Top | Key::Bottom);
                if horizontal || (k == Key::Center && x.is_none() && y.is_some()) {
                    let off = match offset {
                        Some(o) => Some(lens.length(o, w)?),
                        None => None,
                    };
                    x = Some(along(Some(k), off, w, Key::Right));
                } else if vertical || k == Key::Center {
                    let off = match offset {
                        Some(o) => Some(lens.length(o, h)?),
                        None => None,
                    };
                    y = Some(along(Some(k), off, h, Key::Bottom));
                }
                i += 1;
            }
            (x.unwrap_or(w / 2.0), y.unwrap_or(h / 2.0))
        }
        _ => return None,
    };
    Some((frame.x + x, frame.y + y))
}

fn circle(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let words: Vec<&str> = args.split_whitespace().collect();
    let (before, after) = split_at_keyword(&words);
    let Some((cx, cy)) = position(&after, frame, lens) else {
        return Built::Invalid;
    };
    let nearest = (cx - frame.x).abs().min((frame.x + frame.w - cx).abs()).min((cy - frame.y).abs()).min((frame.y + frame.h - cy).abs());
    let farthest = (cx - frame.x).abs().max((frame.x + frame.w - cx).abs()).max((cy - frame.y).abs()).max((frame.y + frame.h - cy).abs());
    let r = match before.as_slice() {
        [] => nearest,
        [w] if w.eq_ignore_ascii_case("closest-side") => nearest,
        [w] if w.eq_ignore_ascii_case("farthest-side") => farthest,
        [w] => {
            let base = ((frame.w * frame.w + frame.h * frame.h) / 2.0).sqrt();
            match lens.length(w, base) {
                Some(r) if r >= 0.0 => r,
                _ => return Built::Invalid,
            }
        }
        _ => return Built::Invalid,
    };
    if !(r > 0.0) {
        return Built::Empty;
    }
    shapes::ellipse_to_path(cx, cy, r, r).map(|p| (p, FillRule::NonZero)).into()
}

fn ellipse(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let words: Vec<&str> = args.split_whitespace().collect();
    let (before, after) = split_at_keyword(&words);
    let Some((cx, cy)) = position(&after, frame, lens) else {
        return Built::Invalid;
    };
    let side = |word: Option<&&str>, near: f32, far: f32, size: f32| -> Option<f32> {
        match word {
            None => Some(near),
            Some(w) if w.eq_ignore_ascii_case("closest-side") => Some(near),
            Some(w) if w.eq_ignore_ascii_case("farthest-side") => Some(far),
            Some(w) => lens.length(w, size).filter(|r| *r >= 0.0),
        }
    };
    let (nx, fx) = {
        let (a, b) = ((cx - frame.x).abs(), (frame.x + frame.w - cx).abs());
        (a.min(b), a.max(b))
    };
    let (ny, fy) = {
        let (a, b) = ((cy - frame.y).abs(), (frame.y + frame.h - cy).abs());
        (a.min(b), a.max(b))
    };
    if before.len() != 0 && before.len() != 2 {
        return Built::Invalid;
    }
    let (Some(rx), Some(ry)) = (side(before.first(), nx, fx, frame.w), side(before.get(1), ny, fy, frame.h)) else {
        return Built::Invalid;
    };
    if !(rx > 0.0 && ry > 0.0) {
        return Built::Empty;
    }
    shapes::ellipse_to_path(cx, cy, rx, ry).map(|p| (p, FillRule::NonZero)).into()
}

/// One to four values in the order top, right, bottom, left (the rule of margins).
fn four<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    match values {
        [a] => Some([*a, *a, *a, *a]),
        [a, b] => Some([*a, *b, *a, *b]),
        [a, b, c] => Some([*a, *b, *c, *b]),
        [a, b, c, d] => Some([*a, *b, *c, *d]),
        _ => None,
    }
}

fn inset(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let words: Vec<&str> = args.split_whitespace().collect();
    let round = words.iter().position(|w| w.eq_ignore_ascii_case("round"));
    let (edges, radii) = match round {
        Some(i) => (&words[..i], &words[i + 1..]),
        None => (&words[..], &words[..0]),
    };
    let Some([top, right, bottom, left]) = four(edges) else {
        return Built::Invalid;
    };
    let (Some(top), Some(right), Some(bottom), Some(left)) = (
        lens.length(top, frame.h),
        lens.length(right, frame.w),
        lens.length(bottom, frame.h),
        lens.length(left, frame.w),
    ) else {
        return Built::Invalid;
    };
    let (x, y) = (frame.x + left, frame.y + top);
    let (w, h) = (frame.w - left - right, frame.h - top - bottom);
    if !(w > 0.0 && h > 0.0) {
        return Built::Empty;
    }

    // Border radius: up to four horizontal values, then `/` and up to four vertical ones.
    let mut horizontal: Vec<&str> = Vec::new();
    let mut vertical: Vec<&str> = Vec::new();
    let mut after_slash = false;
    for w in radii {
        if *w == "/" {
            after_slash = true;
        } else if after_slash {
            vertical.push(w);
        } else {
            horizontal.push(w);
        }
    }
    let mut corners = [(0.0f32, 0.0f32); 4];
    if !horizontal.is_empty() {
        if vertical.is_empty() {
            vertical = horizontal.clone();
        }
        // The order of the shorthand is top-left, top-right, bottom-right, bottom-left, as for margins.
        let (Some(hs), Some(vs)) = (four(&horizontal), four(&vertical)) else {
            return Built::Invalid;
        };
        for i in 0..4 {
            let (Some(rx), Some(ry)) = (lens.length(hs[i], w), lens.length(vs[i], h)) else {
                return Built::Invalid;
            };
            if rx < 0.0 || ry < 0.0 {
                return Built::Invalid;
            }
            corners[i] = (rx, ry);
        }
    }
    if corners.iter().all(|c| c.0 <= 0.0 || c.1 <= 0.0) {
        return Rect::from_xywh(x, y, w, h)
            .map(|r| (Arc::new(tiny_skia_path::PathBuilder::from_rect(r)), FillRule::NonZero))
            .into();
    }
    shapes::rounded_rect_path(x, y, w, h, corners).map(|p| (p, FillRule::NonZero)).into()
}

/// `xywh(x y w h [round ...])` is an `inset()` written from the top-left corner.
fn xywh(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let words: Vec<&str> = args.split_whitespace().collect();
    if words.len() < 4 {
        return Built::Invalid;
    }
    let (Some(x), Some(y), Some(w), Some(h)) = (
        lens.length(words[0], frame.w),
        lens.length(words[1], frame.h),
        lens.length(words[2], frame.w),
        lens.length(words[3], frame.h),
    ) else {
        return Built::Invalid;
    };
    if w < 0.0 || h < 0.0 {
        return Built::Invalid;
    }
    let right = frame.w - x - w;
    let bottom = frame.h - y - h;
    let text = format!("{}px {}px {}px {}px {}", y, right, bottom, x, words[4..].join(" "));
    inset(&text, frame, lens)
}

/// `rect(top right bottom left [round ...])`: the edges are measured from the top-left corner of the box.
fn rect(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let words: Vec<&str> = args.split_whitespace().collect();
    if words.len() < 4 {
        return Built::Invalid;
    }
    let (Some(top), Some(right), Some(bottom), Some(left)) = (
        lens.length(words[0], frame.h),
        lens.length(words[1], frame.w),
        lens.length(words[2], frame.h),
        lens.length(words[3], frame.w),
    ) else {
        return Built::Invalid;
    };
    let text = format!(
        "{}px {}px {}px {}px {}",
        top,
        frame.w - right,
        frame.h - bottom,
        left,
        words[4..].join(" ")
    );
    inset(&text, frame, lens)
}

/// The fill rule keyword that may start `polygon()` and `path()`, with what is left.
fn fill_rule(args: &str) -> (FillRule, &str) {
    let t = args.trim_start();
    for (word, rule) in [("nonzero", FillRule::NonZero), ("evenodd", FillRule::EvenOdd)] {
        if let Some(rest) = t.strip_prefix(word) {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix(',') {
                return (rule, rest);
            }
        }
    }
    (FillRule::NonZero, t)
}

fn polygon(args: &str, frame: &Frame, lens: &Lens) -> Built {
    let (rule, rest) = fill_rule(args);
    let mut builder = tiny_skia_path::PathBuilder::new();
    let mut count = 0;
    for pair in rest.split(',') {
        let words: Vec<&str> = pair.split_whitespace().collect();
        if words.len() != 2 {
            return Built::Invalid;
        }
        let (Some(x), Some(y)) = (lens.length(words[0], frame.w), lens.length(words[1], frame.h)) else {
            return Built::Invalid;
        };
        if count == 0 {
            builder.move_to(frame.x + x, frame.y + y);
        } else {
            builder.line_to(frame.x + x, frame.y + y);
        }
        count += 1;
    }
    if count < 3 {
        return Built::Empty;
    }
    builder.close();
    builder.finish().map(|p| (Arc::new(p), rule)).into()
}

fn path(args: &str, frame: &Frame) -> Built {
    let (rule, rest) = fill_rule(args);
    let rest = rest.trim();
    let data = match rest.chars().next() {
        Some(q @ ('"' | '\'')) if rest.len() >= 2 && rest.ends_with(q) => &rest[1..rest.len() - 1],
        _ => return Built::Invalid,
    };
    let Some(path) = shapes::path_from_data(data) else {
        return Built::Empty;
    };
    // The coordinates count from the top-left corner of the reference box.
    match (*path).clone().transform(Transform::from_translate(frame.x, frame.y)) {
        Some(p) => Built::Shape(Arc::new(p), rule),
        None => Built::Empty,
    }
}
