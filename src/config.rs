//! Image parameters, shared by the CLI and the UI's command pane.

use clap::builder::PossibleValuesParser;
use clap::{Parser, ValueEnum};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const MAX_SIDE: u32 = 16_384;
pub const MAX_EVENNESS: f64 = 10.0;
/// Limits both the border width and the corner radius.
pub const MAX_BORDER: f64 = 1_000.0;
const MAX_POINTS: f64 = 5_000_000.0;
/// Largest integer range that `f64` represents exactly.
const MAX_SWEEP_INT: f64 = 9_007_199_254_740_992.0;

/// The built-in palette with the default colors.
pub const DEFAULT_PALETTE: &str = "desert-lagoon";

/// Built-in palettes: names and palette file contents. Those with 12 colors
/// come last.
pub const PALETTES: [(&str, &str); 17] = [
    (
        "autumn-forest",
        include_str!("../palettes/autumn-forest.toml"),
    ),
    ("coral-reef", include_str!("../palettes/coral-reef.toml")),
    ("desert-dusk", include_str!("../palettes/desert-dusk.toml")),
    (
        "desert-lagoon",
        include_str!("../palettes/desert-lagoon.toml"),
    ),
    (
        "mediterranean",
        include_str!("../palettes/mediterranean.toml"),
    ),
    ("moonlit-ink", include_str!("../palettes/moonlit-ink.toml")),
    ("neon-arcade", include_str!("../palettes/neon-arcade.toml")),
    (
        "nordic-winter",
        include_str!("../palettes/nordic-winter.toml"),
    ),
    (
        "spring-meadow",
        include_str!("../palettes/spring-meadow.toml"),
    ),
    (
        "stained-glass",
        include_str!("../palettes/stained-glass.toml"),
    ),
    ("terrazzo", include_str!("../palettes/terrazzo.toml")),
    ("candy-dozen", include_str!("../palettes/candy-dozen.toml")),
    (
        "garden-dozen",
        include_str!("../palettes/garden-dozen.toml"),
    ),
    (
        "mineral-dozen",
        include_str!("../palettes/mineral-dozen.toml"),
    ),
    ("ocean-dozen", include_str!("../palettes/ocean-dozen.toml")),
    (
        "rainbow-dozen",
        include_str!("../palettes/rainbow-dozen.toml"),
    ),
    ("spice-dozen", include_str!("../palettes/spice-dozen.toml")),
];

/// Generate deterministic Voronoi tessellation images.
///
/// Run without arguments to open the UI.
#[derive(Parser, Clone, Debug, PartialEq)]
#[command(name = "voronoi", version)]
pub struct Config {
    /// Point density, in points per megapixel
    #[arg(long, default_value_t = 100.0)]
    pub density: f64,

    /// Canvas width in pixels
    #[arg(long, default_value_t = 1200)]
    pub width: u32,

    /// Canvas height in pixels
    #[arg(long, default_value_t = 800)]
    pub height: u32,

    /// Which canvas edges join seamlessly
    #[arg(long, value_enum, default_value_t = Wrap::None)]
    pub wrap: Wrap,

    /// Random seed; the same seed and parameters give the same image
    #[arg(long, default_value_t = 1)]
    pub seed: u64,

    /// How evenly to space the cells, from 0 (random) to 10 (honeycomb-like)
    #[arg(long, default_value_t = 0.0)]
    pub evenness: f64,

    /// Points moved by hand, e.g. "12:340:210" moves point 12 to x 340, y 210
    #[arg(long, value_name = "N:X:Y", value_delimiter = ',')]
    pub move_points: Vec<PointMove>,

    /// Extra points, e.g. "340:210,50:60.5"
    #[arg(long, value_name = "X:Y", value_delimiter = ',')]
    pub add_points: Vec<Position>,

    /// Numbers of the points to leave out, e.g. "3,17"; the first point is 0
    #[arg(long, value_name = "N", value_delimiter = ',')]
    pub delete_points: Vec<usize>,

