# voronoi

[![CI](https://github.com/AleBeda/voronoi/actions/workflows/ci.yml/badge.svg)](https://github.com/AleBeda/voronoi/actions/workflows/ci.yml)

A macOS app that generates Voronoi tessellation images: mosaics of cells, each
covering the area closest to one random point. Use it from a window or from the
command line. Both do the same things, and the window always shows the command
that reproduces its current image.

- Saves SVG, PNG, JPG and animated GIF
- Seamless tiles that repeat horizontally, vertically or both
- Built-in and custom palettes, gradients, rounded cells and even spacing
- Points that you can move, add and delete with the mouse
- Sweeps that turn one command into many variations or an animation
- Repeatable: the same settings and seed always give the same image

| | |
| --- | --- |
| ![stained-glass](docs/stained-glass.png) | ![dusk](docs/dusk.png) |
| ![pebbles](docs/pebbles.png) | ![honeycomb](docs/honeycomb.png) |

![Cells becoming more even](docs/morph.gif)

<details>
<summary>Commands for these images</summary>

```sh
voronoi --density 500 --palette-name stained-glass --border-width 4 --width 600 --height 400 -o stained-glass.png
voronoi --density 3000 --palette-name desert-dusk --color-by left-right --border-width 1 --width 600 --height 400 -o dusk.png
voronoi --density 700 --palette-name terrazzo --border-width 5 --corner-radius 10 --wrap torus --width 600 --height 400 -o pebbles.png
voronoi --density 1500 --palette-name mediterranean --color-by size --evenness 8 --width 600 --height 400 -o honeycomb.png
voronoi --density 500 --palette-name coral-reef --sweep evenness=0:4:0.1 --frame-time 0.08 --width 480 --height 320 -o morph.gif
```

</details>

## Contents

- [Install](#install)
- [Quick start](#quick-start)
- [Using the window](#using-the-window)
- [Using the command line](#using-the-command-line)
- [Settings in detail](#settings-in-detail)
- [Sweeps and animations](#sweeps-and-animations)
- [Repeating an image](#repeating-an-image)
- [Limits and speed](#limits-and-speed)
- [Troubleshooting](#troubleshooting)
- [Development](#development)

## Install

### Download

The download works on both Apple silicon and Intel Macs. In a terminal, run:

```sh
curl -fLO https://github.com/AleBeda/voronoi/releases/latest/download/voronoi-macos-universal.tar.gz
tar -xzf voronoi-macos-universal.tar.gz
./voronoi-macos-universal/voronoi
```

To run it as `voronoi` from any folder, move it to a folder in your `PATH`:

```sh
sudo mkdir -p /usr/local/bin
sudo mv voronoi-macos-universal/voronoi /usr/local/bin/
```

The app is not notarized by Apple, so macOS blocks it if you download it with a
browser. If you trust it, allow it with this command, or use `curl` as above:

```sh
xattr -d com.apple.quarantine voronoi-macos-universal/voronoi
```

All versions are on the [releases page](https://github.com/AleBeda/voronoi/releases).

### Build from source

You need a current stable version of [Rust](https://rustup.rs).

```sh
git clone https://github.com/AleBeda/voronoi.git
cd voronoi
cargo install --path . --locked
```

This installs the `voronoi` command in `~/.cargo/bin`. To update, run `git pull`
and then the last command again. To uninstall, run `cargo uninstall voronoi`.

## Quick start

Open the window:

```sh
voronoi
```

Or create an image directly, here a seamless tile saved in two formats:

```sh
voronoi --wrap torus --palette-name coral-reef --seed 42 -o tile.png -o tile.svg
```

`voronoi` without any options opens the window. With any option, it runs in the
terminal, prints the name of each file it saves, and exits.

## Using the window

![The voronoi window](docs/ui.png)

**Controls (left).** Every change updates the preview and the command. Drag a
number sideways to change it, or click it to type a value. **Random** picks a new
seed. **Undo** and **Redo** (Cmd+Z and Shift+Cmd+Z) cover all settings. While you
type in a text field, these keys undo the typing instead.

**Preview (right).** Large images are previewed at a reduced size but saved at
full size. When a sweep is on, use **Play** or the slider to step through it.

Edit the points directly in the preview:

| Action | Mouse or key |
| --- | --- |
| Move a point | Drag anywhere inside its cell |
| Add a point | Shift+click |
| Delete the closest point | Option+click |
| Show or hide the points | P |

The points also show while you drag. They are only a guide and never appear in
saved images. **Reset points** removes all of these edits. If P types a letter
instead, click the preview first.

**Saving.** Enter one or more file names under **Output**. The ending of each
name sets its format. **…** opens a file dialog. Names without a folder are saved
in the folder where you started the app; hover over **Save** to see which one it
is.

**Command (bottom).** This is the exact terminal command for the current
settings:

- **Copy** it to run it in a terminal, or keep it in a text file as a preset.
- **Edit** it, or paste another command, to update the controls. If the command
  is invalid, a message says why, and the last valid settings stay in use.

It understands the usual terminal keys:

| Action | Keys |
| --- | --- |
| Move by word | Option+← and Option+→ |
| Go to the start or end | Ctrl+A and Ctrl+E, Cmd+← and Cmd+→, Home and End |
| Delete the previous word | Ctrl+W or Option+Delete |
| Delete to the start or end | Ctrl+U and Ctrl+K |
| Delete the next character | Ctrl+D |

## Using the command line

| Option | Meaning | Default |
| --- | --- | --- |
| `--density` | Points per megapixel | 100 |
| `--width`, `--height` | Canvas size in pixels | 1200, 800 |
| `--wrap` | Edges that join: `none`, `vertical`, `horizontal`, `torus` | `none` |
| `--seed` | Random seed, a whole number | 1 |
| `--evenness` | Cell spacing, from 0 (random) to 10 (honeycomb-like) | 0 |
| `--move-points` | Points moved by hand, as `N:X:Y` | |
| `--add-points` | Extra points, as `X:Y` | |
| `--delete-points` | Numbers of the points to leave out | |
| `--palette` | Comma-separated colors | those of `desert-lagoon` |
| `--palette-name` | Built-in palette | |
| `--palette-file` | TOML file with colors | |
| `--color-by` | `random`, `left-right`, `top-bottom`, `size` | `random` |
| `--border-width` | Border width in pixels; 0 for no borders | 2 |
| `--border-color` | Border color | `#1d1d1d` |
| `--corner-radius` | Corner radius in pixels, for rounded cells | 0 |
| `--sweep` | Range of values to go through; repeatable | |
| `--frame-time` | Seconds per image in a GIF | 0.5 |
| `-o`, `--output` | File to save; repeatable | `voronoi.png` |

`voronoi --help` shows this list in the terminal, and `voronoi --version` the
version.

Existing files are overwritten without asking. Folders must already exist.

## Settings in detail

### Density and size

Density is relative to the area, so a larger canvas gets more cells of the same
size. The default of 100 points per megapixel gives 96 cells at 1200 × 800.

### Wraparound

| Value | Edges that join | The image repeats |
| --- | --- | --- |
| `none` | None | Not seamlessly |
| `vertical` | Left and right, like an upright cylinder | Horizontally |
| `horizontal` | Top and bottom, like a lying cylinder | Vertically |
| `torus` | Both pairs | In every direction |

### Palettes

Set the colors in one of three ways:

- **List:** `--palette '#264653,#2a9d8f,#e9c46a'`. Colors are `#rrggbb` or
  `#rgb`. Keep the quotes, because `#` can be special in a shell.
- **Built-in:** `--palette-name terrazzo`
- **File:** `--palette-file my-colors.toml`, with this content:

  ```toml
  colors = ["#264653", "#2a9d8f", "#e9c46a"]
  ```

The built-in palettes, which are also in the `palettes` folder as files:

| | |
| --- | --- |
| ![autumn-forest](docs/palettes/autumn-forest.png)<br>`autumn-forest` | ![coral-reef](docs/palettes/coral-reef.png)<br>`coral-reef` |
| ![desert-dusk](docs/palettes/desert-dusk.png)<br>`desert-dusk` | ![desert-lagoon](docs/palettes/desert-lagoon.png)<br>`desert-lagoon` |
| ![mediterranean](docs/palettes/mediterranean.png)<br>`mediterranean` | ![moonlit-ink](docs/palettes/moonlit-ink.png)<br>`moonlit-ink` |
| ![neon-arcade](docs/palettes/neon-arcade.png)<br>`neon-arcade` | ![nordic-winter](docs/palettes/nordic-winter.png)<br>`nordic-winter` |
| ![spring-meadow](docs/palettes/spring-meadow.png)<br>`spring-meadow` | ![stained-glass](docs/palettes/stained-glass.png)<br>`stained-glass` |
| ![terrazzo](docs/palettes/terrazzo.png)<br>`terrazzo` |  |

`desert-lagoon` has the default colors. The palettes ending in `-dozen` have 12
colors instead of 6:

| | |
| --- | --- |
| ![candy-dozen](docs/palettes/candy-dozen.png)<br>`candy-dozen` | ![garden-dozen](docs/palettes/garden-dozen.png)<br>`garden-dozen` |
| ![mineral-dozen](docs/palettes/mineral-dozen.png)<br>`mineral-dozen` | ![ocean-dozen](docs/palettes/ocean-dozen.png)<br>`ocean-dozen` |
| ![rainbow-dozen](docs/palettes/rainbow-dozen.png)<br>`rainbow-dozen` | ![spice-dozen](docs/palettes/spice-dozen.png)<br>`spice-dozen` |

In the window, choose a palette from the list or click **Load TOML file…**.
**Edit colors here** copies the current colors so that you can change them. It
leaves the file as it is.

### Color modes

- `random` gives neighboring cells different colors wherever the palette allows.
  Four colors are normally enough; very small `torus` images can need more.
- `left-right` and `top-bottom` blend through the palette across the canvas.
  Where those edges join, the gradient returns to the first color to stay
  seamless.
- `size` blends through the palette from the smallest to the largest cell.

### Evenness

At 0, the points are purely random, which gives cells of very different sizes.
Higher values move them apart, up to nearly regular cells at 10. Fractions such
as 1.5 work too.

### Edited points

The window writes these options for you when you edit points, but you can also
type them. This moves point 12, adds two points and deletes points 3 and 17:

```sh
voronoi --move-points 12:340:210 --add-points 600:400,650.5:420 --delete-points 3,17 -o edited.png
```

Positions are in pixels from the top left corner. Random points are numbered from
0. Edits apply after evenness, so an edited point stays exactly where you put it.
Only cells near an edit can change color in the `random` color mode.

Edits stay when you change other settings. With a different seed, size or density,
the same numbers belong to different points, so you may want to use
**Reset points**. Edits that do not fit, such as a position outside the canvas,
have no effect, and an image always keeps at least one point.

### Borders and rounded cells

A corner radius turns the cells into pebbles. The border color fills the space
between them, and the border width sets how far apart they are:

```sh
voronoi --density 300 --border-width 8 --corner-radius 15 --evenness 2 -o pebbles.png
```

Cells too small for the radius get a smaller one.

## Sweeps and animations

A sweep creates one image for each value in a range, written as
`NAME=MIN:MAX:STEP`. You can sweep `density`, `width`, `height`, `seed` and
`evenness`. The sweep replaces the fixed value of that setting.

Several sweeps create every combination. This saves 4 × 3 = 12 images, with
names such as `out_density-50_seed-1.png`:

```sh
voronoi --sweep density=50:200:50 --sweep seed=1:3:1 -o out.png
```

To get an animation, save to a `.gif` file. It contains all images of the sweep
and loops forever. Evenness suits this best, because it changes smoothly:

```sh
voronoi --width 600 --height 400 --density 400 --sweep evenness=0:4:0.05 --frame-time 0.05 -o morph.gif
```

All images in a GIF have the same size, so it cannot include a width or height
sweep. A GIF has at most 256 colors per image; the most common ones stay exact.

## Repeating an image

An image depends only on its settings, including the seed. Keep the command, and
you can create the same image again, at any time and on any number of CPU cores.
Another version of the app may draw the same command differently.

Changing the palette or the borders never moves the cells.

## Limits and speed

| Setting | Limit |
| --- | --- |
| Width and height | 16,384 pixels each |
| Points per image | 5,000,000 |
| Points that the window can show | 20,000 |
| Border width and corner radius | 1,000 pixels |
| Frame time | 0.02 to 60 seconds |

Work is spread over all CPU cores. To use fewer, for example four:

```sh
RAYON_NUM_THREADS=4 voronoi --sweep seed=1:20:1 -o out.png
```

High evenness takes longer, because it repeats the calculation up to 50 times.

## Troubleshooting

- **`command not found: voronoi`:** if you built it from source, add
  `~/.cargo/bin` to your `PATH`, or open a new terminal window after installing
  Rust. If you downloaded it, move it to a folder in your `PATH`.
- **Neighboring cells have the same color:** add colors to the palette. Three or
  fewer are usually not enough.
- **Borders disappear between dark cells:** choose a lighter border color.
- **`cannot write …`:** check that the folder exists and that you may write to
  it.

## Development

```sh
cargo run --release              # open the window
cargo test                       # run the tests
cargo clippy --all-targets       # check the code
```

To make a release, set the version in `Cargo.toml`, then push a tag with the same
version, such as `v0.1.0`. GitHub builds the app and creates a draft release.

| File | Content |
| --- | --- |
| `src/config.rs` | Settings, their limits, and the command parser that the CLI and window share |
| `src/voronoi.rs` | Points, cells and colors |
| `src/render.rs` | SVG, raster images and saving |
| `src/ui.rs` | The window |

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

The download also contains open-source components by other authors. Their
licenses are in its `licenses` folder.
