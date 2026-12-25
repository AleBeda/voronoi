//! The graphical interface. `App::config` is the single source of truth: the
//! controls and the command pane both edit it and follow it.

use crate::config::{
    Color, ColorBy, Config, DEFAULT_PALETTE, MAX_BORDER, MAX_EVENNESS, MAX_SIDE, PALETTES, Param,
    PointId, Position, Sweep, Wrap,
};
use crate::render::{self, Image, Raster};
use crate::voronoi::edit_points;
use delaunator::Point;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_PREVIEW_SIDE: u32 = 2048;
/// Beyond this, points would cover the picture and slow down the window.
const MAX_SHOWN_POINTS: usize = 20_000;
const TERMINAL_BACKGROUND: Color32 = Color32::from_rgb(18, 18, 18);
const TERMINAL_TEXT: Color32 = Color32::from_rgb(140, 230, 140);

pub fn run() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 820.0])
            .with_min_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Voronoi",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
    .map_err(|e| e.to_string())
}

struct App {
    /// The latest settings; may be invalid while the controls are being edited.
    config: Config,
    command: String,
    command_error: Option<String>,
    /// Colors of the built-in palette or palette file, if one is used.
    loaded_colors: Vec<Color>,

    requests: Sender<Config>,
    previews: Receiver<Result<Preview, String>>,
    requested: Option<Config>,
    drawing: bool,
    texture: Option<egui::TextureHandle>,
    /// The settings of the picture shown, and its points before edits by hand.
    drawn_points: Option<(Config, Vec<Point>)>,
    show_points: bool,
    /// The point being dragged, and its distance from the mouse on the canvas.
    dragged: Option<(PointId, [f64; 2])>,
    preview_error: Option<String>,

    sweep_index: u64,
    playing: bool,
    last_advance: Instant,

    export: Option<Arc<Export>>,
    history: History,

    /// Files chosen in dialogs, which stay open across many frames.
    chosen_sender: Sender<(FileUse, PathBuf)>,
    chosen: Receiver<(FileUse, PathBuf)>,
}

/// The default settings, with the name of their palette.
fn initial_config() -> Config {
    Config {
        palette_name: Some(DEFAULT_PALETTE.into()),
        ..Config::default()
    }
}

/// A finished picture for the window.
struct Preview {
    config: Config,
    raster: Raster,
    unedited_points: Vec<Point>,
}

/// Settings to return to with Undo and Redo.
struct History {
    undo: Vec<Config>,
    redo: Vec<Config>,
    /// The settings after the last recorded change.
    current: Config,
    /// The settings in the last frame, and when they last changed.
    latest: Config,
    changed: Instant,
}

/// What a file dialog was opened for.
#[derive(Clone, Copy)]
enum FileUse {
    Palette,
    /// The output with this index.
    Output(usize),
}