    /// Comma-separated cell colors, e.g. "#264653,#2a9d8f"
    #[arg(
        long,
        value_name = "COLORS",
        value_delimiter = ',',
        default_value = "#264653,#2a9d8f,#8ab17d,#e9c46a,#f4a261,#e76f51"
    )]
    pub palette: Vec<Color>,

    /// Use the colors of a built-in palette
    #[arg(
        long,
        value_name = "NAME",
        value_parser = PossibleValuesParser::new(PALETTES.map(|(name, _)| name)),
        conflicts_with_all = ["palette", "palette_file"]
    )]
    pub palette_name: Option<String>,

    /// Read cell colors from a TOML file containing: colors = ["#264653", ...]
    #[arg(long, value_name = "FILE", conflicts_with = "palette")]
    pub palette_file: Option<PathBuf>,

    /// How cells get their colors
    #[arg(long, value_enum, default_value_t = ColorBy::Random)]
    pub color_by: ColorBy,

    /// Border width in pixels; 0 draws no borders
    #[arg(long, default_value_t = 2.0)]
    pub border_width: f64,

    /// Corner radius in pixels, for a pebble look; the border fills the gaps
    #[arg(long, default_value_t = 0.0)]
    pub corner_radius: f64,

    /// Border color
    #[arg(long, value_name = "COLOR", default_value = "#1d1d1d")]
    pub border_color: Color,

    /// Sweep density, width, height, seed or evenness; repeat to combine several sweeps
    #[arg(long, value_name = "NAME=MIN:MAX:STEP")]
    pub sweep: Vec<Sweep>,

    /// Seconds per image in a GIF
    #[arg(long, value_name = "SECONDS", default_value_t = 0.5)]
    pub frame_time: f64,

    /// Output file (.svg, .png, .jpg, .gif); repeat to save several formats. A
    /// GIF shows all images of a sweep as one animation
    #[arg(short, long, value_name = "FILE", default_value = "voronoi.png")]
    pub output: Vec<PathBuf>,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// No edges join
    None,
    /// Upright cylinder: left and right edges join
    Vertical,
    /// Lying cylinder: top and bottom edges join
    Horizontal,
    /// Both pairs of edges join
    Torus,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorBy {
    /// Random colors that differ between neighbors
    Random,
    /// Gradient through the palette from left to right
    LeftRight,
    /// Gradient through the palette from top to bottom
    TopBottom,
    /// Gradient through the palette from the smallest to the largest cell
    Size,
}

impl Wrap {
    pub fn x(self) -> bool {
        matches!(self, Wrap::Vertical | Wrap::Torus)
    }

    pub fn y(self) -> bool {
        matches!(self, Wrap::Horizontal | Wrap::Torus)
    }
}

/// A place on the canvas, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

impl FromStr for Position {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let number = |v: &str| v.parse().ok().filter(|v: &f64| v.is_finite());
        s.split_once(':')
            .and_then(|(x, y)| Some((number(x)?, number(y)?)))
            .map(|(x, y)| Position { x, y })
            .ok_or_else(|| "expected X:Y, e.g. 340:210".into())
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.x, self.y)
    }
}

/// A new position for one of the random points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointMove {
    pub index: usize,
    pub to: Position,
}

impl FromStr for PointMove {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        s.split_once(':')
            .and_then(|(index, to)| Some((index.parse().ok()?, to.parse().ok()?)))
            .map(|(index, to)| PointMove { index, to })
            .ok_or_else(|| "expected N:X:Y, e.g. 12:340:210".into())
    }
}

impl fmt::Display for PointMove {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.index, self.to)
    }
}

/// Identifies a point, whatever else is edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointId {
    /// Position among the random points.
    Random(usize),
    /// Position in `Config::add_points`.
    Added(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl FromStr for Color {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let error = || format!("'{s}' is not a color like #2a9d8f");
        let hex = s.trim();
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(error());
        }
        let value = u32::from_str_radix(hex, 16).map_err(|_| error())?;
        match hex.len() {
            6 => Ok(Color([
                (value >> 16) as u8,
                (value >> 8) as u8,
                value as u8,
            ])),
            3 => Ok(Color(
                [8, 4, 0].map(|shift| (value >> shift & 0xf) as u8 * 17),
            )),
            _ => Err(error()),
        }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Density,
    Width,
    Height,
    Seed,
    Evenness,
}

impl Param {
    pub const ALL: [Param; 5] = [
        Param::Density,
        Param::Width,
        Param::Height,
        Param::Seed,
        Param::Evenness,
    ];

    /// Whether only whole numbers make sense.
    pub fn is_whole(self) -> bool {
        matches!(self, Param::Width | Param::Height | Param::Seed)
    }

