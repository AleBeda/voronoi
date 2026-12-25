//! SVG output, and raster output drawn from that same SVG.

use crate::config::{Color, ColorBy, Config, Format};
use crate::voronoi::{self, Pebble, Piece};
use delaunator::Point;
use rayon::prelude::*;
use resvg::{tiny_skia, usvg};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Raster images are drawn in parallel bands of this many rows. It is fixed so
/// that the result never depends on the number of threads.
const BAND_ROWS: u32 = 64;
/// Extra rows drawn around each band and then dropped, because thin lines are
/// drawn differently where they get cut off.
const BAND_OVERLAP: u32 = 4;
/// Limits memory use when sweeping large images in parallel.
const MAX_PARALLEL_PIXELS: u64 = 512_000_000;

/// An SVG element or path fragment, and the rows it can touch.
struct Fragment {
    top: f64,
    bottom: f64,
    text: String,
}

pub struct Image {
    width: u32,
    height: u32,
    background: Color,
    /// Whether the background shows between rounded cells.
    rounded: bool,
    border_width: f64,
    border_color: Color,
    cells: Vec<Fragment>,
    borders: Vec<Fragment>,
    /// The points before any edits by hand.
    pub unedited_points: Vec<Point>,
}

pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Image {
    pub fn new(config: &Config, colors: &[Color]) -> Image {
        // Repeated colors would let neighbors look the same, but gradients can
        // use them on purpose.
        let mut palette: Vec<Color> = Vec::new();
        for color in colors {
            if config.color_by != ColorBy::Random || !palette.contains(color) {
                palette.push(*color);
            }
        }
        let diagram = voronoi::generate(config, palette.len());
        let color = |cell: usize| blend(&palette, diagram.colors[cell]);
        let rounded = config.corner_radius > 0.0;
        let cells = if rounded {
            let draw = |pebble: &Pebble| {
                let (color, path) = (color(pebble.cell), path(&pebble.polygon));
                let width = 2.0 * pebble.radius;
                let text = format!(
                    "<path fill=\"{color}\" stroke=\"{color}\" stroke-width=\"{width:.3}\" \
                     stroke-linejoin=\"round\" d=\"{path}Z\"/>\n"
                );
                fragment(&pebble.polygon, width, text)
            };
            diagram.pebbles.par_iter().map(draw).collect()
        } else {
            let draw = |piece: &Piece| {
                let (color, path) = (color(piece.cell), path(&piece.polygon));
                // The thin outline hides antialiasing gaps between cells.
                let text = format!(
                    "<path fill=\"{color}\" stroke=\"{color}\" stroke-width=\"1.1\" d=\"{path}Z\"/>\n"
                );
                fragment(&piece.polygon, 1.0, text)
            };
            diagram.pieces.par_iter().map(draw).collect()
        };
        let borders = if config.border_width > 0.0 && !rounded {
            let lines = diagram
                .pieces
                .par_iter()
                .flat_map_iter(|piece| &piece.borders);
            lines
                .map(|line| fragment(line, config.border_width, path(line)))
                .collect()
        } else {
            Vec::new()
        };
        Image {
            width: config.width,
            height: config.height,
            background: if rounded {
                config.border_color
            } else {
                palette[0]
            },
            rounded,
            border_width: config.border_width,
            border_color: config.border_color,
            cells,
            borders,
            unedited_points: diagram.unedited_points,
        }
    }

    pub fn svg(&self) -> String {
        self.svg_rows(f64::NEG_INFINITY, f64::INFINITY)
    }

    /// An SVG of the whole canvas, without content that misses the given rows.
    fn svg_rows(&self, top: f64, bottom: f64) -> String {
        let visible = |f: &&Fragment| f.bottom >= top && f.top <= bottom;
        let (w, h) = (self.width, self.height);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
             viewBox=\"0 0 {w} {h}\">\n"
        );
        if self.rounded {
            let color = self.background;
            let _ = writeln!(svg, "<rect width=\"{w}\" height=\"{h}\" fill=\"{color}\"/>");
        }
        for cell in self.cells.iter().filter(visible) {
            svg.push_str(&cell.text);
        }
        let mut borders = self.borders.iter().filter(visible).peekable();
        if borders.peek().is_some() {
            let (color, width) = (self.border_color, self.border_width);
            let _ = write!(
                svg,
                "<path fill=\"none\" stroke=\"{color}\" stroke-width=\"{width}\" \
                 stroke-linecap=\"round\" d=\""
            );
            for border in borders {
                svg.push_str(&border.text);
            }
            svg.push_str("\"/>\n");
        }
        svg.push_str("</svg>\n");
        svg
    }

    /// Draw the image, shrunk if needed so that no side exceeds `max_side`.
    pub fn rasterize(&self, max_side: u32) -> Result<Raster, String> {
        self.rasterize_bands(max_side, BAND_ROWS)
    }

    fn rasterize_bands(&self, max_side: u32, band_rows: u32) -> Result<Raster, String> {
        let scale = (f64::from(max_side) / f64::from(self.width.max(self.height))).min(1.0);
        let shrink = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        let (width, height) = (shrink(self.width), shrink(self.height));
        let mut rgb = vec![0; width as usize * height as usize * 3];
        rgb.par_chunks_mut(width as usize * band_rows as usize * 3)
            .enumerate()
            .try_for_each(|(band, target)| {
                let top = band as u32 * band_rows;
                let rows = band_rows.min(height - top);
                let first = f64::from(top) - f64::from(BAND_OVERLAP);
                let drawn_rows = rows + 2 * BAND_OVERLAP;
                let svg = self.svg_rows(
                    first / scale - 1.0,
                    (first + f64::from(drawn_rows)) / scale + 1.0,
                );
                let tree = usvg::Tree::from_str(
                    &svg,
                    &usvg::Options::default(),
                    &usvg::Resolvers::default(),
                )
                .map_err(|e| format!("cannot draw image: {e}"))?;
                let mut pixels =
                    tiny_skia::Pixmap::new(width, drawn_rows).ok_or("image too large")?;
                let [r, g, b] = self.background.0;
                pixels.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
                let transform = tiny_skia::Transform::from_scale(scale as f32, scale as f32)
                    .post_translate(0.0, -first as f32);
                resvg::render(&tree, transform, &mut pixels.as_mut());
                let skipped = (BAND_OVERLAP * width * 4) as usize;
                let source = pixels.data()[skipped..].as_chunks::<4>().0;
                for (rgb, rgba) in target.as_chunks_mut::<3>().0.iter_mut().zip(source) {
                    rgb.copy_from_slice(&rgba[..3]);
                }
                Ok::<(), String>(())
            })?;
        Ok(Raster { width, height, rgb })
    }
}