/// Progress of a "Save" running in the background.
struct Export {
    /// Steps are saved files and GIF frames.
    total_steps: u64,
    steps: AtomicU64,
    files: AtomicU64,
    cancel: AtomicBool,
    result: Mutex<Option<Result<(), String>>>,
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let (requests, incoming) = channel();
        let (outgoing, previews) = channel();
        let (chosen_sender, chosen) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || draw_previews(&incoming, &outgoing, &ctx));
        let config = initial_config();
        let history = History {
            undo: Vec::new(),
            redo: Vec::new(),
            current: config.clone(),
            latest: config.clone(),
            changed: Instant::now(),
        };
        let mut app = App {
            command: config.to_command(),
            config,
            command_error: None,
            loaded_colors: Vec::new(),
            requests,
            previews,
            requested: None,
            drawing: false,
            texture: None,
            drawn_points: None,
            show_points: false,
            dragged: None,
            preview_error: None,
            sweep_index: 0,
            playing: false,
            last_advance: Instant::now(),
            export: None,
            history,
            chosen_sender,
            chosen,
        };
        app.load_palette();
        app
    }

    fn command_pane(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        let label = ui.horizontal(|ui| {
            let label = ui.strong("Command");
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(self.command.clone());
            }
            match &self.command_error {
                Some(error) => ui.colored_label(ui.visuals().error_fg_color, error),
                None => ui.weak("Paste into a terminal, or edit here to update the controls."),
            };
            label.id
        });
        ui.add_space(2.0);
        let id = egui::Id::unique("command");
        if ui.memory(|memory| memory.has_focus(id)) {
            ui.input_mut(|input| input.events.iter_mut().for_each(use_terminal_key));
        }
        let edit = egui::TextEdit::multiline(&mut self.command)
            .id(id)
            .font(egui::TextStyle::Monospace)
            .text_color(TERMINAL_TEXT)
            .background_color(TERMINAL_BACKGROUND)
            .desired_width(f32::INFINITY)
            .desired_rows(4)
            // A line break would end the command in a terminal.
            .return_key(None);
        let response = ui.scope(|ui| {
            // The pane is dark in light mode too, so its cursor must be bright.
            *ui.visuals_mut() = egui::Visuals::dark();
            ui.visuals_mut().text_cursor.stroke = egui::Stroke::new(2.0, Color32::WHITE);
            // Many edited points make a long command.
            egui::ScrollArea::vertical()
                .max_height(130.0)
                .show(ui, |ui| ui.add(edit).labelled_by(label.inner))
                .inner
        });
        if response.inner.changed() {
            match Config::from_command(&self.command) {
                Ok(config) => {
                    self.config = config;
                    self.command_error = None;
                    self.load_palette();
                }
                Err(error) => self.command_error = Some(error),
            }
        }
        ui.add_space(6.0);
    }

    fn load_palette(&mut self) {
        // Errors are reported by the preview, which reads the file as well.
        let config = &self.config;
        self.loaded_colors = if config.palette_name.is_some() || config.palette_file.is_some() {
            config.colors().unwrap_or_default()
        } else {
            Vec::new()
        };
    }

    fn use_file(&mut self, file_use: FileUse, path: PathBuf) {
        match file_use {
            FileUse::Palette => {
                self.config.palette_file = Some(path);
                self.config.palette_name = None;
                self.config.palette = Config::default().palette;
                self.load_palette();
            }
            FileUse::Output(i) => {
                if let Some(output) = self.config.output.get_mut(i) {
                    *output = path;
                }
            }
        }
    }

    /// Record a change for Undo once it is complete: a whole drag, or typing
    /// followed by a pause, counts as one change.
    fn record_change(&mut self, ctx: &egui::Context) {
        if self.history.latest != self.config {
            self.history.latest = self.config.clone();
            self.history.changed = Instant::now();
        }
        if self.history.current == self.config {
            return;
        }
        let pause = Duration::from_secs(1);
        let typing = ctx.text_edit_focused() && self.history.changed.elapsed() < pause;
        if typing || ctx.input(|input| input.pointer.any_down()) {
            ctx.request_repaint_after(pause);
        } else {
            self.finish_change();
        }
    }

    fn finish_change(&mut self) {
        if self.history.current != self.config && self.config.validate().is_ok() {
            let previous = std::mem::replace(&mut self.history.current, self.config.clone());
            self.history.undo.push(previous);
            self.history.redo.clear();
        }
    }

    fn undo_controls(&mut self, ui: &mut egui::Ui) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
        const REDO: KeyboardShortcut =
            KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
        // Text fields use the same keys to undo typing.
        let (mut undo, mut redo) = (false, false);
        if !ui.ctx().text_edit_focused() {
            ui.input_mut(|input| {
                redo = input.consume_shortcut(&REDO);
                undo = input.consume_shortcut(&UNDO);
            });
        }
        ui.horizontal(|ui| {
            let changed = self.history.current != self.config;
            let can_undo = changed || !self.history.undo.is_empty();
            let can_redo = !changed && !self.history.redo.is_empty();
            undo |= ui
                .add_enabled(can_undo, egui::Button::new("Undo"))
                .on_hover_text("Cmd+Z")
                .clicked();
            redo |= ui
                .add_enabled(can_redo, egui::Button::new("Redo"))
                .on_hover_text("Shift+Cmd+Z")
                .clicked();
            let reset = egui::Button::new("Reset points");
            if ui
                .add_enabled(self.config.has_point_edits(), reset)
                .on_hover_text("Undo all moved, added and deleted points")
                .clicked()
            {
                self.config.move_points.clear();
                self.config.add_points.clear();
                self.config.delete_points.clear();
                self.update_command();
            }
        });
        if undo || redo {
            self.finish_change();
            let History {
                undo: past,
                redo: future,
                current,
                ..
            } = &mut self.history;
            let (from, to) = if undo { (past, future) } else { (future, past) };
            // Invalid settings were never recorded, so only return from them.
            let target = if undo && self.config != *current {
                Some(current.clone())
            } else {
                from.pop().inspect(|config| {
                    to.push(std::mem::replace(current, config.clone()));
                })
            };
            if let Some(config) = target {
                self.config = config;
                self.command = self.config.to_command();
                self.command_error = None;
                self.load_palette();
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        self.undo_controls(ui);
        let before = self.config.clone();
        while let Ok((file_use, path)) = self.chosen.try_recv() {
            self.use_file(file_use, path);
        }
        ui.add_space(6.0);
        egui::Grid::new("parameters")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                let config = &mut self.config;
                let density_speed = (config.density * 0.01).max(0.01);
                let label = ui.label("Density").on_hover_text("Points per megapixel");
                ui.add(
                    egui::DragValue::new(&mut config.density)
                        .range(0.000001..=1e6)
                        .speed(density_speed)
                        .max_decimals(6),
                )
                .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Width");
                ui.add(
                    egui::DragValue::new(&mut config.width)
                        .range(1..=MAX_SIDE)
                        .suffix(" px"),
                )
                .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Height");
                ui.add(
                    egui::DragValue::new(&mut config.height)
                        .range(1..=MAX_SIDE)
                        .suffix(" px"),
                )
                .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Wraparound");
                egui::ComboBox::from_id_salt("wrap")
                    .selected_text(wrap_name(config.wrap))
                    .show_ui(ui, |ui| {
                        for wrap in [Wrap::None, Wrap::Vertical, Wrap::Horizontal, Wrap::Torus] {
                            ui.selectable_value(&mut config.wrap, wrap, wrap_name(wrap));
                        }
                    })
                    .response
                    .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Seed");
                ui.horizontal(|ui| {
                    // A text field, because sliders cannot represent every u64.
                    let mut text = config.seed.to_string();
                    let edit = egui::TextEdit::singleline(&mut text).desired_width(90.0);
                    if ui.add(edit).labelled_by(label.id).changed() {
                        if text.is_empty() {
                            config.seed = 0;
                        } else if let Ok(seed) = text.parse() {
                            config.seed = seed;
                        }
                    }
                    if ui.button("Random").clicked() {
                        let now =
                            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                        config.seed = u64::from(now.unwrap_or_default().subsec_micros());
                    }
                });
                ui.end_row();

                let label = ui
                    .label("Evenness")
                    .on_hover_text("0 is random, 10 is close to a honeycomb");
                ui.add(egui::Slider::new(&mut config.evenness, 0.0..=MAX_EVENNESS).max_decimals(2))
                    .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Border width");
                ui.add(
                    egui::DragValue::new(&mut config.border_width)
                        .range(0.0..=MAX_BORDER)
                        .speed(0.05)
                        .max_decimals(2)
                        .suffix(" px"),
                )
                .labelled_by(label.id);
                ui.end_row();

                let label = ui
                    .label("Corner radius")
                    .on_hover_text("Rounds the cells; the border fills the space between them");
                ui.add(
                    egui::DragValue::new(&mut config.corner_radius)
                        .range(0.0..=MAX_BORDER)
                        .speed(0.1)
                        .max_decimals(2)
                        .suffix(" px"),
                )
                .labelled_by(label.id);
                ui.end_row();

                ui.label("Border color");
                ui.color_edit_button_srgb(&mut config.border_color.0);
                ui.end_row();
            });

        ui.separator();
        self.palette_controls(ui);
        ui.separator();
        self.sweep_controls(ui);
        ui.separator();
        self.output_controls(ui);

        if self.config != before {
            self.update_command();
        }
    }

    /// Make the command follow a change of `config`.
    fn update_command(&mut self) {
        self.command = self.config.to_command();
        self.command_error = self.config.validate().err();
    }

    fn palette_controls(&mut self, ui: &mut egui::Ui) {
        let mut edit = false;
        ui.horizontal(|ui| {
            let label = ui.strong("Palette");
            let config = &self.config;
            let current = match (&config.palette_name, &config.palette_file) {
                (Some(name), _) => name,
                (_, Some(_)) => "From file",
                _ => "Custom",
            };
            let mut selected = current.to_string();
            egui::ComboBox::from_id_salt("palette")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, "Custom".into(), "Custom");
                    for (name, _) in PALETTES {
                        ui.selectable_value(&mut selected, name.into(), name);
                    }
                })
                .response
                .labelled_by(label.id);
            if selected != current {
                if selected == "Custom" {
                    edit = true;
                } else {
                    self.config.palette_name = Some(selected);
                    self.config.palette_file = None;
                    self.config.palette = Config::default().palette;
                    self.load_palette();
                }
            }
            if ui.button("Load TOML file…").clicked() {
                open_dialog(ui.ctx(), &self.chosen_sender, FileUse::Palette, || {
                    rfd::AsyncFileDialog::new()
                        .add_filter("TOML", &["toml"])
                        .pick_file()
                });
            }
        });
        let from_file = self.config.palette_file.is_some();
        if let Some(path) = &self.config.palette_file {
            ui.label(RichText::new(path.to_string_lossy()).monospace());
        }
        if from_file || self.config.palette_name.is_some() {
            ui.horizontal_wrapped(|ui| {
                for color in &self.loaded_colors {
                    let [r, g, b] = color.0;
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(22.0, 18.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 3.0, Color32::from_rgb(r, g, b));
                }
            });
            ui.horizontal(|ui| {
                if from_file && ui.button("Reload").clicked() {
                    self.load_palette();
                    self.requested = None;
                }
                edit |= ui.button("Edit colors here").clicked();
            });
        } else {
            let palette = &mut self.config.palette;
            ui.horizontal_wrapped(|ui| {
                for color in palette.iter_mut() {
                    ui.color_edit_button_srgb(&mut color.0);
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Add").clicked() {
                    palette.push(Color([128; 3]));
                }
                if ui
                    .add_enabled(palette.len() > 1, egui::Button::new("Remove last"))
                    .clicked()
                {
                    palette.pop();
                }
            });
        }
        if edit {
            self.config.palette_name = None;
            self.config.palette_file = None;
            if !self.loaded_colors.is_empty() {
                self.config.palette = std::mem::take(&mut self.loaded_colors);
            }
        }
        ui.horizontal(|ui| {
            let label = ui.label("Color by");
            egui::ComboBox::from_id_salt("color_by")
                .selected_text(color_by_name(self.config.color_by))
                .show_ui(ui, |ui| {
                    use ColorBy::{LeftRight, Random, Size, TopBottom};
                    for color_by in [Random, LeftRight, TopBottom, Size] {
                        let name = color_by_name(color_by);
                        ui.selectable_value(&mut self.config.color_by, color_by, name);
                    }
                })
                .response
                .labelled_by(label.id);
        });
    }

    fn sweep_controls(&mut self, ui: &mut egui::Ui) {
        ui.strong("Sweep");
        egui::Grid::new("sweeps").num_columns(4).show(ui, |ui| {
            ui.label("");
            for heading in ["Min", "Max", "Step"] {
                ui.weak(heading);
            }
            ui.end_row();
            for param in Param::ALL {
                let position = self.config.sweep.iter().position(|s| s.param == param);
                let mut enabled = position.is_some();
                if ui
                    .checkbox(&mut enabled, format!("Sweep {}", param.name()))
                    .changed()
                {
                    match position {
                        Some(i) => drop(self.config.sweep.remove(i)),
                        None => self.config.sweep.push(default_sweep(&self.config, param)),
                    }
                }
                let sweep = self.config.sweep.iter_mut().find(|s| s.param == param);
                if let Some(Sweep { min, max, step, .. }) = sweep {
                    let decimals = if param.is_whole() { 0 } else { 6 };
                    for value in [min, max, step] {
                        let speed = (*value * 0.01).max(0.1);
                        ui.add(
                            egui::DragValue::new(value)
                                .range(0.0..=f64::MAX)
                                .speed(speed)
                                .max_decimals(decimals),
                        );
                    }
                }
                ui.end_row();
            }
        });
    }

    fn output_controls(&mut self, ui: &mut egui::Ui) {
        let label = ui.strong("Output (.svg, .png, .jpg, .gif)");
        let mut removed = None;
        let several = self.config.output.len() > 1;
        for (i, output) in self.config.output.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let mut text = output.to_string_lossy().into_owned();
                let edit = egui::TextEdit::singleline(&mut text).desired_width(170.0);
                if ui.add(edit).labelled_by(label.id).changed() {
                    *output = PathBuf::from(text);
                }
                if ui.button("…").on_hover_text("Choose file").clicked() {
                    let name = output.file_name().unwrap_or_default().to_string_lossy();
                    let name = name.into_owned();
                    open_dialog(ui.ctx(), &self.chosen_sender, FileUse::Output(i), || {
                        rfd::AsyncFileDialog::new().set_file_name(name).save_file()
                    });
                }
                if several && ui.button("Remove").clicked() {
                    removed = Some(i);
                }
            });
        }
        if let Some(i) = removed {
            self.config.output.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button("Add output").clicked() {
                let formats =
                    ["png", "svg", "jpg", "gif"].map(|e| self.config.output[0].with_extension(e));
                let unused = formats
                    .into_iter()
                    .find(|path| !self.config.output.contains(path));
                self.config
                    .output
                    .push(unused.unwrap_or_else(|| "voronoi.png".into()));
            }
            self.save_button(ui);
        });
        self.save_status(ui);
    }

    fn save_status(&mut self, ui: &mut egui::Ui) {
        if let Some(export) = self.export.clone() {
            let steps = export.steps.load(Ordering::Relaxed);
            let saved = export.files.load(Ordering::Relaxed);
            match &*export.result.lock().unwrap() {
                None => {
                    let total = export.total_steps;
                    let fraction = steps as f32 / total as f32;
                    ui.add(egui::ProgressBar::new(fraction).text(format!("{steps}/{total}")));
                    if ui.button("Cancel").clicked() {
                        export.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                }
                Some(Ok(())) => {
                    ui.label(format!("Saved {saved} file(s)."));
                }
                Some(Err(error)) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        format!("{error} ({saved} file(s) saved)"),
                    );
                }
            }
        }
    }

    fn save_button(&mut self, ui: &mut egui::Ui) {
        let running = |export: &Arc<Export>| export.result.lock().unwrap().is_none();
        let idle = !self.export.as_ref().is_some_and(running);
        // The command's text can be invalid while `config` is still fine, and
        // `config` may have become invalid during this very frame.
        let valid = self.command_error.is_none() && self.config.validate().is_ok();
        let files = if valid { self.config.file_count() } else { 0 };
        let label = if files > 1 {
            format!("Save {files} files")
        } else {
            "Save".into()
        };
        let folder = std::env::current_dir().unwrap_or_default();
        let button = ui
            .add_enabled(
                valid && idle,
                egui::Button::new(RichText::new(label).strong()),
            )
            .on_hover_text(format!("Relative paths are saved in {}", folder.display()));
        if button.clicked() {
            let has_gif = self.config.gifs().next().is_some();
            let frames = if has_gif {
                self.config.image_count()
            } else {
                0
            };
            let export = Arc::new(Export {
                total_steps: files.saturating_add(frames),
                steps: AtomicU64::new(0),
                files: AtomicU64::new(0),
                cancel: AtomicBool::new(false),
                result: Mutex::new(None),
            });
            self.export = Some(export.clone());
            let config = self.config.clone();
            std::thread::spawn(move || {
                let result = render::export(&config, &export.cancel, |path| {
                    export.steps.fetch_add(1, Ordering::Relaxed);
                    if path.is_some() {
                        export.files.fetch_add(1, Ordering::Relaxed);
                    }
                });
                *export.result.lock().unwrap() = Some(result);
            });
            ui.ctx().request_repaint();
        }
    }

    fn update_preview(&mut self, ctx: &egui::Context) {
        while let Ok(result) = self.previews.try_recv() {
            self.drawing = false;
            match result {
                Ok(preview) => {
                    // An outdated picture may arrive before the latest one.
                    self.drawing = self.requested.as_ref() != Some(&preview.config);
                    let Raster { width, height, rgb } = preview.raster;
                    let size = [width as usize, height as usize];
                    let image = egui::ColorImage::from_rgb(size, &rgb);
                    self.texture =
                        Some(ctx.load_texture("preview", image, egui::TextureOptions::LINEAR));
                    self.drawn_points = Some((preview.config, preview.unedited_points));
                    self.preview_error = None;
                }
                Err(error) => self.preview_error = Some(error),
            }
        }
        if self.config.validate().is_err() {
            return;
        }
        let count = self.config.image_count();
        self.playing &= count > 1;
        self.sweep_index = self.sweep_index.min(count - 1);
        if self.playing {
            let interval = Duration::from_secs_f64(self.config.frame_time);
            let elapsed = self.last_advance.elapsed();
            if elapsed < interval {
                ctx.request_repaint_after(interval - elapsed);
            } else if !self.drawing {
                self.sweep_index = (self.sweep_index + 1) % count;
                self.last_advance = Instant::now();
                ctx.request_repaint_after(interval);
            }
        }
        let mut wanted = self.config.image(self.sweep_index);
        // File names do not affect the picture.
        wanted.output.clear();
        if self.requested.as_ref() != Some(&wanted) {
            let _ = self.requests.send(wanted.clone());
            self.requested = Some(wanted);
            self.drawing = true;
        }
    }

    fn preview(&mut self, ui: &mut egui::Ui) {
        if self.config.validate().is_ok() && self.config.image_count() > 1 {
            let count = self.config.image_count();
            ui.horizontal(|ui| {
                if ui
                    .button(if self.playing { "Pause" } else { "Play" })
                    .clicked()
                {
                    self.playing = !self.playing;
                }
                let mut number = self.sweep_index + 1;
                ui.add(egui::Slider::new(&mut number, 1..=count).text(format!("of {count}")));
                self.sweep_index = number - 1;
                ui.add(
                    egui::DragValue::new(&mut self.config.frame_time)
                        .range(0.02..=60.0)
                        .speed(0.01)
                        .suffix(" s per image"),
                );
            });
            let image = self.config.image(self.sweep_index);
            let value = |param| match param {
                Param::Density => image.density.to_string(),
                Param::Width => image.width.to_string(),
                Param::Height => image.height.to_string(),
                Param::Seed => image.seed.to_string(),
                Param::Evenness => image.evenness.to_string(),
            };
            let values: Vec<String> = self
                .config
                .sweep
                .iter()
                .map(|s| format!("{} {}", s.param.name(), value(s.param)))
                .collect();
            ui.weak(values.join(", "));
        }
        if let Some(error) = &self.preview_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        egui::Panel::bottom("hints")
            .show_separator_line(false)
            .show(ui, |ui| self.canvas_hints(ui));
        self.canvas(ui);
    }

    /// The points of the picture shown, or `None` while they are being redrawn
    /// after a change that affects them all.
    fn current_points(&self) -> Option<(Config, Vec<(PointId, Point)>)> {
        let (drawn, unedited) = self.drawn_points.as_ref()?;
        self.config.validate().ok()?;
        let image = self.config.image(self.sweep_index);
        let points = image
            .same_unedited_points(drawn)
            .then(|| edit_points(&image, unedited))?;
        Some((image, points))
    }

    fn canvas_hints(&self, ui: &mut egui::Ui) {
        let count = self.drawn_points.as_ref().map_or(0, |(_, p)| p.len());
        let show = match self.show_points {
            true if count > MAX_SHOWN_POINTS => "P: hide points (too many to show)",
            true => "P: hide points",
            false => "P: show points",
        };
        let text = format!(
            "Drag: move a point   ·   Shift+click: add a point   ·   \
             Option+click: delete the closest point   ·   {show}"
        );
        ui.vertical_centered(|ui| ui.label(RichText::new(text).size(11.5).weak()));
    }

    /// The picture, whose points can be edited with the mouse.
    fn canvas(&mut self, ui: &mut egui::Ui) {
        let Some(texture) = &self.texture else {
            return;
        };
        let area = ui.available_rect_before_wrap();
        let size = texture.resolution_vec2();
        let size = size * (area.width() / size.x).min(area.height() / size.y);
        let rect = egui::Rect::from_center_size(area.center(), size);
        egui::Image::new(texture).paint_at(ui, rect);
        let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Preview"));
        if !ui.ctx().text_edit_focused()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::P))
        {
            self.show_points = !self.show_points;
        }
        if !response.dragged() && !response.drag_stopped() {
            self.dragged = None;
        }

        let Some((image, points)) = self.current_points() else {
            return;
        };
        let canvas = [f64::from(image.width), f64::from(image.height)];
        let to_canvas = |pos: egui::Pos2| {
            let part = (pos - rect.min) / rect.size();
            [f64::from(part.x) * canvas[0], f64::from(part.y) * canvas[1]]
        };
        let before = self.config.clone();
        if response.drag_started()
            && let Some(start) = ui.input(|input| input.pointer.press_origin())
        {
            let start = to_canvas(start);
            self.dragged = closest_point(&points, start, &image)
                .map(|(id, point)| (*id, [point.x - start[0], point.y - start[1]]));
        }
        let mouse = response.interact_pointer_pos().map(to_canvas);
        if let (Some((id, offset)), Some(mouse)) = (self.dragged, mouse) {
            let target = [mouse[0] + offset[0], mouse[1] + offset[1]];
            self.config.move_point(id, position(target, &image));
        } else if let (true, Some(mouse)) = (response.clicked(), mouse) {
            let modifiers = ui.input(|input| input.modifiers);
            if modifiers.shift_only() {
                self.config.add_points.push(position(mouse, &image));
            } else if modifiers.alt
                && points.len() > 1
                && let Some((id, _)) = closest_point(&points, mouse, &image)
            {
                self.config.delete_point(*id);
            }
        }
        if self.config != before {
            self.update_command();
            // The change is drawn and recorded for Undo in the next frame.
            ui.ctx().request_repaint();
        }

        if (self.show_points || self.dragged.is_some()) && points.len() <= MAX_SHOWN_POINTS {
            let spacing = (rect.area() / points.len() as f32).sqrt();
            let radius = (spacing * 0.12).clamp(1.0, 3.5);
            let painter = ui.painter_at(rect);
            for (id, point) in self.current_points().map_or(points, |(_, points)| points) {
                let part = egui::vec2((point.x / canvas[0]) as f32, (point.y / canvas[1]) as f32);
                let center = rect.min + part * rect.size();
                let active = self.dragged.is_some_and(|(dragged, _)| dragged == id);
                let radius = if active { radius + 2.0 } else { radius };
                // Two tones stand out from any cell color.
                painter.circle_filled(center, radius + 1.5, Color32::BLACK);
                painter.circle_filled(center, radius, Color32::WHITE);
            }
        }
    }
}

