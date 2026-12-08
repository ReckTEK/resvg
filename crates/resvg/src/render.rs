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
    /// The part of the target canvas that contributes to the final image.
    pub needed_bbox: tiny_skia::IntRect,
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
        needed_bbox: tiny_skia::IntRect,
        max_layer_pixels: u64,
        cache: &'a RenderCache,
    ) -> Self {
        Context {
            max_bbox,
            needed_bbox,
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

/// How many bytes each part of a [`RenderCache`] may keep. Past a budget the least recently used entries (for outlines, the
/// least recently used resolution scale) are dropped, which is only slower.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheBudgets {
    /// Stroke outlines.
    pub outlines: usize,
    /// Pictures decoded from embedded PNG data.
    pub pngs: usize,
    /// Pattern tiles.
    pub patterns: usize,
}

impl Default for CacheBudgets {
    fn default() -> Self {
        CacheBudgets {
            outlines: 16 << 20,
            pngs: 32 << 20,
            patterns: 32 << 20,
        }
    }
}

/// Pattern tiles kept between draws, so a pattern shared by many paths, or drawn again by the
/// next band or the next call, is drawn into its tile once. A tile is the same pixels every
/// time it is built, so using one changes nothing.
///
/// Safe to share between threads. It remembers patterns by address and must not outlive the
/// tree they are in.
#[derive(Default)]
pub struct RenderCache {
    budgets: CacheBudgets,
    patterns: Mutex<PatternStore>,
    outlines: OutlineShards,
    #[cfg(feature = "png-images")]
    pngs: Mutex<PngStore>,
}

/// Pattern tiles with the order they were last used in, and the bytes they hold.
#[derive(Default)]
struct PatternStore {
    map: HashMap<PatternKey, (Arc<PatternTile>, u64)>,
    bytes: usize,
    tick: u64,
}

fn tile_bytes(tile: &PatternTile) -> usize {
    tile.pixmap.data().len() + 64
}

/// PNG pictures decoded once, by the address of the bytes they came from.
#[cfg(feature = "png-images")]
#[derive(Default)]
struct PngStore {
    map: HashMap<usize, PngEntry>,
    bytes: usize,
    tick: u64,
}

/// A decoded picture, or `None` where the bytes did not decode, with the bytes held so their address is never reused.
#[cfg(feature = "png-images")]
struct PngEntry {
    _source: Arc<Vec<u8>>,
    pixmap: Option<Arc<tiny_skia::Pixmap>>,
    size: usize,
    used: u64,
}

/// A stroke outline depends on the path (with its stroke and dashes) and on the resolution scale it is made for.
type OutlineKey = (usize, u32);

/// Stroke outlines, in shards so threads drawing different paths do not wait for one another.
struct OutlineShards {
    shards: [Mutex<HashMap<OutlineKey, Arc<tiny_skia::Path>>>; OUTLINE_SHARDS],
    /// Per resolution scale: when it was last used and the bytes its outlines hold.
    scales: Mutex<HashMap<u32, ScaleUse>>,
    ticks: std::sync::atomic::AtomicU64,
    /// The scale used last, so the common draw (one scale, many hits) does not touch `scales`.
    last_scale: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct ScaleUse {
    used: u64,
    bytes: usize,
}

impl Default for OutlineShards {
    fn default() -> Self {
        OutlineShards {
            shards: Default::default(),
            scales: Mutex::default(),
            ticks: std::sync::atomic::AtomicU64::new(0),
            last_scale: std::sync::atomic::AtomicU64::new(u64::MAX),
        }
    }
}

const OUTLINE_SHARDS: usize = 16;

impl std::fmt::Debug for RenderCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RenderCache(..)")
    }
}

impl RenderCache {
    /// The most tiles kept; past it the least recently used are dropped, which is only slower.
    const MAX_TILES: usize = 256;

    /// A cache with its own byte budgets in place of the defaults.
    pub fn with_budgets(budgets: CacheBudgets) -> Self {
        RenderCache {
            budgets,
            ..RenderCache::default()
        }
    }