    pub fn name(self) -> &'static str {
        match self {
            Param::Density => "density",
            Param::Width => "width",
            Param::Height => "height",
            Param::Seed => "seed",
            Param::Evenness => "evenness",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    pub param: Param,
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Sweep {
    pub fn count(&self) -> u64 {
        // The tolerance keeps `max` included despite rounding, e.g. 0:1:0.1.
        ((self.max - self.min) / self.step + 1e-6).floor() as u64 + 1
    }

    pub fn value(&self, index: u64) -> f64 {
        let value = self.min + index as f64 * self.step;
        if self.param.is_whole() {
            value
        } else {
            (value * 1e6).round() / 1e6
        }
    }

    fn validate(&self) -> Result<(), String> {
        let Sweep { min, max, step, .. } = *self;
        let name = self.param.name();
        if ![min, max, step].iter().all(|v| v.is_finite()) {
            return Err(format!("sweep {name}: values must be finite numbers"));
        }
        if min > max {
            return Err(format!("sweep {name}: min must not exceed max"));
        }
        if !self.param.is_whole() {
            if step < 1e-6 {
                return Err(format!("sweep {name}: step must be at least 0.000001"));
            }
        } else {
            if [min, max, step].iter().any(|v| v.fract() != 0.0) {
                return Err(format!("sweep {name}: values must be whole numbers"));
            }
            if step < 1.0 {
                return Err(format!("sweep {name}: step must be at least 1"));
            }
            if min < 0.0 || max > MAX_SWEEP_INT {
                return Err(format!("sweep {name}: values must be between 0 and 2^53"));
            }
        }
        Ok(())
    }
}

impl FromStr for Sweep {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let error = || "expected NAME=MIN:MAX:STEP, e.g. density=50:200:50".to_string();
        let (name, range) = s.split_once('=').ok_or_else(error)?;
        let param = Param::ALL
            .into_iter()
            .find(|p| p.name() == name)
            .ok_or("can only sweep density, width, height, seed or evenness")?;
        let values: Vec<f64> = range
            .split(':')
            .map(|v| v.parse().map_err(|_| error()))
            .collect::<Result<_, _>>()?;
        let [min, max, step] = values[..] else {
            return Err(error());
        };
        Ok(Sweep {
            param,
            min,
            max,
            step,
        })
    }
}

impl fmt::Display for Sweep {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{}={}:{}:{}",
            self.param.name(),
            self.min,
            self.max,
            self.step
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Svg,
    Png,
    Jpg,
    Gif,
}

impl Format {
    pub fn of(path: &Path) -> Result<Format, String> {
        let extension = path.extension().unwrap_or_default().to_string_lossy();
        match extension.to_ascii_lowercase().as_str() {
            "svg" => Ok(Format::Svg),
            "png" => Ok(Format::Png),
            "jpg" | "jpeg" => Ok(Format::Jpg),
            "gif" => Ok(Format::Gif),
            _ => Err(format!(
                "output '{}' must end in .svg, .png, .jpg or .gif",
                path.display()
            )),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config::parse_from(["voronoi"])
    }
}

impl Config {
    /// The terminal command that reproduces this configuration.
    pub fn to_command(&self) -> String {
        let mut args = vec![
            "voronoi".to_string(),
            "--density".into(),
            self.density.to_string(),
            "--width".into(),
            self.width.to_string(),
            "--height".into(),
            self.height.to_string(),
            "--wrap".into(),
            self.wrap.to_possible_value().unwrap().get_name().into(),
            "--seed".into(),
            self.seed.to_string(),
        ];
        // Later additions only appear when used, to keep the command short.
        if self.evenness != 0.0 {
            args.extend(["--evenness".into(), self.evenness.to_string()]);
        }
        for (option, values) in [
            ("--move-points", join(&self.move_points)),
            ("--add-points", join(&self.add_points)),
            ("--delete-points", join(&self.delete_points)),
        ] {
            // With "=", because positions typed by hand can be negative.
            if !values.is_empty() {
                args.push(format!("{option}={values}"));
            }
        }
        if let Some(name) = &self.palette_name {
            args.extend(["--palette-name".into(), name.clone()]);
        } else if let Some(file) = &self.palette_file {
            args.extend(["--palette-file".into(), file.to_string_lossy().into()]);
        } else {
            args.extend(["--palette".into(), join(&self.palette)]);
        }
        if self.color_by != ColorBy::Random {
            let name = self.color_by.to_possible_value().unwrap();
            args.extend(["--color-by".into(), name.get_name().into()]);
        }
        args.extend(["--border-width".into(), self.border_width.to_string()]);
        args.extend(["--border-color".into(), self.border_color.to_string()]);
        if self.corner_radius != 0.0 {
            args.extend(["--corner-radius".into(), self.corner_radius.to_string()]);
        }
        for sweep in &self.sweep {
            args.extend(["--sweep".into(), sweep.to_string()]);
        }
        if self.frame_time != 0.5 {
            args.extend(["--frame-time".into(), self.frame_time.to_string()]);
        }
        for output in &self.output {
            args.extend(["--output".into(), output.to_string_lossy().into()]);
        }
        let quoted: Vec<_> = args
            .iter()
            .map(|arg| shlex::try_quote(arg).unwrap_or_default())
            .collect();
        quoted.join(" ")
    }