/// The point whose cell contains a place on the canvas.
fn closest_point<'a>(
    points: &'a [(PointId, Point)],
    [x, y]: [f64; 2],
    image: &Config,
) -> Option<&'a (PointId, Point)> {
    let distance = |from: f64, to: f64, side: u32, wrapped: bool| {
        let direct = (from - to).abs();
        if wrapped {
            direct.min(f64::from(side) - direct)
        } else {
            direct
        }
    };
    let squared = |point: &Point| {
        distance(point.x, x, image.width, image.wrap.x()).powi(2)
            + distance(point.y, y, image.height, image.wrap.y()).powi(2)
    };
    points
        .iter()
        .min_by(|(_, a), (_, b)| squared(a).total_cmp(&squared(b)))
}

/// Keep a place on the canvas, crossing wrapped edges to the other side.
fn position([x, y]: [f64; 2], image: &Config) -> Position {
    let keep = |v: f64, side: u32, wrapped: bool| {
        let side = f64::from(side);
        let v = if wrapped {
            v.rem_euclid(side)
        } else {
            v.clamp(0.0, side)
        };
        // Short numbers keep the command readable.
        (v * 100.0).round() / 100.0
    };
    Position {
        x: keep(x, image.width, image.wrap.x()),
        y: keep(y, image.height, image.wrap.y()),
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::bottom("command").show(ui, |ui| self.command_pane(ui));
        egui::Panel::left("controls")
            .resizable(false)
            .default_size(310.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
            });
        self.record_change(&ui.ctx().clone());
        self.update_preview(&ui.ctx().clone());
        egui::CentralPanel::default().show(ui, |ui| self.preview(ui));
    }
}