    /// The bytes held now: outlines, decoded pictures and pattern tiles, in that order.
    pub fn held_bytes(&self) -> (usize, usize, usize) {
        let outlines = self
            .outlines
            .scales
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|s| s.bytes)
            .sum();
        #[cfg(feature = "png-images")]
        let pngs = self.pngs.lock().unwrap_or_else(|e| e.into_inner()).bytes;
        #[cfg(not(feature = "png-images"))]
        let pngs = 0;
        let patterns = self.patterns.lock().unwrap_or_else(|e| e.into_inner()).bytes;
        (outlines, pngs, patterns)
    }

    /// Drops everything kept. The next draw rebuilds what it needs, so this only costs time.
    pub fn trim(&self) {
        self.clear_outlines();
        #[cfg(feature = "png-images")]
        {
            let mut pngs = self.pngs.lock().unwrap_or_else(|e| e.into_inner());
            pngs.map.clear();
            pngs.bytes = 0;
        }
        let mut patterns = self.patterns.lock().unwrap_or_else(|e| e.into_inner());
        patterns.map.clear();
        patterns.bytes = 0;
    }

    fn clear_outlines(&self) {
        for shard in &self.outlines.shards {
            shard.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        self.outlines
            .scales
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.outlines
            .last_scale
            .store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn pattern(&self, key: PatternKey) -> Option<Arc<PatternTile>> {
        let mut store = self.patterns.lock().unwrap_or_else(|e| e.into_inner());
        store.tick += 1;
        let tick = store.tick;
        let entry = store.map.get_mut(&key)?;
        entry.1 = tick;
        Some(entry.0.clone())
    }

    /// The outline of a stroked (and dashed) path made earlier at this resolution scale.
    pub(crate) fn outline(&self, key: OutlineKey) -> Option<Arc<tiny_skia::Path>> {
        let shard = &self.outlines.shards[outline_shard(key)];
        let found = shard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        if found.is_some() {
            self.touch_scale(key.1);
        }
        found
    }

    /// Marks a resolution scale as the most recently used.
    fn touch_scale(&self, scale: u32) {
        use std::sync::atomic::Ordering;
        if self.outlines.last_scale.load(Ordering::Relaxed) == u64::from(scale) {
            return;
        }
        let tick = self.outlines.ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let mut scales = self
            .outlines
            .scales
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = scales.get_mut(&scale) {
            entry.used = tick;
        }
        self.outlines
            .last_scale
            .store(u64::from(scale), Ordering::Relaxed);
    }

    /// The pixels of a PNG, decoded the first time and kept. `None` where it does not decode.
    #[cfg(feature = "png-images")]
    pub(crate) fn png(&self, data: &Arc<Vec<u8>>) -> Option<Arc<tiny_skia::Pixmap>> {
        let key = Arc::as_ptr(data) as usize;
        {
            let mut store = self.pngs.lock().unwrap_or_else(|e| e.into_inner());
            store.tick += 1;
            let tick = store.tick;
            if let Some(entry) = store.map.get_mut(&key) {
                entry.used = tick;
                return entry.pixmap.clone();
            }
        }

        // Decoded outside the lock: two threads may both decode a first sight, and one result wins.
        let pixmap = crate::image::decode_png(data);
        let size = pixmap.as_ref().map_or(0, |p| p.data().len()) + 64;
        let mut store = self.pngs.lock().unwrap_or_else(|e| e.into_inner());
        store.tick += 1;
        let used = store.tick;
        let entry = PngEntry {
            _source: data.clone(),
            pixmap: pixmap.clone(),
            size,
            used,
        };
        if let Some(old) = store.map.insert(key, entry) {
            store.bytes -= old.size;
        }
        store.bytes += size;
        // The picture just decoded always stays, even when it alone is over the budget.
        while store.bytes > self.budgets.pngs && store.map.len() > 1 {
            let oldest = store
                .map
                .iter()
                .filter(|(k, _)| **k != key)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k);
            match oldest.and_then(|k| store.map.remove(&k)) {
                Some(gone) => store.bytes -= gone.size,
                None => break,
            }
        }
        pixmap
    }

    /// Keeps an outline for the next draw of the same path.
    pub(crate) fn insert_outline(&self, key: OutlineKey, outline: Arc<tiny_skia::Path>) {
        use std::sync::atomic::Ordering;
        let size = outline.verbs().len() + outline.points().len() * 8 + 64;
        let shard = &self.outlines.shards[outline_shard(key)];
        shard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, outline);

        let tick = self.outlines.ticks.fetch_add(1, Ordering::Relaxed) + 1;
        let mut scales = self
            .outlines
            .scales
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = scales.entry(key.1).or_default();
        entry.used = tick;
        entry.bytes += size;
        self.outlines
            .last_scale
            .store(u64::from(key.1), Ordering::Relaxed);

        // Over the budget: drop the scales used longest ago one after another, the scale just used last of all.
        while scales.values().map(|s| s.bytes).sum::<usize>() > self.budgets.outlines {
            let oldest = scales
                .iter()
                .filter(|(scale, _)| **scale != key.1)
                .min_by_key(|(_, s)| s.used)
                .map(|(scale, _)| *scale);
            if let Some(scale) = oldest {
                scales.remove(&scale);
                for shard in &self.outlines.shards {
                    shard
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|k, _| k.1 != scale);
                }
            } else {
                scales.clear();
                for shard in &self.outlines.shards {
                    shard.lock().unwrap_or_else(|e| e.into_inner()).clear();
                }
                self.outlines.last_scale.store(u64::MAX, Ordering::Relaxed);
                break;
            }
        }
    }

    pub(crate) fn insert_pattern(&self, key: PatternKey, tile: Arc<PatternTile>) {
        let size = tile_bytes(&tile);
        let mut store = self.patterns.lock().unwrap_or_else(|e| e.into_inner());
        store.tick += 1;
        let tick = store.tick;
        if let Some((old, _)) = store.map.insert(key, (tile, tick)) {
            store.bytes -= tile_bytes(&old);
        }
        store.bytes += size;
        // The tile just built always stays, even when it alone is over the budget.
        while (store.map.len() > Self::MAX_TILES || store.bytes > self.budgets.patterns)
            && store.map.len() > 1
        {
            let oldest = store
                .map
                .iter()
                .filter(|(k, _)| **k != key)
                .min_by_key(|(_, e)| e.1)
                .map(|(k, _)| *k);
            match oldest.and_then(|k| store.map.remove(&k)) {
                Some((gone, _)) => store.bytes -= tile_bytes(&gone),
                None => break,
            }
        }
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
        // Exact IEEE-754 `f64` multiply-add-sqrt avoids platform `hypotf` differences (Windows/Linux/wasm)
        // while staying correctly rounded and matching glibc/macOS `f32::hypot` to the last bit.
        let hypot = |a: f32, b: f32| {
            if a.is_infinite() || b.is_infinite() {
                f32::INFINITY
            } else {
                let (a, b) = (f64::from(a), f64::from(b));
                (a * a + b * b).sqrt() as f32
            }
        };
        let sx = hypot(transform.sx, transform.ky);
        let sy = hypot(transform.kx, transform.sy);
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
    let needed_bbox = ctx.needed_bbox.to_rect().transform(inv_rest)?.round_out()?;
    // The content of a layer is never one of the prepared layers.
    let layer_ctx = Context {
        max_bbox,
        needed_bbox,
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

/// Recovers the canvas rectangle `(0, 0, w, h)` from a `max_filter_bbox(w, h)` rectangle.
fn canvas_from_max_bbox(max_bbox: tiny_skia::IntRect) -> Option<tiny_skia::IntRect> {
    let w = max_bbox.width() / 5;
    let h = max_bbox.height() / 5;
    if w.checked_mul(5) == Some(max_bbox.width())
        && h.checked_mul(5) == Some(max_bbox.height())
        && i32::try_from(w).ok().and_then(|v| v.checked_mul(-2)) == Some(max_bbox.left())
        && i32::try_from(h).ok().and_then(|v| v.checked_mul(-2)) == Some(max_bbox.top())
    {
        tiny_skia::IntRect::from_xywh(0, 0, w, h)
    } else {
        None
    }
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
    let needed_bbox = canvas_from_max_bbox(max_bbox).unwrap_or(max_bbox);
    let ctx = Context::new(max_bbox, needed_bbox, max_layer_pixels, cache);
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
    let bbox = group.layer_bounding_box()?.transform(transform)?;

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

    // Without filters, every pixel of the layer only affects the same pixel of the target,
    // so the parts that don't contribute to the final image can be skipped.
    if group.filters().is_empty() {
        ibbox = crate::geom::fit_to_rect(ibbox, ctx.needed_bbox)?;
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
    let child_ctx = Context {
        max_bbox: ctx.max_bbox.translate(-ibbox.x(), -ibbox.y())?,
        needed_bbox: tiny_skia::IntRect::from_xywh(0, 0, ibbox.width(), ibbox.height())?,
        ..*ctx
    };

    let mut layer = Layer::new(window, canvas)
        .log_none(|| log::warn!("Failed to allocate a group layer for: {:?}.", ibbox))?;

    render_nodes(group, &child_ctx, transform, &mut layer.as_mut()?);

    if !group.filters().is_empty() {
        for filter in group.filters() {
            crate::filter::apply(filter, &child_ctx, transform, &mut layer.pixmap);
        }
    }

    if let Some(clip_path) = group.clip_path() {
        crate::clip::apply(clip_path, transform, &mut layer);
    }

    if let Some(mask) = group.mask() {
        crate::mask::apply(mask, &child_ctx, transform, &mut layer.pixmap);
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

    fn outline_of(points: usize) -> std::sync::Arc<tiny_skia::Path> {
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(0.0, 0.0);
        for i in 0..points {
            pb.line_to(i as f32 + 1.0, 1.0);
        }
        std::sync::Arc::new(pb.finish().unwrap())
    }

    /// Past the budget the scale used longest ago goes first; the scale being drawn and the one before stay.
    #[test]
    fn outlines_are_evicted_by_scale() {
        let one = outline_of(100);
        let size = one.verbs().len() + one.points().len() * 8 + 64;
        // room for two scales of two outlines each
        let cache = super::RenderCache::with_budgets(super::CacheBudgets {
            outlines: size * 4,
            ..super::CacheBudgets::default()
        });
        for (path, scale) in [(1usize, 10u32), (2, 10), (3, 20), (4, 20)] {
            cache.insert_outline((path << 4, scale), outline_of(100));
        }
        assert_eq!(cache.held_bytes().0, size * 4);
        // scale 10 is used again, so scale 20 is now the older one
        assert!(cache.outline((1 << 4, 10)).is_some());
        assert!(cache.outline((2 << 4, 10)).is_some());
        cache.insert_outline((5 << 4, 30), outline_of(100));
        assert!(cache.outline((3 << 4, 20)).is_none());
        assert!(cache.outline((4 << 4, 20)).is_none());
        assert!(cache.outline((1 << 4, 10)).is_some());
        assert!(cache.outline((5 << 4, 30)).is_some());
        assert!(cache.held_bytes().0 <= size * 4);
        cache.trim();
        assert_eq!(cache.held_bytes(), (0, 0, 0));
        assert!(cache.outline((1 << 4, 10)).is_none());
    }

    /// Pattern tiles are bounded by bytes, and the least recently used goes first.
    #[test]
    fn pattern_tiles_are_bounded_by_bytes() {
        let tile = || {
            std::sync::Arc::new(super::PatternTile {
                pixmap: tiny_skia::Pixmap::new(16, 16).unwrap(),
                transform: tiny_skia::Transform::identity(),
            })
        };
        let each = 16 * 16 * 4 + 64;
        let cache = super::RenderCache::with_budgets(super::CacheBudgets {
            patterns: each * 2,
            ..super::CacheBudgets::default()
        });
        let key = |n: usize| (n, 1u32, 1u32, [0, 0, 1, 1]);
        cache.insert_pattern(key(1), tile());
        cache.insert_pattern(key(2), tile());
        assert!(cache.pattern(key(1)).is_some());
        cache.insert_pattern(key(3), tile());
        assert!(cache.pattern(key(2)).is_none());
        assert!(cache.pattern(key(1)).is_some());
        assert!(cache.pattern(key(3)).is_some());
        assert_eq!(cache.held_bytes().2, each * 2);

        // a tile over the whole budget is still kept, alone
        let tiny = super::RenderCache::with_budgets(super::CacheBudgets {
            patterns: 1,
            ..super::CacheBudgets::default()
        });
        tiny.insert_pattern(key(1), tile());
        tiny.insert_pattern(key(2), tile());
        assert!(tiny.pattern(key(1)).is_none());
        assert!(tiny.pattern(key(2)).is_some());
    }

    /// A layer over the limit is skipped, one under it is drawn.
    #[test]
    fn layer_limit_skips_the_element() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" opacity="0.5"/></svg>"#;
        let tree =
            usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .unwrap();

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
            let resolvers = usvg::Resolvers {
                image_href: usvg::ImageHrefResolver {
                    resolve_string: Box::new(move |_, _, _| Some(kind.clone())),
                    ..usvg::ImageHrefResolver::default()
                },
                ..usvg::Resolvers::default()
            };
            let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers).unwrap();
            let mut pixmap = tiny_skia::Pixmap::new(30, 20).unwrap();
            crate::render(
                &tree,
                tiny_skia::Transform::identity(),
                &mut pixmap.as_mut(),
            );
            pixmap
        };

        let a = render(usvg::ImageKind::PNG(png));
        let b = render(usvg::ImageKind::Decoded(decoded));
        assert_eq!(a.data(), b.data());
        assert!(a.data().iter().any(|&v| v != 0));
    }

    /// Prepared layers composited across windowed bands produce the exact same bytes as a whole-canvas render.
    #[test]
    fn prepared_layers_and_bands_match_whole_render() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="60">
            <defs>
                <filter id="blur"><feGaussianBlur stdDeviation="2"/></filter>
                <mask id="m"><rect x="5" y="5" width="50" height="50" fill="white" fill-opacity="0.7"/></mask>
                <clipPath id="c"><circle cx="30" cy="30" r="24"/></clipPath>
            </defs>
            <g filter="url(#blur)"><rect x="10" y="10" width="40" height="40" fill="crimson"/></g>
            <g mask="url(#m)" opacity="0.8"><circle cx="30" cy="30" r="22" fill="royalblue"/></g>
            <g clip-path="url(#c)" opacity="0.6"><rect x="0" y="0" width="60" height="60" fill="gold"/></g>
        </svg>"##;
        let opts = usvg::Options {
            modern_units: true,
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_str(svg, &opts, &usvg::Resolvers::default()).unwrap();

        let mut whole = tiny_skia::Pixmap::new(60, 60).unwrap();
        crate::render(&tree, tiny_skia::Transform::identity(), &mut whole.as_mut());

        let cache = crate::RenderCache::default();
        let max_bbox = crate::max_filter_bbox(60, 60);
        let mut prepared = crate::PreparedLayers::new();
        for node in tree.root().children() {
            if let usvg::Node::Group(g) = node {
                if !g.filters().is_empty() || g.mask().is_some() {
                    let layer = crate::prepare_layer(
                        g,
                        tiny_skia::Transform::identity(),
                        max_bbox,
                        u64::MAX,
                        &cache,
                    );
                    prepared.insert(g, layer);
                }
            }
        }
        assert!(!prepared.is_empty());

        let mut banded = vec![0u8; 60 * 60 * 4];
        for band_y in (0..60u32).step_by(15) {
            let window = tiny_skia::IntRect::from_xywh(0, band_y as i32, 60, 15).unwrap();
            let offset = band_y as usize * 60 * 4;
            let slice = &mut banded[offset..offset + 15 * 60 * 4];
            let mut pixmap =
                tiny_skia::PixmapMut::from_bytes_window(slice, window, 60, 60).unwrap();
            for node in tree.root().children() {
                crate::render_node_in_place_with(
                    node,
                    tiny_skia::Transform::identity(),
                    max_bbox,
                    &mut pixmap,
                    u64::MAX,
                    &cache,
                    Some(&prepared),
                );
            }
        }
        assert_eq!(whole.data(), banded.as_slice());
    }

    // Derived from https://github.com/servo/servo/issues/42258.
    #[test]
    fn filter_bbox_outside_int_rect() {
        let svg = r#"<svg filter="url(#f)"><filter id="f" x="2em"><feFlood/></filter><path d="M0 0H1e8V1"/></svg>"#;
        let tree =
            usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
                .unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(1, 1).unwrap();

        // Just make sure we don't panic.
        crate::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixmap.as_mut(),
        );
    }
}
