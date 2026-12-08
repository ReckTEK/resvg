# The ReckTEK fork of resvg

Branch `recktek/0.51.0`, over upstream `v0.51.0` (`b923c756`). [Tessera](https://github.com/ReckTEK/tessera) draws SVG through it, and the patches stay here. `tiny-skia` comes from `ReckTEK/tiny-skia` (`recktek/0.12.0`), as a sibling folder.

## Rules

- Upstream's own suite stays at 1,829 of 1,829, with its references unchanged.
- Everything new in `usvg` is behind `Options::modern_units`, which is off by default and which Tessera sets. It is one switch for all SVG 2 and modern CSS work, so a default `usvg` behaves as upstream's.
- Drawing patches change no pixel: they cull, or they reuse work.

## Drawing (`resvg`)

| Patch | What it does |
|---|---|
| `bounds.rs`, `device_bounds` | Conservative device bounds of any node, with stroke, filter and a pad of 4 pixels, and a tested guarantee that no drawn pixel falls outside them |
| Culling in `render_node` | A node off the canvas costs one bounds test |
| Layers as windows | A big group straddling the view only draws what shows, via `tiny-skia::PixmapMut::from_bytes_window` |
| `prepare_layer`, `PreparedLayers` | A filter or mask layer drawn ahead of time, so a host can prepare them in parallel and composite them in order |
| `RenderCache`, `CacheBudgets` | Pattern tiles, stroke outlines and PNG glyphs reused across paths, bands and draws under byte budgets |
| `ImageKind::Decoded` (with `usvg`) | Images decoded once by the host at open, in any format the host reads |
| `png-images` feature | Colour bitmap fonts (CBDT and sbix) without pulling in the full `raster-images` stack |
| Portable modern filters (`filter/`) | When `Options::modern_units` is off, delegates to upstream `filtra` (passing the render cache and layer limit into `feImage`). When `Options::modern_units` is on, executes the portable `libm`-only browser filter engine: the specification's three box blurs (`filter/spec_blur.rs`), turbulence sampled at `i + 1` with octaves capped at 24 and wrapping lattice arithmetic, separable row/column morphology, kernel-sum `feConvolveMatrix` `divisor="0"`, and `libm` colour/transfer/lighting maths |

## Parsing (`usvg`, `modern_units` on)

- `parser/css/`, grown from `simplecss`: modern selectors, `@media`, `@supports`, `@layer`, `var()`, `!important`, `calc()` and its relatives, and modern units.
- Modern colour syntax and colour spaces, `color-mix()` and `light-dark()`.
- CSS transforms with units, `transform-box`, `transform-origin`, `vector-effect: non-scaling-stroke`, `refX` and `refY` on `symbol`, and `d` as a CSS property (upstream `v0.51.0` adopted `pathLength`, `textPath`'s `path`, `color-interpolation="linearRGB"` on masks and gradients, `Options::max_depth`, and `FontResolver`).
- `font-feature-settings`, `font-variant-*`, `text-transform`, `white-space`, `textPath`'s `side`, and `font-stretch` as a percentage.
- Percent alpha in comma colours, geometry properties from CSS, `clip-path` basic shapes (`parser/basic_shape.rs`), `transform` on `symbol`, and real font metrics for `ex`, `ch`, `lh` and `rlh` (via `FontResolver`).
- Browser filter parsing under `modern_units`: no `href` on `filter`, a missing filter reference drawing unfiltered, clamped lighting exponents, zero spot-light cone angle meaning no cone, `objectBoundingBox` light placement, and `divisor="0"` meaning kernel sum.
- `Tree::release_fonts`: drops the tree's retained font map after text has been flattened to paths.
- Limits at any setting: `Options::max_nodes` (and upstream's `Options::max_depth`) stop conversion before allocating (`crates/usvg/tests/limits.rs`).

## The same bytes on every target

Every `sin`, `cos`, `atan2`, `pow` and the like in this fork's own code (including `linear_rgb_stops` on gradients and all modern filter primitives) goes through `libm`, layer scale `hypot` uses IEEE-754 `f64` multiply-add-sqrt, and `parser/portable.rs` parses `transform` lists with `libm`, because platform maths libraries differ in the last bit. `tiny-skia` does the same. Tessera's `golden-corpus.txt` holds every upstream document to the same checksum on Windows, Linux and wasm.

`docs/foundation-notes.md` in Tessera has the measurements and the list of what is not done.