/// Translate terminal keys that text fields lack or treat differently. Text
/// fields stop at the ends of a wrapped row, terminals at those of the command.
fn use_terminal_key(event: &mut egui::Event) {
    use egui::{Key, Modifiers};
    let egui::Event::Key { key, modifiers, .. } = event else {
        return;
    };
    let shift = Modifiers {
        shift: modifiers.shift,
        ..Modifiers::NONE
    };
    let (ctrl, command) = (modifiers.ctrl, modifiers.mac_cmd);
    match *key {
        Key::A if ctrl => (*key, *modifiers) = (Key::ArrowUp, Modifiers::COMMAND),
        Key::E if ctrl => (*key, *modifiers) = (Key::ArrowDown, Modifiers::COMMAND),
        Key::D if ctrl => (*key, *modifiers) = (Key::Delete, Modifiers::NONE),
        Key::Home => (*key, *modifiers) = (Key::ArrowUp, Modifiers::COMMAND | shift),
        Key::End => (*key, *modifiers) = (Key::ArrowDown, Modifiers::COMMAND | shift),
        Key::ArrowLeft if command => {
            (*key, *modifiers) = (Key::ArrowUp, Modifiers::COMMAND | shift);
        }
        Key::ArrowRight if command => {
            (*key, *modifiers) = (Key::ArrowDown, Modifiers::COMMAND | shift);
        }
        _ => {}
    }
}

