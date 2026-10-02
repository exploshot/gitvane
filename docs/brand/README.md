# GitVane identity — selected concept B

The selected direction is one open circular Git node, a continuous descending teal
stroke, a rounded V base, and an ascending violet stroke that ends in an arrow.
The reference was the right-hand B concept selected on 2026-09-12. The artwork here
is newly authored vector geometry, not a crop or trace of the raster concept board.
There is no second node, third arm, internal spur, gradient, shadow or raster layer.

`assets/gitvane-mark.svg` is the editable 256 × 256 master. Filled paths keep stroke
weight and the arrow stable across renderers. The node counter is transparent.
All logo and lockup backgrounds are transparent; the app icon has a dark rounded
tile with transparent exterior corners. Product files and installed icons have
not been replaced. Root review and integration are separate from these assets.

## Palette and typography

| Role | Color |
| --- | --- |
| Teal / source node and descending stroke | `#20BDBB` |
| Violet / rising arrow | `#8052FF` |
| Dark monochrome and light-background wordmark | `#19212D` |
| Light monochrome and dark-background wordmark | `#FFFFFF` |
| App-icon tile | `#111821` |

Wordmarks use the repository's existing IBM Plex Sans Bold (700), from
`src/assets/fonts/ibm-plex-sans-latin-700-normal.woff2`. The accompanying license is
`src/assets/fonts/ibm-plex-sans-OFL.txt`. The exported SVGs contain outlined letter
paths and need no font installation, network request or embedded font. Regenerate
wordmark text or spacing in `render.cjs`; individual letter paths remain editable
in a vector editor. No external fonts were downloaded.

## Variants

| File under `assets/` | Use |
| --- | --- |
| `gitvane-mark.svg` | Primary two-color mark |
| `gitvane-mark-dark.svg` | One-color mark on light surfaces |
| `gitvane-mark-light.svg` | One-color mark on dark surfaces |
| `gitvane-lockup-on-light.svg` | Two-color mark and dark wordmark |
| `gitvane-lockup-on-dark.svg` | Two-color mark and white wordmark |
| `gitvane-lockup-mono-dark.svg` | Entire lockup in dark ink |
| `gitvane-lockup-mono-light.svg` | Entire lockup in white |
| `gitvane-app-icon.svg` | Dark rounded app tile with primary mark |

Use the supplied square viewBox intact. Its margin is the minimum clear space;
keep other content outside that square. Do not stretch the mark or detach the
arrow. Use the mark alone at small sizes. The 24 px and 32 px exports retain the
open node and continuous V silhouette; 16 px is supplied for constrained icon
formats, with less room for the counter. Lockups are intended for larger placements
and should not be reduced to a 24 px total height.

## Exports and review

`exports/` contains transparent mark PNGs at 16, 24, 32, 48, 64, 128, 256, 512 and
1024 px; the app-icon PNG at 1024 px; a six-resolution ICO (16–256 px); and a macOS
ICNS generated from a ten-file 1×/2× iconset (16–1024 px). ICO is supplied as a
portable interchange format; it does not imply a Windows release commitment.

Open `contact-sheet.png` or `contact-sheet.svg` for the light/dark review. The
24/32/48 px specimens in that sheet are the actual exported PNGs at native pixel
size, not larger vector proxies. Only the contact sheet embeds these derived PNGs;
all eight production SVGs consist entirely of vector paths and the app tile.

`validation.json` records dimensions, channel counts and real alpha populations.
At 24 px there are 412 fully transparent and 61 fully opaque pixels; at 32 px,
757 transparent and 133 opaque pixels. Remaining pixels carry edge antialiasing.
The 1024 px app export has alpha 0 at its outer corner and alpha 255 in its tile.
The contact sheet was visually inspected on both backgrounds after rendering.
`small-size-validation.json` records one connected silhouette at both 24 and
32 px (alpha threshold 64/255). The node-center pixel is alpha 1/255 at 24 px
and 0/255 at 32 px, preserving the open counter. ICO frame count and ICNS
container header/length were also checked.

## Reproduce

`render.cjs` authors the SVG variants, outlines the bundled font with
`@napi-rs/canvas`, rasterizes the new SVGs with `sharp`, packages ICO PNG frames,
and uses macOS `iconutil` for ICNS. It needs those two existing Node packages and
macOS for the complete export set. It installs nothing and runs no product build.
The geometry and palette constants at its top are the regeneration source;
regeneration replaces the derived files, so preserve deliberate direct SVG edits
there first.

Run from the repository root using an existing runtime that has both packages:

```sh
node docs/brand/render.cjs
```

In the Codex desktop runtime used to prepare these assets:

```sh
NODE_PATH=/Users/dev/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/node_modules \
  /Users/dev/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/bin/node \
  docs/brand/render.cjs
```

No build, test, Make, Dagger, cargo or pnpm command was run. Product integration
and its gate remain deferred to the orchestrator.
