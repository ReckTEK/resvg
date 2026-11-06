// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use crate::OptionLog;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What a render needs besides the node and the pixmap.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// The region a layer or a filter may cover.
    pub max_bbox: tiny_skia::IntRect,
    /// The most pixels one layer or pattern tile may hold.
    pub max_layer_pixels: u64,
    /// Pattern tiles and stroke outlines built so far.
    pub cache: &'a RenderCache,
    /// Layers drawn ahead of the pixmap that is drawn on: the top-level groups that hold filters or masks.
    pub prepared: Option<&'a PreparedLayers>,
}

impl<'a> Context<'a> {
    pub fn new(
        max_bbox: tiny_skia::IntRect,
        max_layer_pixels: u64,
        cache: &'a RenderCache,
    ) -> Self {
        Context {
            max_bbox,
            max_layer_pixels,
            cache,
            prepared: None,
        }
    }
}

/// A pattern drawn once into a tile, and the transform that places the tile.
pub struct PatternTile {
    pub pixmap: tiny_skia::Pixmap,
    pub transform: tiny_skia::Transform,
}

/// A tile depends on the pattern, on the scale it is drawn at, and on the region layers inside
/// it may cover.
type PatternKey = (usize, u32, u32, [i32; 4]);

/// Pattern tiles kept between draws, so a pattern shared by many paths, or drawn again by the
/// next band or the next call, is drawn into its tile once. A tile is the same pixels every
/// time it is built, so using one changes nothing.
///
/// Safe to share between threads. It remembers patterns by address and must not outlive the
/// tree they are in.
#[derive(Default)]
pub struct RenderCache {
    patterns: Mutex<HashMap<PatternKey, Arc<PatternTile>>>,
    outlines: OutlineShards,
    #[cfg(feature = "png-images")]
    pngs: PngCache,
}

/// PNG pictures decoded once, by the address of the bytes they came from.
#[cfg(feature = "png-images")]
#[derive(Default)]
struct PngCache {
    map: Mutex<HashMap<usize, PngEntry>>,
    bytes: std::sync::atomic::AtomicUsize,
}

/// A decoded picture, or `None` where the bytes did not decode, with the bytes held so their address is never reused.
#[cfg(feature = "png-images")]
struct PngEntry {
    _source: Arc<Vec<u8>>,
    pixmap: Option<Arc<tiny_skia::Pixmap>>,
}

/// The most bytes of decoded pictures kept; past it all of them are dropped, which is only slower.
#[cfg(feature = "png-images")]
const PNG_BUDGET: usize = 128 << 20;

/// A stroke outline depends on the path (with its stroke and dashes) and on the resolution scale it is made for.
type OutlineKey = (usize, u32);

/// Stroke outlines, in shards so threads drawing different paths do not wait for one another.
#[derive(Default)]
struct OutlineShards {
    shards: [Mutex<HashMap<OutlineKey, Arc<tiny_skia::Path>>>; OUTLINE_SHARDS],
    bytes: std::sync::atomic::AtomicUsize,
}

const OUTLINE_SHARDS: usize = 16;

/// The most bytes of outlines kept; past it all of them are dropped, which is only slower.
const OUTLINE_BUDGET: usize = 64 << 20;

impl std::fmt::Debug for RenderCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RenderCache(..)")
    }
}

impl RenderCache {
    /// The most tiles kept; past it the oldest are all dropped, which is only slower.
    const MAX_TILES: usize = 256;