    /// Parse a terminal command, as typed in the UI's command pane.
    pub fn from_command(command: &str) -> Result<Config, String> {
        let command = command.replace("\\\n", "");
        if command.trim().contains('\n') {
            return Err("end each line but the last with '\\'".into());
        }
        let mut args = shlex::split(&command).ok_or("unfinished quote or escape")?;
        let program = args.first().map(Path::new).and_then(Path::file_name);
        if program.is_none_or(|name| name != "voronoi") {
            return Err("the command must start with 'voronoi'".into());
        }
        // A shell would expand these before the program sees them.
        if let Ok(home) = std::env::var("HOME") {
            for arg in &mut args {
                if let Some(rest) = arg.strip_prefix("~/") {
                    *arg = format!("{home}/{rest}");
                }
            }
        }
        let config = Config::try_parse_from(args).map_err(|e| {
            use clap::error::ErrorKind;
            match e.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    "--help and --version only work in a terminal".to_string()
                }
                _ => {
                    let text = e.to_string();
                    let first = text.split("\n\n").next().unwrap_or_default();
                    first.trim_start_matches("error: ").trim().to_string()
                }
            }
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        for (i, sweep) in self.sweep.iter().enumerate() {
            sweep.validate()?;
            if self.sweep[..i].iter().any(|s| s.param == sweep.param) {
                return Err(format!("{} is swept twice", sweep.param.name()));
            }
        }
        // Checking the extremes of every sweep covers all the values between.
        let range = |param: Param, fixed: f64| {
            let sweep = self.sweep.iter().find(|s| s.param == param);
            sweep.map_or((fixed, fixed), |s| (s.min, s.max))
        };
        let density = range(Param::Density, self.density);
        if !(density.0 > 0.0 && density.1.is_finite()) {
            return Err("density must be greater than 0".into());
        }
        let width = range(Param::Width, self.width.into());
        let height = range(Param::Height, self.height.into());
        for (name, (min, max)) in [("width", width), ("height", height)] {
            if min < 1.0 || max > MAX_SIDE.into() {
                return Err(format!("{name} must be between 1 and {MAX_SIDE}"));
            }
        }
        if density.1 * width.1 * height.1 / 1e6 > MAX_POINTS {
            return Err(format!(
                "too many points (over {MAX_POINTS}); lower density or size"
            ));
        }
        let evenness = range(Param::Evenness, self.evenness);
        if !(evenness.0 >= 0.0 && evenness.1 <= MAX_EVENNESS) {
            return Err(format!("evenness must be between 0 and {MAX_EVENNESS}"));
        }
        if !(0.0..=MAX_BORDER).contains(&self.border_width) {
            return Err(format!("border width must be between 0 and {MAX_BORDER}"));
        }
        if !(0.0..=MAX_BORDER).contains(&self.corner_radius) {
            return Err(format!("corner radius must be between 0 and {MAX_BORDER}"));
        }
        for output in &self.output {
            Format::of(output)?;
        }
        if !(0.02..=60.0).contains(&self.frame_time) {
            return Err("frame time must be between 0.02 and 60 seconds".into());
        }
        if self.gifs().next().is_some() && (width.0 < width.1 || height.0 < height.1) {
            return Err("a GIF cannot contain a width or height sweep".into());
        }
        Ok(())
    }

    /// The cell colors, from whichever source is set.
    pub fn colors(&self) -> Result<Vec<Color>, String> {
        if let Some(name) = &self.palette_name {
            let palette = PALETTES.iter().find(|(known, _)| known == name);
            return parse_palette(palette.ok_or("unknown palette")?.1);
        }
        let Some(path) = &self.palette_file else {
            return Ok(self.palette.clone());
        };
        let error = |e: &dyn fmt::Display| format!("palette file '{}': {e}", path.display());
        let text = std::fs::read_to_string(path).map_err(|e| error(&e))?;
        parse_palette(&text).map_err(|e| error(&e))
    }

