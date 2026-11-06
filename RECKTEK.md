# The ReckTEK fork of resvg

Branch `recktek/0.49.0`, over upstream `66ee0dc`. [Tessera](https://github.com/ReckTEK/tessera) draws SVG through it, and the patches stay here. `tiny-skia` comes from `ReckTEK/tiny-skia`, as a sibling folder.

## Rules

- Upstream's own suite stays at 1,757 of 1,757, with its references unchanged.
- Everything new in `usvg` is behind `Options::modern_units`, which is off by default and which Tessera sets. It is one switch for all SVG 2 and modern CSS work, so a default `usvg` behaves as upstream's.
- Drawing patches change no pixel: they cull, or they reuse work.

## Drawing (`resvg`)

| Patch | What it does |
|---|---|
| `bounds.rs`, `device_bounds` | Conservative device bounds of any node, with stroke, filter and a pad of 4 pixels, and a tested guarantee that no drawn pixel falls outside them |
| Culling in `render_node` | A node off the canvas costs one bounds test |
| Layers as windows | A big group straddling the view only draws what shows |
| `prepare_layer`, `PreparedLayers` | A filter or mask layer drawn ahead of time, so a host can prepare them in parallel and composite them in order |
| `RenderCache` | Pattern tiles, stroke outlines and PNG glyphs reused across paths, bands and draws |
| `ImageKind::Decoded` (with `usvg`) | Images decoded once by the host at open, in any format the host reads |
| `png-images` feature | Colour bitmap fonts (CBDT and sbix) |
| Filter limits | Turbulence octaves capped at 24 and blur deviation at 65536, wrapping lattice arithmetic, and morphology as a row pass and a column pass (the same bytes at a radius per pixel instead of a radius squared) |

## Parsing (`usvg`, `modern_units` on)

- `parser/css/`, grown from `simplecss`: modern selectors, `@media`, `@supports`, `@layer`, `var()`, `!important`, `calc()` and its relatives, and modern units.
- Modern colour syntax and colour spaces, `color-mix()` and `light-dark()`.
- CSS transforms with units, `transform-box`, `transform-origin`, `vector-effect: non-scaling-stroke`, `pathLength`, `refX` and `refY` on `symbol`, and `d` as a CSS property.
- `font-feature-settings`, `font-variant-*`, `text-transform`, `white-space`, `textPath`'s `side` and `path`, and `font-stretch` as a percentage.
- Percent alpha in comma colours, geometry properties from CSS, `clip-path` basic shapes (`parser/basic_shape.rs`), `transform` on `symbol`, and real font metrics for `ex`, `ch`, `lh` and `rlh`.
- What browsers do in filters: the specification's three box blurs at every deviation (`filter/spec_blur.rs` in `resvg`), no `href` on `filter`, the union of the inputs as a primitive's default subregion, a missing filter reference drawing unfiltered, clamped lighting exponents, turbulence sampled at i + 1, and more. Each is in `crates/tessera-svg/tests/compat.rs` in Tessera.
- Limits at any setting: `Options::max_nodes` and `max_depth` end the conversion before it allocates (`crates/usvg/tests/limits.rs`).

## The same bytes on every target

Every `sin`, `cos`, `atan2`, `pow`, `hypot` and the like in this fork's own code goes through `libm`, and `parser/portable.rs` parses `transform` lists, because platform maths libraries differ in the last bit. `tiny-skia` does the same. Tessera's `golden-corpus.txt` holds every upstream document to the same checksum on Windows, Linux and wasm.

`docs/foundation-notes.md` in Tessera has the measurements and the list of what is not done.