    pub(crate) fn pattern(&self, key: PatternKey) -> Option<Arc<PatternTile>> {
        let map = self.patterns.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&key).cloned()
    }

    /// The outline of a stroked (and dashed) path made earlier at this resolution scale.
    pub(crate) fn outline(&self, key: OutlineKey) -> Option<Arc<tiny_skia::Path>> {
        let shard = &self.outlines.shards[outline_shard(key)];
        shard.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned()
    }

    /// The pixels of a PNG, decoded the first time and kept. `None` where it does not decode.
    #[cfg(feature = "png-images")]
    pub(crate) fn png(&self, data: &Arc<Vec<u8>>) -> Option<Arc<tiny_skia::Pixmap>> {
        use std::sync::atomic::Ordering;
        let key = Arc::as_ptr(data) as usize;
        if let Some(entry) = self.pngs.map.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return entry.pixmap.clone();
        }

        // Decoded outside the lock: two threads may both decode a first sight, and one result wins.
        let pixmap = crate::image::decode_png(data);
        let size = pixmap.as_ref().map_or(0, |p| p.data().len()) + 64;
        let mut map = self.pngs.map.lock().unwrap_or_else(|e| e.into_inner());
        if self.pngs.bytes.fetch_add(size, Ordering::Relaxed) + size > PNG_BUDGET {
            map.clear();
            self.pngs.bytes.store(size, Ordering::Relaxed);
        }
        map.insert(
            key,
            PngEntry {
                _source: data.clone(),
                pixmap: pixmap.clone(),
            },
        );
        pixmap
    }

    /// Keeps an outline for the next draw of the same path.
    pub(crate) fn insert_outline(&self, key: OutlineKey, outline: Arc<tiny_skia::Path>) {
        use std::sync::atomic::Ordering;
        let size = outline.verbs().len() + outline.points().len() * 8 + 64;
        if self.outlines.bytes.fetch_add(size, Ordering::Relaxed) + size > OUTLINE_BUDGET {
            for shard in &self.outlines.shards {
                shard.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
            self.outlines.bytes.store(size, Ordering::Relaxed);
        }
        let shard = &self.outlines.shards[outline_shard(key)];
        shard.lock().unwrap_or_else(|e| e.into_inner()).insert(key, outline);
    }

    pub(crate) fn insert_pattern(&self, key: PatternKey, tile: Arc<PatternTile>) {
        let mut map = self.patterns.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= Self::MAX_TILES {
            map.clear();
        }
        map.insert(key, tile);
    }
}

fn outline_shard(key: OutlineKey) -> usize {
    // paths are boxed at least 16 bytes apart, so the low bits carry nothing
    ((key.0 >> 4) ^ key.1 as usize) % OUTLINE_SHARDS
}

pub(crate) fn pattern_key(
    pattern: &usvg::Pattern,
    sx: f32,
    sy: f32,
    max_bbox: tiny_skia::IntRect,
) -> PatternKey {
    (
        pattern as *const usvg::Pattern as usize,
        sx.to_bits(),
        sy.to_bits(),
        [
            max_bbox.left(),
            max_bbox.top(),
            max_bbox.right(),
            max_bbox.bottom(),
        ],
    )
}

/// A layer, or part of one: a pixmap that holds the `window` of a `canvas`-sized picture.
///
/// A layer that is cut to the part in use is still the layer it would have been, drawn with the same transform, so every pixel
/// of it is the pixel the whole layer holds.
pub(crate) struct Layer {
    pub pixmap: tiny_skia::Pixmap,
    pub window: tiny_skia::IntRect,
    pub canvas: (u32, u32),
}

impl Layer {
    pub(crate) fn new(window: tiny_skia::IntRect, canvas: (u32, u32)) -> Option<Self> {
        let pixmap = tiny_skia::Pixmap::new(window.width(), window.height())?;
        Some(Layer {
            pixmap,
            window,
            canvas,
        })
    }

    /// A layer over the same window of the same canvas as `pixmap`.
    pub(crate) fn like(pixmap: &tiny_skia::PixmapMut) -> Option<Self> {
        Self::new(pixmap.window(), pixmap.canvas_size())
    }

    fn is_whole(&self) -> bool {
        self.window.x() == 0
            && self.window.y() == 0
            && self.window.width() == self.canvas.0
            && self.window.height() == self.canvas.1
    }

    pub(crate) fn as_mut(&mut self) -> Option<tiny_skia::PixmapMut<'_>> {
        if self.is_whole() {
            Some(self.pixmap.as_mut())
        } else {
            tiny_skia::PixmapMut::from_bytes_window(
                self.pixmap.data_mut(),
                self.window,
                self.canvas.0,
                self.canvas.1,
            )
        }
    }

    fn bytes(&self) -> u64 {
        u64::from(self.window.width()) * u64::from(self.window.height()) * 4
    }
}