/// The color at a position in the palette; see `Diagram::colors`.
fn blend(palette: &[Color], position: f64) -> Color {
    let index = position as usize;
    let fraction = position - index as f64;
    let from = palette[index % palette.len()].0;
    let to = palette[(index + 1) % palette.len()].0;
    Color(std::array::from_fn(|i| {
        let (from, to) = (f64::from(from[i]), f64::from(to[i]));
        (from + (to - from) * fraction).round() as u8
    }))
}

fn path(points: &[Point]) -> String {
    let mut path = String::new();
    for (i, point) in points.iter().enumerate() {
        let command = if i == 0 { 'M' } else { 'L' };
        let _ = write!(path, "{command}{:.3} {:.3}", point.x, point.y);
    }
    path
}

fn fragment(points: &[Point], stroke_width: f64, text: String) -> Fragment {
    let ys = points.iter().map(|p| p.y);
    Fragment {
        top: ys.clone().fold(f64::INFINITY, f64::min) - stroke_width,
        bottom: ys.fold(f64::NEG_INFINITY, f64::max) + stroke_width,
        text,
    }
}

/// Write every image of the configuration. Calls `progress` with the path of
/// each file once it is saved, and without one for each finished GIF frame.
/// Setting `cancel` stops before the next image.
pub fn export(
    config: &Config,
    cancel: &AtomicBool,
    progress: impl Fn(Option<&Path>) + Sync,
) -> Result<(), String> {
    config.validate()?;
    let colors = config.colors()?;
    let count = config.image_count();
    let largest = |name: &str, fixed: u32| {
        let sweep = config.sweep.iter().find(|s| s.param.name() == name);
        sweep.map_or(u64::from(fixed), |s| s.max as u64)
    };
    let pixels = largest("width", config.width) * largest("height", config.height);
    let most = 4 * rayon::current_num_threads() as u64;
    let batch = (MAX_PARALLEL_PIXELS / pixels).clamp(1, most);
    let mut animation = match config.gifs().next() {
        Some(_) => Some(new_animation(config)?),
        None => None,
    };
    let mut start = 0;
    while start < count {
        let end = start.saturating_add(batch).min(count);
        let frames: Vec<Option<gif::Frame>> = (start..end)
            .into_par_iter()
            .map(|index| {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".to_string());
                }
                save(&config.image(index), &colors, &progress)
            })
            .collect::<Result<_, String>>()?;
        if let Some(animation) = &mut animation {
            for frame in frames.iter().flatten() {
                let result = animation.write_lzw_pre_encoded_frame(frame);
                result.map_err(|e| format!("cannot create GIF: {e}"))?;
            }
        }
        start = end;
    }
    if let Some(animation) = animation {
        let result = animation.into_inner();
        let bytes = result.map_err(|e| format!("cannot create GIF: {e}"))?;
        for path in config.gifs() {
            write(path, &bytes)?;
            progress(Some(path));
        }
    }
    Ok(())
}

