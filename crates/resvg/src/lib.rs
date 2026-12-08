// Copyright 2017 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

/*!
[resvg](https://github.com/linebender/resvg) is an SVG rendering library.
*/

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![allow(clippy::field_reassign_with_default)]
#![allow(clippy::identity_op)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::uninlined_format_args)]
#![allow(clippy::upper_case_acronyms)]
#![allow(clippy::wrong_self_convention)]

pub use tiny_skia;
pub use usvg;

mod bounds;
mod clip;
mod filter;
mod geom;
mod image;
mod mask;
mod path;
mod render;

pub use render::{prepare_layer, CacheBudgets, PreparedLayer, PreparedLayers, RenderCache};

/// Renders a tree onto the pixmap.
///
/// `transform` will be used as a root transform.
/// Can be used to position SVG inside the `pixmap`.
///
/// Nodes whose bounds miss the pixmap are skipped, nested ones included.
///
/// The produced content is in the sRGB color space.
pub fn render(
    tree: &usvg::Tree,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    render_with(
        tree,
        transform,
        pixmap,
        default_layer_pixels(pixmap),
        &RenderCache::default(),
    );
}

/// Like [`render`], with a limit on the pixels of one layer and a cache shared between calls.
///
/// A layer is the offscreen picture of a group that has opacity, a clip path, a mask, a filter
/// or a blend mode, and of a pattern tile. One that would hold more than `max_layer_pixels` is
/// not drawn: its element is skipped with a warning. [`render`] allows what it always did,
/// the area of five times the pixmap in each direction.
///
/// `cache` keeps pattern tiles, so paths that share a pattern, and bands or calls that draw
/// it again, build the tile once. It must not outlive `tree`.
pub fn render_with(
    tree: &usvg::Tree,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
    max_layer_pixels: u64,
    cache: &RenderCache,
) {
    let (canvas_width, canvas_height) = pixmap.canvas_size();
    let max_bbox = max_filter_bbox(canvas_width, canvas_height);
    let needed_bbox = tiny_skia::IntRect::from_xywh(0, 0, canvas_width, canvas_height).unwrap();

    let ctx = render::Context::new(max_bbox, needed_bbox, max_layer_pixels, cache);
    render::render_nodes(tree.root(), &ctx, transform, pixmap);
}

/// Draws `node` as [`render`] would, in place: the same transform handling, culling, layers
/// and filters, onto `pixmap` as it is.
///
/// `parent_transform` is the root transform times those of the node's ancestors; the node's
/// own transform (a group's) is applied here. `max_bbox` is what [`max_filter_bbox`] gives
/// for the size of the whole picture, which may be larger than `pixmap` when `pixmap` is one
/// band of it.
pub fn render_node_in_place(
    node: &usvg::Node,
    parent_transform: tiny_skia::Transform,
    max_bbox: tiny_skia::IntRect,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    render_node_in_place_with(
        node,
        parent_transform,
        max_bbox,
        pixmap,
        u64::from(max_bbox.width()) * u64::from(max_bbox.height()),
        &RenderCache::default(),
        None,
    );
}

/// Like [`render_node_in_place`], with a limit on the pixels of one layer and a shared cache.
/// See [`render_with`].
///
/// A group that has a layer in `prepared` (see [`prepare_layer`]) is composited from it instead of being drawn again.
pub fn render_node_in_place_with(
    node: &usvg::Node,
    parent_transform: tiny_skia::Transform,
    max_bbox: tiny_skia::IntRect,
    pixmap: &mut tiny_skia::PixmapMut,
    max_layer_pixels: u64,
    cache: &RenderCache,
    prepared: Option<&PreparedLayers>,
) {
    let (canvas_width, canvas_height) = pixmap.canvas_size();
    let needed_bbox = tiny_skia::IntRect::from_xywh(0, 0, canvas_width, canvas_height).unwrap();
    let mut ctx = render::Context::new(max_bbox, needed_bbox, max_layer_pixels, cache);
    ctx.prepared = prepared;
    render::render_node(node, &ctx, parent_transform, pixmap);
}

/// Where `node` can touch the picture, in pixels, with `parent_transform` as for
/// [`render_node_in_place`].
///
/// Conservative: strokes, markers, filter regions, clip paths, masks, nested images and the
/// edge pixels of anti-aliasing are all inside the answer, so a node whose bounds miss a
/// pixmap draws nothing on it. It may be larger than what is drawn. `None` means the node
/// draws nothing at all (hidden, empty, fully transparent).
pub fn device_bounds(
    node: &usvg::Node,
    parent_transform: tiny_skia::Transform,
) -> Option<tiny_skia::Rect> {
    bounds::node_bounds(node, parent_transform)
}

/// Renders a node onto the pixmap.
///
/// `transform` will be used as a root transform.
/// Can be used to position SVG inside the `pixmap`.
///
/// The expected pixmap size can be retrieved from `usvg::Node::abs_layer_bounding_box()`.
///
/// Returns `None` when `node` has a zero size.
///
/// The produced content is in the sRGB color space.
pub fn render_node(
    node: &usvg::Node,
    mut transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let bbox = node.abs_layer_bounding_box()?;

    let (canvas_width, canvas_height) = pixmap.canvas_size();
    let max_bbox = max_filter_bbox(canvas_width, canvas_height);
    let needed_bbox = tiny_skia::IntRect::from_xywh(0, 0, canvas_width, canvas_height).unwrap();

    transform = transform.pre_translate(-bbox.x(), -bbox.y());

    let cache = RenderCache::default();
    let ctx = render::Context::new(max_bbox, needed_bbox, default_layer_pixels(pixmap), &cache);
    render::render_node(node, &ctx, transform, pixmap);

    Some(())
}

pub(crate) trait OptionLog {
    fn log_none<F: FnOnce()>(self, f: F) -> Self;
}

impl<T> OptionLog for Option<T> {
    #[inline]
    fn log_none<F: FnOnce()>(self, f: F) -> Self {
        self.or_else(|| {
            f();
            None
        })
    }
}

/// The pixels of a layer that `render` has always allowed: what fits in `max_filter_bbox`.
fn default_layer_pixels(pixmap: &tiny_skia::PixmapMut) -> u64 {
    let (width, height) = pixmap.canvas_size();
    (u64::from(width) * 5).saturating_mul(u64::from(height) * 5)
}

/// The region a filter or a layer may cover when the picture is `width` by `height`:
/// two sizes out on every side. Layers are cut to it.
pub fn max_filter_bbox(width: u32, height: u32) -> tiny_skia::IntRect {
    tiny_skia::IntRect::from_xywh(
        i32::try_from(width).unwrap_or(i32::MAX).saturating_mul(-2),
        i32::try_from(height).unwrap_or(i32::MAX).saturating_mul(-2),
        width.saturating_mul(5),
        height.saturating_mul(5),
    )
    .unwrap_or_else(|| {
        tiny_skia::IntRect::from_ltrb(i32::MIN / 2, i32::MIN / 2, i32::MAX / 2, i32::MAX / 2)
            .unwrap()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn max_filter_bbox_is_clamped() {
        let bbox = super::max_filter_bbox(u32::MAX, u32::MAX);
        assert_eq!(bbox.left(), i32::MIN / 2);
        assert_eq!(bbox.top(), i32::MIN / 2);
        assert_eq!(bbox.right(), i32::MAX / 2);
        assert_eq!(bbox.bottom(), i32::MAX / 2);
    }
}