/// The layer of a group that makes one, drawn ahead of the pixmap it will be composited onto.
pub struct PreparedLayer {
    layer: Layer,
    ibbox: tiny_skia::IntRect,
    rest: tiny_skia::Transform,
}

impl PreparedLayer {
    /// The memory the layer holds.
    pub fn bytes(&self) -> u64 {
        self.layer.bytes()
    }
}

/// Layers prepared by [`crate::prepare_layer`], found again by the group they belong to.
#[derive(Default)]
pub struct PreparedLayers {
    map: HashMap<usize, Option<PreparedLayer>>,
}

impl PreparedLayers {
    /// No layers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps the layer of `group`. `None` records that the group draws nothing (its layer was over the limit or empty),
    /// so a draw skips it as a direct draw would.
    pub fn insert(&mut self, group: &usvg::Group, layer: Option<PreparedLayer>) {
        self.map.insert(group_key(group), layer);
    }

    /// The memory the layers hold.
    pub fn bytes(&self) -> u64 {
        self.map.values().flatten().map(PreparedLayer::bytes).sum()
    }

    /// Whether no group has a layer here.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

fn group_key(group: &usvg::Group) -> usize {
    group as *const usvg::Group as usize
}

pub fn render_nodes(
    parent: &usvg::Group,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    for node in parent.children() {
        render_node(node, ctx, transform, pixmap);
    }
}

pub fn render_node(
    node: &usvg::Node,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    // A node that cannot touch the pixmap's window costs this test and nothing else, its subtree included.
    match crate::bounds::node_bounds(node, transform) {
        Some(b) => {
            let window = pixmap.window();
            if b.right() <= window.left() as f32
                || b.bottom() <= window.top() as f32
                || b.left() >= window.right() as f32
                || b.top() >= window.bottom() as f32
            {
                return;
            }
        }
        None => return,
    }

    match node {
        usvg::Node::Group(group) => {
            render_group(group, ctx, transform, pixmap);
        }
        usvg::Node::Path(path) => {
            crate::path::render(
                path,
                tiny_skia::BlendMode::SourceOver,
                ctx,
                transform,
                pixmap,
            );
        }
        usvg::Node::Image(image) => {
            crate::image::render(image, ctx.cache, transform, pixmap);
        }
        usvg::Node::Text(text) => {
            render_group(text.flattened(), ctx, transform, pixmap);
        }
    }
}

/// What a group that makes a layer needs before its layer is drawn: the part of its transform a filter leaves to the
/// composite, and the context its content is drawn with.
fn layer_setup<'a>(
    group: &usvg::Group,
    ctx: &Context<'a>,
    transform: tiny_skia::Transform,
) -> Option<(tiny_skia::Transform, Context<'a>)> {
    let rest = if group.filters().is_empty() {
        tiny_skia::Transform::identity()
    } else {
        let sx = libm::hypotf(transform.sx, transform.ky);
        let sy = libm::hypotf(transform.kx, transform.sy);
        tiny_skia::Transform::from_row(
            transform.sx / sx,
            transform.ky / sx,
            transform.kx / sy,
            transform.sy / sy,
            0.0,
            0.0,
        )
    };
    let inv_rest = rest.invert()?;

    let max_bbox = ctx.max_bbox.to_rect().transform(inv_rest)?.round_out()?;
    // The content of a layer is never one of the prepared layers.
    let layer_ctx = Context {
        max_bbox,
        prepared: None,
        ..*ctx
    };
    Some((rest, layer_ctx))
}