/// Save one image in all formats except GIF, for which it returns a frame.
fn save(
    config: &Config,
    colors: &[Color],
    progress: &impl Fn(Option<&Path>),
) -> Result<Option<gif::Frame<'static>>, String> {
    let image = Image::new(config, colors);
    let needs_raster = |path| Format::of(path).is_ok_and(|format| format != Format::Svg);
    let raster = if config.output.iter().any(|path| needs_raster(path)) {
        Some(image.rasterize(u32::MAX)?)
    } else {
        None
    };
    for path in &config.output {
        let bytes = match (Format::of(path)?, &raster) {
            (Format::Gif, _) => continue,
            (Format::Svg, _) | (_, None) => image.svg().into_bytes(),
            (format, Some(raster)) => encode(raster, format)
                .map_err(|e| format!("cannot encode '{}': {e}", path.display()))?,
        };
        write(path, &bytes)?;
        progress(Some(path));
    }
    if config.gifs().next().is_none() {
        return Ok(None);
    }
    let frame = raster.map(|raster| gif_frame(&raster, config.frame_time));
    progress(None);
    Ok(frame)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("cannot write '{}': {e}", path.display()))
}

/// An endlessly looping GIF without frames.
fn new_animation(config: &Config) -> Result<gif::Encoder<Vec<u8>>, String> {
    let (width, height) = (config.width as u16, config.height as u16);
    gif::Encoder::new(Vec::new(), width, height, &[])
        .and_then(|mut animation| {
            animation.set_repeat(gif::Repeat::Infinite)?;
            Ok(animation)
        })
        .map_err(|e| format!("cannot create GIF: {e}"))
}

fn gif_frame(raster: &Raster, seconds: f64) -> gif::Frame<'static> {
    // A frame has at most 256 colors. Keep the most common ones exactly, which
    // are those of the cells, and replace the others, mostly from antialiasing.
    let pixels = raster.rgb.as_chunks::<3>().0;
    let mut counts: HashMap<[u8; 3], u32> = HashMap::new();
    for pixel in pixels {
        *counts.entry(*pixel).or_default() += 1;
    }
    let mut colors: Vec<([u8; 3], u32)> = counts.into_iter().collect();
    colors.sort_unstable_by_key(|&(color, count)| (Reverse(count), color));
    let palette: Vec<[u8; 3]> = colors.iter().take(256).map(|(color, _)| *color).collect();
    let nearest = |color: [u8; 3]| -> u8 {
        let distance = |other: &[u8; 3]| -> u32 {
            let channels = color.iter().zip(other);
            channels
                .map(|(a, b)| u32::from(a.abs_diff(*b)).pow(2))
                .sum()
        };
        let (index, _) = palette
            .iter()
            .enumerate()
            .min_by_key(|(_, other)| distance(other))
            .expect("an image has at least one color");
        index as u8
    };
    let indices: HashMap<[u8; 3], u8> = colors
        .par_iter()
        .map(|(color, _)| (*color, nearest(*color)))
        .collect();
    let mut frame = gif::Frame {
        width: raster.width as u16,
        height: raster.height as u16,
        delay: (seconds * 100.0).round() as u16,
        buffer: pixels.iter().map(|pixel| indices[pixel]).collect(),
        palette: Some(palette.into_flattened()),
        ..gif::Frame::default()
    };
    frame.make_lzw_pre_encoded();
    frame
}

