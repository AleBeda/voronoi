# voronoi

Generates Voronoi tessellation images on macOS, from the command line or a UI.
The same seed and parameters always give the same image.

## Install

With [Rust](https://rustup.rs) installed, run this in the project folder:

```sh
cargo install --path . --locked
```

## UI

Run `voronoi` without arguments. The command pane at the bottom always shows
the terminal command for the current settings. Copy it to reproduce the images
in a terminal, or edit it to update the controls. Undo and Redo (Cmd+Z and
Shift+Cmd+Z) cover all settings.

## Command line

```sh
voronoi --density 150 --width 1200 --height 800 --wrap torus --seed 42 \
  --palette '#264653,#2a9d8f,#e9c46a,#e76f51' -o tiles.png -o tiles.svg
```

| Option | Meaning | Default |
| --- | --- | --- |
| `--density` | Points per megapixel | 100 |
| `--width`, `--height` | Canvas size in pixels, up to 16384 | 1200, 800 |
| `--wrap` | Edges that join seamlessly (see below) | `none` |
| `--seed` | Random seed | 1 |
| `--evenness` | 0 for random cells, up to 10 for a honeycomb look | 0 |
| `--palette` | Comma-separated colors | 6 colors |
| `--palette-name` | Built-in palette, instead of `--palette` | |
| `--palette-file` | TOML file with colors, instead of `--palette` | |
| `--color-by` | `random`, `left-right`, `top-bottom` or `size` | `random` |
| `--border-width`, `--border-color` | Cell borders; width 0 for none | 2, `#1d1d1d` |
| `--corner-radius` | Rounds the cells; the border fills the gaps | 0 |
| `--sweep` | Make many variations (see below) | |
| `--frame-time` | Seconds per image in a GIF | 0.5 |
| `-o`, `--output` | `.svg`, `.png`, `.jpg` or `.gif` file; repeatable | `voronoi.png` |

Existing output files are overwritten.

**Wraparound:** `vertical` is an upright cylinder, where the left and right edges
join. `horizontal` is a lying cylinder, where the top and bottom edges join.
`torus` joins both pairs, so the image tiles in every direction.

**Colors:** by default, neighboring cells get different colors where the palette allows. Four
colors are normally enough; small torus images can need more.
`--color-by` blends through the palette instead, across the canvas or from the
smallest to the largest cell. Along wrapped edges, the gradient loops back to the
first color to stay seamless.

**Palette file:**

```toml
colors = ["#264653", "#2a9d8f", "#e9c46a"]
```

**Built-in palettes:** `autumn-forest`, `coral-reef`, `desert-dusk`,
`mediterranean`, `moonlit-ink`, `neon-arcade`, `nordic-winter`, `spring-meadow`,
`stained-glass` and `terrazzo`. Their files are in the `palettes` folder.

**Sweeps:** `--sweep NAME=MIN:MAX:STEP` varies `density`, `width`, `height`,
`seed` or `evenness`. Several sweeps produce every combination. This writes 16 images, named
like `out_density-50_seed-1.png`:

```sh
voronoi --sweep density=50:200:50 --sweep seed=1:4:1 -o out.png
```

**Animations:** a `.gif` output shows all images of a sweep in one looping file.
Evenness changes smoothly, so it suits this best:

```sh
voronoi --sweep evenness=0:4:0.05 --frame-time 0.05 -o morph.gif
```

Work is spread over all CPU cores. Set `RAYON_NUM_THREADS` to use fewer.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