fn render_group(
    group: &usvg::Group,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) -> Option<()> {
    let transform = transform.pre_concat(group.transform());

    if !group.should_isolate() {
        render_nodes(group, ctx, transform, pixmap);
        return Some(());
    }

    if let Some(prepared) = ctx.prepared {
        if let Some(entry) = prepared.map.get(&group_key(group)) {
            if let Some(entry) = entry {
                composite(group, &entry.layer, entry.ibbox, entry.rest, pixmap);
            }
            return Some(());
        }
    }

    let (rest, layer_ctx) = layer_setup(group, ctx, transform)?;
    let inv_rest = rest.invert()?;
    // Without filters `rest` is the identity and the layer is in the pixmap's own pixels, so
    // only the part of it inside the pixmap's window needs drawing.
    let visible = group.filters().is_empty().then(|| pixmap.window());
    let (layer, ibbox) = render_layer(
        group,
        &layer_ctx,
        inv_rest.pre_concat(transform),
        visible,
    )?;
    composite(group, &layer, ibbox, rest, pixmap);

    Some(())
}

/// Draws a group's layer onto the pixmap with the group's opacity and blend mode.
fn composite(
    group: &usvg::Group,
    layer: &Layer,
    ibbox: tiny_skia::IntRect,
    rest: tiny_skia::Transform,
    pixmap: &mut tiny_skia::PixmapMut,
) {
    let paint = tiny_skia::Paint {
        shader: tiny_skia::Pattern::new(
            layer.pixmap.as_ref(),
            tiny_skia::SpreadMode::Pad,
            tiny_skia::FilterQuality::Bilinear,
            group.opacity().get(),
            tiny_skia::Transform::from_translate(
                (ibbox.x() + layer.window.x()) as f32,
                (ibbox.y() + layer.window.y()) as f32,
            ),
        ),
        blend_mode: convert_blend_mode(group.blend_mode()),
        anti_alias: true,
        ..tiny_skia::Paint::default()
    };
    let path = tiny_skia::PathBuilder::from_rect(ibbox.to_rect());
    pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, rest, None);
}

/// The part of [`render_group`] before the composite: draws the layer of a group that makes one, whole.
///
/// `parent_transform` and `max_bbox` are as for [`crate::render_node_in_place`]. The result is composited by
/// [`crate::render_node_in_place_with`] given [`PreparedLayers`] that hold it, onto any window of the picture, as often as
/// wanted. `None` when the group draws nothing (its layer is empty or over `max_layer_pixels`).
pub fn prepare_layer(
    group: &usvg::Group,
    parent_transform: tiny_skia::Transform,
    max_bbox: tiny_skia::IntRect,
    max_layer_pixels: u64,
    cache: &RenderCache,
) -> Option<PreparedLayer> {
    if !group.should_isolate() {
        return None;
    }
    let ctx = Context::new(max_bbox, max_layer_pixels, cache);
    let transform = parent_transform.pre_concat(group.transform());
    let (rest, layer_ctx) = layer_setup(group, &ctx, transform)?;
    let inv_rest = rest.invert()?;
    let (layer, ibbox) = render_layer(group, &layer_ctx, inv_rest.pre_concat(transform), None)?;
    Some(PreparedLayer { layer, ibbox, rest })
}