/// Show a file dialog without blocking, and send the chosen path when it closes.
///
/// The window library aborts if a dialog processes events while the UI is being
/// drawn, so the dialog must only open once the current event is finished.
fn open_dialog<F>(
    ctx: &egui::Context,
    chosen: &Sender<(FileUse, PathBuf)>,
    file_use: FileUse,
    show: impl FnOnce() -> F + Send + 'static,
) where
    F: Future<Output = Option<rfd::FileHandle>> + Send + 'static,
{
    let (ctx, chosen) = (ctx.clone(), chosen.clone());
    dispatch2::DispatchQueue::main().exec_async(move || {
        let dialog = show();
        std::thread::spawn(move || {
            if let Some(file) = pollster::block_on(dialog) {
                let _ = chosen.send((file_use, file.path().to_path_buf()));
                ctx.request_repaint();
            }
        });
    });
}

/// Draw the most recent request, skipping any that are already outdated.
fn draw_previews(
    requests: &Receiver<Config>,
    results: &Sender<Result<Preview, String>>,
    ctx: &egui::Context,
) {
    while let Ok(mut config) = requests.recv() {
        while let Ok(newer) = requests.try_recv() {
            config = newer;
        }
        let result = config.colors().and_then(|colors| {
            let image = Image::new(&config, &colors);
            Ok(Preview {
                raster: image.rasterize(MAX_PREVIEW_SIDE)?,
                unedited_points: image.unedited_points,
                config,
            })
        });
        if results.send(result).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn wrap_name(wrap: Wrap) -> &'static str {
    match wrap {
        Wrap::None => "None",
        Wrap::Vertical => "Vertical cylinder (left-right)",
        Wrap::Horizontal => "Horizontal cylinder (top-bottom)",
        Wrap::Torus => "Torus (both)",
    }
}

fn color_by_name(color_by: ColorBy) -> &'static str {
    match color_by {
        ColorBy::Random => "Random",
        ColorBy::LeftRight => "Gradient, left to right",
        ColorBy::TopBottom => "Gradient, top to bottom",
        ColorBy::Size => "Cell size",
    }
}