fn encode(raster: &Raster, format: Format) -> image::ImageResult<Vec<u8>> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    let color = image::ExtendedColorType::Rgb8;
    let Raster { width, height, rgb } = raster;
    if format == Format::Jpg {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .write_image(rgb, *width, *height, color)?;
    } else {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        // Rows mostly repeat the one above, which this filter reduces to zeros.
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Default, FilterType::Up)
            .write_image(rgb, *width, *height, color)?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Wrap;

    fn config() -> Config {
        Config {
            density: 2000.0,
            width: 500,
            height: 300,
            wrap: Wrap::Torus,
            ..Config::default()
        }
    }

    fn image(config: &Config) -> Image {
        Image::new(config, &config.palette)
    }

    #[test]
    fn deterministic_for_any_thread_count() {
        let render = |threads| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                let image = image(&config());
                (image.svg(), image.rasterize(u32::MAX).unwrap().rgb)
            })
        };
        let single = render(1);
        assert!(single == render(8));
        assert_ne!(
            single.0,
            image(&Config {
                seed: 2,
                ..config()
            })
            .svg()
        );
    }

    #[test]
    fn bands_match_a_full_render() {
        for (border_width, corner_radius) in [(0.0, 0.0), (2.0, 0.0), (40.0, 0.0), (3.0, 9.0)] {
            let image = image(&Config {
                border_width,
                corner_radius,
                ..config()
            });
            let bands = image.rasterize(u32::MAX).unwrap().rgb;
            let full = image.rasterize_bands(u32::MAX, 300).unwrap().rgb;
            let difference = bands
                .iter()
                .zip(&full)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            // Antialiasing rounds a few edge pixels differently in each band,
            // more so for curves.
            let allowed = if corner_radius > 0.0 { 64 } else { 24 };
            assert!(
                difference <= allowed,
                "border {border_width}, radius {corner_radius}: {difference}"
            );
        }
    }

    #[test]
    fn blends_neighboring_palette_colors() {
        let palette = [Color([0, 0, 0]), Color([100, 200, 50])];
        assert_eq!(blend(&palette, 0.0), palette[0]);
        assert_eq!(blend(&palette, 0.5), Color([50, 100, 25]));
        assert_eq!(blend(&palette, 1.0), palette[1]);
        assert_eq!(blend(&palette, 1.5), Color([50, 100, 25]));
        assert_eq!(blend(&palette, 2.0), palette[0]);
    }

    #[test]
    fn gif_contains_the_whole_sweep() {
        let path = std::env::temp_dir().join(format!("voronoi-{}.gif", std::process::id()));
        let config = Config {
            sweep: vec!["evenness=0:3:0.05".parse().unwrap()],
            frame_time: 0.1,
            output: vec![path.clone()],
            ..config()
        };
        let steps = std::sync::atomic::AtomicU64::new(0);
        export(&config, &AtomicBool::new(false), |_| {
            steps.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!(steps.into_inner(), 62);

        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options
            .read_info(std::fs::File::open(&path).unwrap())
            .unwrap();
        let mut count = 0;
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            assert_eq!((frame.width, frame.height, frame.delay), (500, 300, 10));
            // The cells keep their exact colors, and frames are in order.
            let raster = image(&config.image(count)).rasterize(u32::MAX).unwrap();
            let pixels = raster.rgb.as_chunks::<3>().0;
            let decoded = frame.buffer.as_chunks::<4>().0;
            let exact = pixels
                .iter()
                .zip(decoded)
                .filter(|(a, b)| a[..] == b[..3])
                .count();
            assert!(
                exact as f64 > 0.8 * pixels.len() as f64,
                "frame {count}: {exact}"
            );
            count += 1;
        }
        assert_eq!(count, 61);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn preview_is_shrunk() {
        let raster = image(&config()).rasterize(100).unwrap();
        assert_eq!((raster.width, raster.height), (100, 60));
        assert_eq!(raster.rgb.len(), 100 * 60 * 3);
    }

    #[test]
    fn exports_sweep_in_every_format() {
        let dir = std::env::temp_dir().join(format!("voronoi-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = Config {
            sweep: vec!["seed=1:3:1".parse().unwrap()],
            output: ["a.svg", "a.png", "a.jpg"]
                .map(|name| dir.join(name))
                .to_vec(),
            ..config()
        };
        export(&config, &AtomicBool::new(false), |_| ()).unwrap();
        for seed in 1..=3 {
            let read = |ext: &str| std::fs::read(dir.join(format!("a_seed-{seed}.{ext}"))).unwrap();
            assert!(read("svg").starts_with(b"<svg"));
            assert!(read("png").starts_with(b"\x89PNG"));
            assert!(read("jpg").starts_with(b"\xff\xd8\xff"));
        }
        assert!(export(&config, &AtomicBool::new(true), |_| ()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