/// Renders an isolated group into a new layer, returning it and its position.
///
/// `visible` is the part of the layer that will be used (in the pixels the layer's own transform draws to), when only that
/// part needs drawing: the layer is then a window of the layer it would have been, which keeps every pixel of it.
fn render_layer(
    group: &usvg::Group,
    ctx: &Context<'_>,
    transform: tiny_skia::Transform,
    visible: Option<tiny_skia::IntRect>,
) -> Option<(Layer, tiny_skia::IntRect)> {
    let bbox = group.layer_bounding_box().transform(transform)?;

    let mut ibbox = if group.filters().is_empty() {
        // Convert group bbox into an integer one, expanding each side outwards by 2px
        // to make sure that anti-aliased pixels would not be clipped.
        tiny_skia::IntRect::from_xywh(
            (bbox.x().floor() as i32).checked_sub(2)?,
            (bbox.y().floor() as i32).checked_sub(2)?,
            (bbox.width().ceil() as u32).checked_add(4)?,
            (bbox.height().ceil() as u32).checked_add(4)?,
        )?
    } else {
        // The bounding box for groups with filters is special and should not be expanded by 2px,
        // because it's already acting as a clipping region.
        let bbox = tiny_skia::IntRect::from_xywh(
            bbox.x().floor() as i32,
            bbox.y().floor() as i32,
            bbox.width().ceil().max(1.0) as u32,
            bbox.height().ceil().max(1.0) as u32,
        )?;
        // Make sure our filter region is not bigger than 4x the canvas size.
        // This is required mainly to prevent huge filter regions that would tank the performance.
        // It should not affect the final result in any way.
        crate::geom::fit_to_rect(bbox, ctx.max_bbox)?
    };

    // Make sure our layer is not bigger than 4x the canvas size.
    // This is required to prevent huge layers.
    if group.filters().is_empty() {
        ibbox = crate::geom::fit_to_rect(ibbox, ctx.max_bbox)?;
    }

    // The limit is on the whole layer, so that a window of the picture never decides differently from the whole picture.
    let layer_pixels = u64::from(ibbox.width()) * u64::from(ibbox.height());
    if layer_pixels > ctx.max_layer_pixels {
        log::warn!(
            "A group layer of {} pixels is over the limit of {}. Skipped.",
            layer_pixels,
            ctx.max_layer_pixels
        );
        return None;
    }

    // A layer larger than the part that is used is drawn only where it is used. Not done when something inside has a
    // filter, whose region is cut to `max_bbox`, which is measured from the layer's corner, or when the group has a mask,
    // which is drawn at the layer's whole size.
    let canvas = (ibbox.width(), ibbox.height());
    let window = match visible {
        Some(visible) if !has_filters(group) && group.mask().is_none() => {
            let cut = crate::geom::fit_to_rect(ibbox, visible)?;
            tiny_skia::IntRect::from_xywh(
                cut.x() - ibbox.x(),
                cut.y() - ibbox.y(),
                cut.width(),
                cut.height(),
            )?
        }
        _ => tiny_skia::IntRect::from_xywh(0, 0, canvas.0, canvas.1)?,
    };

    let shift_ts = {
        // Original shift.
        let mut dx = bbox.x();
        let mut dy = bbox.y();

        // Account for subpixel positioned layers.
        dx -= bbox.x() - ibbox.x() as f32;
        dy -= bbox.y() - ibbox.y() as f32;

        tiny_skia::Transform::from_translate(-dx, -dy)
    };

    let transform = shift_ts.pre_concat(transform);

    let mut layer = Layer::new(window, canvas)
        .log_none(|| log::warn!("Failed to allocate a group layer for: {:?}.", ibbox))?;

    render_nodes(group, ctx, transform, &mut layer.as_mut()?);

    if !group.filters().is_empty() {
        for filter in group.filters() {
            crate::filter::apply(filter, transform, &mut layer.pixmap);
        }
    }

    if let Some(clip_path) = group.clip_path() {
        crate::clip::apply(clip_path, transform, &mut layer);
    }

    if let Some(mask) = group.mask() {
        crate::mask::apply(mask, ctx, transform, &mut layer.pixmap);
    }

    Some((layer, ibbox))
}

/// Whether `group` or anything it draws has a filter.
fn has_filters(group: &usvg::Group) -> bool {
    if !group.filters().is_empty() {
        return true;
    }

    let mut mask = group.mask();
    while let Some(m) = mask {
        if has_filters(m.root()) {
            return true;
        }
        mask = m.mask();
    }

    group.children().iter().any(|child| match child {
        usvg::Node::Group(g) => has_filters(g),
        usvg::Node::Text(t) => has_filters(t.flattened()),
        usvg::Node::Image(image) => match image.kind() {
            usvg::ImageKind::SVG(tree) => has_filters(tree.root()),
            _ => false,
        },
        usvg::Node::Path(_) => false,
    })
}

