// Copyright 2026 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where a node can touch the picture. Used to skip what cannot be seen, and by callers that
//! split a picture into bands. Every answer is larger than what is drawn, never smaller.

use tiny_skia::{Rect, Transform};

/// Pixels added around every answer: the 2 pixels `render_layer` adds around a layer, plus the
/// edge pixels of anti-aliasing, hairlines and bilinear sampling of a rotated layer.
const PAD: f32 = 4.0;

/// User units added around the outline of a stroke: the stroker approximates curves to within a
/// quarter of a unit at the scale the stroke bounding box is computed for.
const STROKE_SLACK: f32 = 0.25;

/// Used when a rectangle cannot be transformed (not finite): it is not safe to say anything.
pub(crate) fn everything() -> Rect {
    Rect::from_ltrb(-1e18, -1e18, 1e18, 1e18).unwrap()
}

fn grow(r: Rect, by: f32) -> Rect {
    Rect::from_ltrb(r.left() - by, r.top() - by, r.right() + by, r.bottom() + by)
        .unwrap_or_else(everything)
}

fn to_device(r: Rect, t: Transform) -> Rect {
    match r.transform(t) {
        Some(d) => grow(d, PAD),
        None => everything(),
    }
}

fn union(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(
            Rect::from_ltrb(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .unwrap_or_else(everything),
        ),
        (a, None) => a,
        (None, b) => b,
    }
}

/// See [`crate::device_bounds`].
pub(crate) fn node_bounds(node: &usvg::Node, parent: Transform) -> Option<Rect> {
    match node {
        usvg::Node::Group(group) => group_bounds(group, parent),
        usvg::Node::Path(path) => path_bounds(path, parent),
        usvg::Node::Image(image) => image_bounds(image, parent),
        usvg::Node::Text(text) => group_bounds(text.flattened(), parent),
    }
}

fn path_bounds(path: &usvg::Path, parent: Transform) -> Option<Rect> {
    if !path.is_visible() || (path.fill().is_none() && path.stroke().is_none()) {
        return None;
    }

    // The control points enclose the curve; the stroke box encloses the stroke.
    let mut local = path.data().bounds();
    if path.stroke().is_some() {
        let s = path.stroke_bounding_box();
        local = union(Some(local), Some(s)).unwrap();
        local = grow(local, STROKE_SLACK);
    }

    Some(to_device(local, parent))
}

fn image_bounds(image: &usvg::Image, parent: Transform) -> Option<Rect> {
    if !image.is_visible() {
        return None;
    }

    let mut r = Some(image.bounding_box());
    if let usvg::ImageKind::SVG(tree) = image.kind() {
        // A nested document is not cut to the image's size.
        let inner = children_bounds(tree.root(), parent)?;
        return union(r.map(|b| to_device(b, parent)), Some(inner));
    }

    r = r.map(|b| to_device(b, parent));
    r
}

fn group_bounds(group: &usvg::Group, parent: Transform) -> Option<Rect> {
    if group.opacity().get() == 0.0 && group.blend_mode() == usvg::BlendMode::Normal {
        return None;
    }

    if group.children().is_empty() && group.filters().is_empty() {
        return None;
    }

    let t = parent.pre_concat(group.transform());
    let layer = group.layer_bounding_box();

    // A group whose boxes could not be computed keeps the placeholder 0 0 1 1. The renderer
    // allocates exactly that for a group that isolates, so the box is right for it; for one
    // that does not, the children are the truth.
    let placeholder = layer.x() == 0.0 && layer.y() == 0.0 && layer.width() == 1.0 && layer.height() == 1.0;
    if placeholder && !group.should_isolate() {
        return children_bounds(group, t);
    }

    Some(to_device(grow(layer.to_rect(), STROKE_SLACK), t))
}

/// The children of `group`, where `t` already includes the group's own transform.
fn children_bounds(group: &usvg::Group, t: Transform) -> Option<Rect> {
    let mut r = None;
    for child in group.children() {
        r = union(r, node_bounds(child, t));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pixel a top-level node draws on its own must be inside its device bounds.
    #[test]
    fn bounds_hold_everything_drawn() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <defs>
              <filter id="b" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="6"/></filter>
              <filter id="o"><feOffset dx="20" dy="15"/></filter>
              <clipPath id="c"><circle cx="30" cy="30" r="12"/></clipPath>
              <marker id="m" markerWidth="10" markerHeight="10" refX="5" refY="5"><circle cx="5" cy="5" r="5" fill="red"/></marker>
              <pattern id="p" width="8" height="8" patternUnits="userSpaceOnUse"><rect width="4" height="4"/></pattern>
            </defs>
            <rect x="10" y="10" width="30" height="20" filter="url(#b)"/>
            <rect x="10" y="10" width="30" height="20" filter="url(#o)"/>
            <path d="M10 10 Q50 90 90 10" fill="none" stroke="blue" stroke-width="9" stroke-linejoin="miter"/>
            <path d="M10 50 L50 10 L90 50" fill="none" stroke="blue" stroke-width="6" stroke-miterlimit="20" marker-mid="url(#m)"/>
            <g transform="rotate(30 50 50)" opacity="0.5"><rect x="20" y="20" width="40" height="10" stroke="black" stroke-width="3"/></g>
            <g clip-path="url(#c)"><rect width="100" height="100" fill="green"/></g>
            <path d="M0 0H60V60H0Z" fill="url(#p)" stroke="black" stroke-dasharray="3 2" stroke-linecap="square" stroke-width="4"/>
            <line x1="5" y1="90" x2="95" y2="92" stroke="black" stroke-width="0.2"/>
        </svg>"##;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();

        for scale in [0.5_f32, 1.0, 3.0] {
            let ts = Transform::from_translate(150.0, 150.0).pre_scale(scale, scale);
            for node in tree.root().children() {
                let mut pixmap = tiny_skia::Pixmap::new(500, 500).unwrap();
                let max_bbox = crate::max_filter_bbox(500, 500);
                crate::render_node_in_place(node, ts, max_bbox, &mut pixmap.as_mut());
                let bounds = node_bounds(node, ts);
                for (i, p) in pixmap.pixels().iter().enumerate() {
                    if p.alpha() == 0 {
                        continue;
                    }
                    let (x, y) = ((i % 500) as f32, (i / 500) as f32);
                    let b = bounds.expect("a node that draws has bounds");
                    assert!(
                        x + 1.0 > b.left() && x < b.right() && y + 1.0 > b.top() && y < b.bottom(),
                        "pixel {x},{y} outside {b:?} at scale {scale}"
                    );
                }
            }
        }
    }

    /// Nodes that draw nothing have no bounds.
    #[test]
    fn nothing_has_no_bounds() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <rect width="5" height="5" visibility="hidden"/>
            <g opacity="0"><rect width="5" height="5"/></g>
        </svg>"##;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
        for node in tree.root().children() {
            assert!(node_bounds(node, Transform::identity()).is_none());
        }
    }
}