fn default_sweep(config: &Config, param: Param) -> Sweep {
    let (min, max, step) = match param {
        Param::Density => (50.0, 200.0, 50.0),
        Param::Width | Param::Height => (400.0, 1200.0, 400.0),
        Param::Seed => (1.0, 10.0, 1.0),
        Param::Evenness => (0.0, 10.0, 1.0),
    };
    // Start a seed sweep from the current seed when it is small enough.
    let offset = match param {
        Param::Seed if config.seed < 1 << 50 => config.seed as f64 - 1.0,
        _ => 0.0,
    };
    Sweep {
        param,
        min: min + offset,
        max: max + offset,
        step,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::path::Path;

    /// Limits waiting in steps of 10 ms. Slow machines can need many.
    const MAX_WAITS: usize = 3000;

    fn harness() -> Harness<'static, App> {
        Harness::builder()
            .with_size([1200.0, 820.0])
            .build_eframe(|cc| App::new(&cc.egui_ctx))
    }

    /// Replace the command pane's text, as a user would by typing.
    fn type_command(harness: &mut Harness<App>, command: &str) {
        let pane = |harness: &Harness<App>, action: &dyn Fn(&egui_kittest::Node)| {
            action(&harness.get_by_role_and_label(Role::MultilineTextInput, "Command"));
        };
        pane(harness, &|node| node.focus());
        harness.run_steps(2);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run_steps(1);
        pane(harness, &|node| node.type_text(command));
        harness.run_steps(3);
        assert_eq!(harness.state().command, command);
    }

    fn wait_for_preview(harness: &mut Harness<App>) {
        for _ in 0..MAX_WAITS {
            harness.run_steps(1);
            if !harness.state().drawing && harness.state().texture.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no preview");
    }

    #[test]
    fn controls_update_the_command() {
        let mut harness = harness();
        harness.run_steps(2);
        harness.get_by_label("Sweep seed").click();
        harness.run_steps(2);
        harness.get_by_label("Add output").click();
        harness.run_steps(2);
        let app = harness.state();
        assert!(
            app.command.contains("--sweep 'seed=1:10:1'"),
            "{}",
            app.command
        );
        assert_eq!(Config::from_command(&app.command), Ok(app.config.clone()));
        assert_eq!(app.config.output.len(), 2);
        harness.get_by_label("Save 20 files");
    }

    #[test]
    fn command_updates_the_controls() {
        let mut harness = harness();
        harness.run_steps(2);
        let command = "voronoi --seed 77 --wrap torus --width 640 --sweep density=50:200:50";
        type_command(&mut harness, command);
        assert_eq!(harness.state().config.seed, 77);
        let seed = harness
            .get_by_role_and_label(Role::TextInput, "Seed")
            .value();
        assert_eq!(seed.as_deref(), Some("77"));
        harness.get_by_label("Save 4 files");
        assert_eq!(harness.state().command_error, None);
        // The text stays as typed.
        assert_eq!(harness.state().command, command);

        // Invalid text keeps the last valid settings.
        type_command(&mut harness, "voronoi --seed 5 --wrap doughnut");
        assert!(harness.state().command_error.is_some());
        assert_eq!(harness.state().config.seed, 77);
    }

    #[test]
    fn undo_and_redo() {
        let mut harness = harness();
        harness.run_steps(2);
        let start = harness.state().config.clone();
        harness.get_by_label("Sweep seed").click();
        harness.run_steps(3);
        let swept = harness.state().config.clone();
        // Even quick changes are separate steps.
        harness.state_mut().config.seed = 41;
        harness.run_steps(2);
        harness.state_mut().config.seed = 42;
        harness.run_steps(2);
        let last = harness.state().config.clone();

        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        assert_eq!(harness.state().config.seed, 41);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run_steps(3);
        assert_eq!(harness.state().config, swept);
        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        assert_eq!(harness.state().config, start);
        assert_eq!(harness.state().command, start.to_command());
        for _ in 0..3 {
            harness.get_by_label("Redo").click();
            harness.run_steps(3);
        }
        assert_eq!(harness.state().config, last);

        // Invalid settings return to the last valid ones.
        harness.state_mut().config.density = 0.0;
        harness.run_steps(2);
        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        assert_eq!(harness.state().config, last);

        // A new change after Undo drops what could be redone.
        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        harness.state_mut().config.seed = 7;
        harness.run_steps(2);
        assert!(harness.state().history.redo.is_empty());
    }

    #[test]
    fn typing_is_one_undo_step() {
        let mut harness = harness();
        harness.run_steps(2);
        type_command(&mut harness, "voronoi --seed 1");
        for text in ["2", "3", "4"] {
            harness.event(egui::Event::Text(text.into()));
            harness.run_steps(2);
        }
        assert_eq!(harness.state().config.seed, 1234);
        assert!(harness.state().history.undo.is_empty());
        std::thread::sleep(Duration::from_millis(1100));
        harness.run_steps(2);
        assert_eq!(harness.state().history.undo.len(), 1);
        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        assert_eq!(harness.state().config, initial_config());
    }

    /// Press the mouse at one place of the picture and release it at another,
    /// both given as fractions of its size.
    fn mouse(harness: &mut Harness<App>, from: [f32; 2], to: [f32; 2], modifiers: egui::Modifiers) {
        let rect = harness.get_by_label("Preview").rect();
        let [from, to] = [from, to].map(|[x, y]| rect.lerp_inside(egui::vec2(x, y)));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        harness.event(egui::Event::ModifiersChanged(modifiers));
        harness.event(egui::Event::PointerMoved(from));
        harness.event(button(from, true));
        harness.run_steps(1);
        if from != to {
            for part in [0.5, 1.0] {
                harness.event(egui::Event::PointerMoved(from.lerp(to, part)));
                harness.run_steps(1);
                assert!(harness.state().dragged.is_some());
            }
        }
        harness.event(button(to, false));
        harness.run_steps(1);
        harness.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        harness.run_steps(3);
        assert!(harness.state().dragged.is_none());
        let app = harness.state();
        assert_eq!(app.command, app.config.to_command());
        assert_eq!(Config::from_command(&app.command), Ok(app.config.clone()));
    }

    #[test]
    fn edits_points_with_the_mouse() {
        use egui::Modifiers;
        let mut harness = harness();
        wait_for_preview(&mut harness);
        let count = |harness: &Harness<App>| harness.state().current_points().unwrap().1.len();
        assert_eq!(count(&harness), 96);

        // A plain click changes nothing.
        mouse(&mut harness, [0.5, 0.5], [0.5, 0.5], Modifiers::NONE);
        assert_eq!(harness.state().config, initial_config());

        mouse(&mut harness, [0.25, 0.5], [0.25, 0.5], Modifiers::SHIFT);
        let added = harness.state().config.add_points[0];
        assert!((added.x - 300.0).abs() < 1.0 && (added.y - 400.0).abs() < 1.0);
        assert_eq!(count(&harness), 97);

        // Dragging from beside a point moves it by the same distance.
        mouse(&mut harness, [0.252, 0.5], [0.352, 0.75], Modifiers::NONE);
        let moved = harness.state().config.add_points[0];
        assert!((moved.x - added.x - 120.0).abs() < 1.0);
        assert!((moved.y - added.y - 200.0).abs() < 1.0);

        // A random point, which cannot leave the canvas.
        mouse(&mut harness, [0.8, 0.2], [1.2, 0.2], Modifiers::NONE);
        assert_eq!(harness.state().config.move_points.len(), 1);
        assert_eq!(harness.state().config.move_points[0].to.x, 1200.0);

        mouse(&mut harness, [0.35, 0.75], [0.35, 0.75], Modifiers::ALT);
        assert!(harness.state().config.add_points.is_empty());
        mouse(&mut harness, [0.6, 0.6], [0.6, 0.6], Modifiers::ALT);
        assert_eq!(harness.state().config.delete_points.len(), 1);
        assert_eq!(count(&harness), 95);

        // Each edit is one step.
        assert_eq!(harness.state().history.undo.len(), 5);
        harness.get_by_label("Undo").click();
        harness.run_steps(3);
        assert_eq!(count(&harness), 96);
        harness.get_by_label("Reset points").click();
        harness.run_steps(3);
        assert_eq!(harness.state().config, initial_config());
        assert_eq!(harness.state().command, initial_config().to_command());
    }

    #[test]
    fn dragging_crosses_wrapped_edges() {
        let mut harness = harness();
        harness.state_mut().config.wrap = Wrap::Vertical;
        harness.run_steps(1);
        wait_for_preview(&mut harness);
        mouse(&mut harness, [0.9, 0.5], [1.1, 0.5], egui::Modifiers::NONE);
        let to = harness.state().config.move_points[0].to;
        assert!(to.x < 400.0, "{to}");
    }

    #[test]
    fn p_shows_the_points() {
        let mut harness = harness();
        wait_for_preview(&mut harness);
        harness.key_press(egui::Key::P);
        harness.run_steps(2);
        assert!(harness.state().show_points);
        harness.key_press(egui::Key::P);
        harness.run_steps(2);
        assert!(!harness.state().show_points);
        // While typing, it is just a letter.
        type_command(&mut harness, "voronoi --wra");
        harness.key_press(egui::Key::P);
        harness.run_steps(2);
        assert!(!harness.state().show_points);
    }

    #[test]
    fn palette_picker() {
        let mut harness = harness();
        harness.run_steps(2);
        harness
            .get_by_role_and_label(Role::ComboBox, "Palette")
            .click();
        harness.run_steps(3);
        harness.get_by_label("coral-reef").click();
        harness.run_steps(3);
        let app = harness.state();
        assert!(app.command.contains("--palette-name coral-reef"));
        let colors = app.config.colors().unwrap();
        assert_eq!(app.loaded_colors, colors);
        harness.get_by_label("Edit colors here").click();
        harness.run_steps(2);
        let app = harness.state();
        assert_eq!(app.config.palette, colors);
        assert_eq!(app.config.palette_name, None);
        assert_eq!(app.command, app.config.to_command());
    }

    #[test]
    fn chosen_files_update_the_command() {
        let mut harness = harness();
        harness.run_steps(2);
        let sender = harness.state().chosen_sender.clone();
        sender
            .send((FileUse::Output(0), "/x/new.svg".into()))
            .unwrap();
        // The output may have been removed while the dialog was open.
        sender
            .send((FileUse::Output(5), "/x/gone.svg".into()))
            .unwrap();
        sender.send((FileUse::Palette, "/x/p.toml".into())).unwrap();
        harness.run_steps(2);
        let app = harness.state();
        assert_eq!(app.config.output, [Path::new("/x/new.svg")]);
        assert_eq!(
            app.config.palette_file.as_deref(),
            Some(Path::new("/x/p.toml"))
        );
        assert_eq!(app.command, app.config.to_command());
    }

    #[test]
    fn command_pane_uses_terminal_keys() {
        use egui::{Key, Modifiers};
        const CMD: Modifiers = Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::NONE
        };
        let mut harness = harness();
        harness.ctx.set_os(egui::os::OperatingSystem::Mac);
        harness.run_steps(2);
        harness
            .get_by_role_and_label(Role::MultilineTextInput, "Command")
            .click();
        harness.run_steps(2);
        let length = harness.state().command.chars().count();
        let cursor = |harness: &Harness<App>| {
            let state =
                egui::text_edit::TextEditState::load(&harness.ctx, egui::Id::unique("command"));
            state.unwrap().cursor.char_range().unwrap().primary.index.0
        };
        // The command wraps, so these must cross rows.
        for (modifiers, key, expected) in [
            (Modifiers::CTRL, Key::A, 0),
            (Modifiers::CTRL, Key::E, length),
            (CMD, Key::ArrowLeft, 0),
            (CMD, Key::ArrowRight, length),
            (Modifiers::NONE, Key::Home, 0),
            (Modifiers::NONE, Key::End, length),
            (Modifiers::CTRL, Key::A, 0),
            (Modifiers::ALT, Key::ArrowRight, "voronoi".len()),
            (Modifiers::CTRL, Key::F, "voronoi".len() + 1),
            (Modifiers::CTRL, Key::B, "voronoi".len()),
            (Modifiers::ALT, Key::ArrowLeft, 0),
        ] {
            harness.key_press_modifiers(modifiers, key);
            harness.run_steps(2);
            assert_eq!(cursor(&harness), expected, "{modifiers:?} {key:?}");
        }

        harness.key_press_modifiers(Modifiers::CTRL, Key::D);
        harness.run_steps(2);
        assert!(harness.state().command.starts_with("oronoi --density"));
        harness.key_press_modifiers(Modifiers::CTRL, Key::K);
        harness.run_steps(2);
        assert_eq!(harness.state().command, "");
        harness.event(egui::Event::Text("voronoi --seed 12".into()));
        harness.run_steps(2);
        assert_eq!(harness.state().config.seed, 12);
        harness.key_press_modifiers(Modifiers::CTRL, Key::W);
        harness.run_steps(2);
        assert_eq!(harness.state().command, "voronoi --seed ");
        harness.key_press_modifiers(Modifiers::CTRL, Key::U);
        harness.run_steps(2);
        assert_eq!(harness.state().command, "");
    }

    #[test]
    fn saves_a_sweep_as_gif() {
        let path = std::env::temp_dir().join(format!("voronoi-ui-{}.gif", std::process::id()));
        let mut harness = harness();
        harness.run_steps(2);
        let mut command = "voronoi --width 90 --height 60 --sweep seed=1:9:1 -o ".to_string();
        command += &path.to_string_lossy();
        type_command(&mut harness, &command);
        harness.get_by_label("Save").click();
        for _ in 0..MAX_WAITS {
            harness.run_steps(1);
            std::thread::sleep(Duration::from_millis(10));
            if harness.query_by_label("Saved 1 file(s).").is_some() {
                let export = harness.state().export.clone().unwrap();
                assert_eq!(export.steps.load(Ordering::Relaxed), 10);
                assert_eq!(export.total_steps, 10);
                std::fs::remove_file(&path).unwrap();
                return;
            }
        }
        panic!("not saved");
    }

    #[test]
    fn invalid_sweep_is_reported() {
        let mut harness = harness();
        harness.get_by_label("Sweep seed").click();
        harness.run_steps(2);
        harness.state_mut().config.sweep[0].step = 0.0;
        harness.run_steps(2);
        // Any further edit reports the problem.
        harness.get_by_label("Random").click();
        harness.run_steps(2);
        assert!(harness.state().command_error.is_some());
    }

    #[test]
    fn preview_plays_the_sweep() {
        let mut harness = harness();
        wait_for_preview(&mut harness);
        type_command(
            &mut harness,
            "voronoi --width 300 --height 200 --sweep seed=1:5:1",
        );
        wait_for_preview(&mut harness);
        assert_eq!(
            harness.state().texture.as_ref().unwrap().resolution(),
            [300, 200]
        );
        harness.state_mut().config.frame_time = 0.05;
        harness.get_by_label("Play").click();
        for _ in 0..MAX_WAITS {
            harness.run_steps(1);
            std::thread::sleep(Duration::from_millis(10));
            if harness.state().sweep_index >= 2 {
                return;
            }
        }
        panic!("the sweep does not advance");
    }

    /// Writes a picture of the window to the path in `VORONOI_SCREENSHOT`.
    #[test]
    #[ignore = "needs a GPU; for manual inspection"]
    fn screenshot() {
        let mut harness = harness();
        wait_for_preview(&mut harness);
        type_command(
            &mut harness,
            "voronoi --density 150 --wrap torus --seed 7 --evenness 1.5 --palette-name coral-reef --border-width 6 --border-color '#22303c' --corner-radius 10 --sweep evenness=0:4:0.1 --frame-time 0.05 -o morph.gif -o still.png",
        );
        wait_for_preview(&mut harness);
        harness.state_mut().show_points = true;
        harness.ctx.set_theme(egui::Theme::Light);
        harness.run_steps(2);
        // Moving the cursor restarts its blinking, so that it is visible.
        harness.key_press(egui::Key::ArrowLeft);
        harness.run_steps(1);
        let path = std::env::var("VORONOI_SCREENSHOT").unwrap();
        harness.render().unwrap().save(path).unwrap();
    }
}