pub fn convert_blend_mode(mode: usvg::BlendMode) -> tiny_skia::BlendMode {
    match mode {
        usvg::BlendMode::Normal => tiny_skia::BlendMode::SourceOver,
        usvg::BlendMode::Multiply => tiny_skia::BlendMode::Multiply,
        usvg::BlendMode::Screen => tiny_skia::BlendMode::Screen,
        usvg::BlendMode::Overlay => tiny_skia::BlendMode::Overlay,
        usvg::BlendMode::Darken => tiny_skia::BlendMode::Darken,
        usvg::BlendMode::Lighten => tiny_skia::BlendMode::Lighten,
        usvg::BlendMode::ColorDodge => tiny_skia::BlendMode::ColorDodge,
        usvg::BlendMode::ColorBurn => tiny_skia::BlendMode::ColorBurn,
        usvg::BlendMode::HardLight => tiny_skia::BlendMode::HardLight,
        usvg::BlendMode::SoftLight => tiny_skia::BlendMode::SoftLight,
        usvg::BlendMode::Difference => tiny_skia::BlendMode::Difference,
        usvg::BlendMode::Exclusion => tiny_skia::BlendMode::Exclusion,
        usvg::BlendMode::Hue => tiny_skia::BlendMode::Hue,
        usvg::BlendMode::Saturation => tiny_skia::BlendMode::Saturation,
        usvg::BlendMode::Color => tiny_skia::BlendMode::Color,
        usvg::BlendMode::Luminosity => tiny_skia::BlendMode::Luminosity,
        usvg::BlendMode::PlusLighter => tiny_skia::BlendMode::Plus,
    }
}

#[cfg(test)]
mod tests {

    /// A layer over the limit is skipped, one under it is drawn.
    #[test]
    fn layer_limit_skips_the_element() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" opacity="0.5"/></svg>"#;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();

        let draw = |limit: u64| {
            let mut pixmap = tiny_skia::Pixmap::new(20, 20).unwrap();
            crate::render_with(
                &tree,
                tiny_skia::Transform::identity(),
                &mut pixmap.as_mut(),
                limit,
                &crate::RenderCache::default(),
            );
            pixmap.pixel(10, 10).unwrap().alpha()
        };

        assert_eq!(draw(10), 0);
        assert!(draw(1 << 20) > 0);
    }

    /// Pixels the caller decoded draw exactly as the same picture decoded by the renderer.
    #[cfg(feature = "raster-images")]
    #[test]
    fn decoded_image_matches_png() {
        let mut source = tiny_skia::Pixmap::new(3, 2).unwrap();
        for (i, p) in source.data_mut().chunks_exact_mut(4).enumerate() {
            let a = 40 + 40 * i as u8;
            p.copy_from_slice(&[a / 2, a / 3, a / 4, a]);
        }
        let png = std::sync::Arc::new(source.encode_png().unwrap());
        let decoded = std::sync::Arc::new(usvg::DecodedImage {
            width: 3,
            height: 2,
            pixels: source.data().into(),
        });

        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="30" height="20"><image width="30" height="20" xlink:href="x" image-rendering="optimizeSpeed"/></svg>"#;
        let render = |kind: usvg::ImageKind| {
            let options = usvg::Options {
                image_href_resolver: usvg::ImageHrefResolver {
                    resolve_string: Box::new(move |_, _| Some(kind.clone())),
                    ..usvg::ImageHrefResolver::default()
                },
                ..usvg::Options::default()
            };
            let tree = usvg::Tree::from_str(svg, &options).unwrap();
            let mut pixmap = tiny_skia::Pixmap::new(30, 20).unwrap();
            crate::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            pixmap
        };

        let a = render(usvg::ImageKind::PNG(png));
        let b = render(usvg::ImageKind::Decoded(decoded));
        assert_eq!(a.data(), b.data());
        assert!(a.data().iter().any(|&v| v != 0));
    }

    // Derived from https://github.com/servo/servo/issues/42258.
    #[test]
    fn filter_bbox_outside_int_rect() {
        let svg = r#"<svg filter="url(#f)"><filter id="f" x="2em"><feFlood/></filter><path d="M0 0H1e8V1"/></svg>"#;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(1, 1).unwrap();

        // Just make sure we don't panic.
        crate::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
    }
}