    pub fn point_count(&self) -> usize {
        let area = f64::from(self.width) * f64::from(self.height);
        ((self.density * area / 1e6).round() as usize).max(1)
    }

    pub fn has_point_edits(&self) -> bool {
        !(self.move_points.is_empty()
            && self.add_points.is_empty()
            && self.delete_points.is_empty())
    }

    pub fn move_point(&mut self, id: PointId, to: Position) {
        match id {
            PointId::Random(index) => {
                match self.move_points.iter_mut().find(|m| m.index == index) {
                    Some(earlier) => earlier.to = to,
                    None => self.move_points.push(PointMove { index, to }),
                }
            }
            PointId::Added(index) => {
                if let Some(point) = self.add_points.get_mut(index) {
                    *point = to;
                }
            }
        }
    }

    pub fn delete_point(&mut self, id: PointId) {
        match id {
            PointId::Random(index) => {
                self.move_points.retain(|m| m.index != index);
                self.delete_points.push(index);
            }
            PointId::Added(index) => drop(self.add_points.remove(index)),
        }
    }

    /// Whether both have the same points, apart from edits by hand.
    pub fn same_unedited_points(&self, other: &Config) -> bool {
        let key = |c: &Config| (c.density, c.width, c.height, c.wrap, c.seed, c.evenness);
        key(self) == key(other)
    }

    /// Number of images: every combination of the swept values.
    pub fn image_count(&self) -> u64 {
        self.sweep
            .iter()
            .fold(1, |n, s| n.saturating_mul(s.count()))
    }

    pub fn gifs(&self) -> impl Iterator<Item = &PathBuf> {
        let is_gif = |path: &&PathBuf| Format::of(path) == Ok(Format::Gif);
        self.output.iter().filter(is_gif)
    }

    /// Number of files to save: one per image, except for GIFs.
    pub fn file_count(&self) -> u64 {
        let gifs = self.gifs().count();
        let single = (self.output.len() - gifs) as u64;
        self.image_count()
            .saturating_mul(single)
            .saturating_add(gifs as u64)
    }

    /// The configuration of one image, with sweeps replaced by fixed values.
    /// The last sweep varies fastest.
    pub fn image(&self, mut index: u64) -> Config {
        let mut config = self.clone();
        let mut suffix = String::new();
        for sweep in self.sweep.iter().rev() {
            let value = sweep.value(index % sweep.count());
            index /= sweep.count();
            match sweep.param {
                Param::Density => config.density = value,
                Param::Width => config.width = value as u32,
                Param::Height => config.height = value as u32,
                Param::Seed => config.seed = value as u64,
                Param::Evenness => config.evenness = value,
            }
            suffix = format!("_{}-{value}{suffix}", sweep.param.name());
        }
        config.sweep.clear();
        for output in &mut config.output {
            let mut name = output.file_stem().unwrap_or_default().to_os_string();
            name.push(&suffix);
            name.push(".");
            name.push(output.extension().unwrap_or_default());
            output.set_file_name(name);
        }
        config
    }
}

fn join(values: &[impl ToString]) -> String {
    let values: Vec<String> = values.iter().map(ToString::to_string).collect();
    values.join(",")
}

/// Parse the contents of a palette file.
fn parse_palette(text: &str) -> Result<Vec<Color>, String> {
    #[derive(serde::Deserialize)]
    struct PaletteFile {
        colors: Vec<String>,
    }
    let file: PaletteFile = toml::from_str(text).map_err(|e| e.to_string())?;
    if file.colors.is_empty() {
        return Err("no colors".into());
    }
    file.colors.iter().map(|color| color.parse()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_round_trip() {
        let mut config = Config {
            density: 12.5,
            width: 640,
            height: 333,
            wrap: Wrap::Torus,
            seed: u64::MAX,
            evenness: 2.5,
            move_points: vec!["3:10.25:20".parse().unwrap(), "0:0:0".parse().unwrap()],
            add_points: vec!["-5:6".parse().unwrap(), "7.5:8".parse().unwrap()],
            delete_points: vec![4, 1],
            palette: vec![Color([1, 2, 3]), Color([255, 0, 170])],
            palette_name: None,
            palette_file: None,
            color_by: ColorBy::Size,
            border_width: 0.75,
            corner_radius: 4.5,
            border_color: Color([9, 8, 7]),
            sweep: vec![
                "density=1:2:0.1".parse().unwrap(),
                "seed=1:4:1".parse().unwrap(),
            ],
            frame_time: 0.1,
            output: vec!["my 'odd' $name.png".into(), "b.svg".into()],
        };
        assert_eq!(
            Config::from_command(&config.to_command()),
            Ok(config.clone())
        );
        config.palette = Config::default().palette;
        config.palette_file = Some("my palette.toml".into());
        assert_eq!(
            Config::from_command(&config.to_command()),
            Ok(config.clone())
        );
        config.palette_file = None;
        config.palette_name = Some("coral-reef".into());
        assert_eq!(Config::from_command(&config.to_command()), Ok(config));
        let default = Config::default();
        assert_eq!(Config::from_command(&default.to_command()), Ok(default));
    }

    #[test]
    fn multi_line_command() {
        let config = Config::from_command("voronoi --seed 7 \\\n  --palette '#fff,#000'").unwrap();
        assert_eq!(config.seed, 7);
        assert_eq!(config.palette, [Color([255; 3]), Color([0; 3])]);
    }

    #[test]
    fn invalid_commands() {
        for args in [
            "--density 0",
            "--density nan",
            "--width 0",
            "--width 99999",
            "--density 1000000 --width 9999 --height 9999",
            "--border-width -1",
            "--corner-radius -1",
            "--palette '#12'",
            "--palette '#+12345'",
            "--palette '#fff' --palette-file a.toml",
            "--palette-name nonsense",
            "--palette-name coral-reef --palette '#fff'",
            "--palette-name coral-reef --palette-file a.toml",
            "--color-by nonsense",
            "--move-points 1:2",
            "--move-points=-1:2:3",
            "--add-points 5",
            "--add-points nan:5",
            "--delete-points x",
            "--evenness 11",
            "--evenness nan",
            "--sweep evenness=5:11:1",
            "--sweep seed=1:4",
            "--sweep seed=1:4:0",
            "--sweep seed=1:4:0.5",
            "--sweep seed=4:1:1",
            "--sweep width=0:10:1",
            "--sweep wrap=1:2:1",
            "--sweep seed=1:2:1 --sweep seed=1:2:1",
            "--output a.bmp",
            "--frame-time 0",
            "--output a.gif --sweep width=100:200:50",
            "--palette '#fff",
            "--nonsense",
            "--seed 1\n--width 5",
            "--help",
        ] {
            assert!(
                Config::from_command(&format!("voronoi {args}")).is_err(),
                "{args}"
            );
        }
        assert!(Config::from_command("").is_err());
        assert!(Config::from_command("ls").is_err());
    }

    #[test]
    fn sweep_expansion() {
        let config = Config::from_command(
            "voronoi --sweep density=50:200:50 --sweep seed=1:4:1 -o dir/out.png -o out.svg",
        )
        .unwrap();
        assert_eq!(config.image_count(), 16);
        assert_eq!(config.file_count(), 32);
        let gif = Config {
            output: vec!["a.gif".into(), "a.png".into()],
            ..config.clone()
        };
        assert_eq!(gif.file_count(), 17);
        let image = config.image(6);
        assert_eq!((image.density, image.seed), (100.0, 3));
        assert_eq!(image.output[0], Path::new("dir/out_density-100_seed-3.png"));
        assert_eq!(image.output[1], Path::new("out_density-100_seed-3.svg"));
        assert!(image.sweep.is_empty());

        let sweep: Sweep = "density=0.1:1:0.1".parse().unwrap();
        let values: Vec<f64> = (0..sweep.count()).map(|i| sweep.value(i)).collect();
        assert_eq!(values, [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0]);
    }

    #[test]
    fn built_in_palettes() {
        for (name, _) in PALETTES {
            let config = Config {
                palette_name: Some(name.into()),
                ..Config::default()
            };
            let colors = config.colors().unwrap();
            let expected = if name.ends_with("-dozen") { 12 } else { 6 };
            assert_eq!(colors.len(), expected, "{name}");
            if name == DEFAULT_PALETTE {
                assert_eq!(colors, Config::default().palette);
            }
        }
    }

    #[test]
    fn palette_file() {
        let path = std::env::temp_dir().join(format!("voronoi-{}.toml", std::process::id()));
        let config = Config {
            palette_file: Some(path.clone()),
            ..Config::default()
        };
        std::fs::write(&path, "colors = [\"#102030\", \"#fff\"]").unwrap();
        assert_eq!(
            config.colors(),
            Ok(vec![Color([16, 32, 48]), Color([255; 3])])
        );
        std::fs::write(&path, "colors = []").unwrap();
        assert!(config.colors().is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(config.colors().is_err());
    }
}
