#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! discforge GUI: a single-window form and details view.
//!
//! Hybrid dispatch:
//! - no arguments, or `--gui` alone: open the GUI;
//! - `--gui` plus CLI arguments: open the GUI prefilled, but do not run;
//! - arguments without `--gui`: behave exactly like the CLI.

use clap::Parser;
use discforge_core::extract::extract as extract_track;
use discforge_core::image::{ImageMetadata, TrackMode};
use discforge_core::progress::{CancelToken, ProgressHandle, ProgressSink, ProgressUpdate};
use discforge_core::tree::{self, TreeEntry};
use discforge_core::{ConvertRequest, CueEncoding, convert};
use discforge_options::{Cli, Command, derived_output};
use eframe::egui;
use egui_kit::theme::{SystemTheme, ThemeChoice, ThemePalette, ThemeRegistry};
use egui_kit::widgets::selectable_table::{
    ColumnKind, ColumnSpec, DEFAULT_CELL_PAD_LEFT, DEFAULT_HEADER_HEIGHT, DEFAULT_ROW_HEIGHT,
    SelectableTable,
};
use egui_kit::widgets::{
    Button, Checkbox, ComboItem, TextEdit, label, select_combo, separator, spinner,
    text_edit_enter_committed,
};
use lucide_static_svg::Icon;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

mod config;
mod fonts;
mod i18n;
mod icons;
mod theme;

use config::Config;
use i18n::{I18n, Language};

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/discforge.png");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Convert,
    ExtractFiles,
    ExtractAudio,
}

impl Action {
    fn label(self, i18n: &I18n) -> &str {
        match self {
            Self::Convert => i18n.t("action.convert_image"),
            Self::ExtractFiles => i18n.t("action.extract_files"),
            Self::ExtractAudio => i18n.t("action.extract_audio"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Iso,
    BinCue,
    Ccd,
    Mds,
    Nrg,
    Chd,
    Zip,
}

impl Target {
    fn as_str(self) -> &'static str {
        match self {
            Self::Iso => "iso",
            Self::BinCue => "bin-cue",
            Self::Ccd => "ccd",
            Self::Mds => "mds",
            Self::Nrg => "nrg",
            Self::Chd => "chd",
            Self::Zip => "zip",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Iso => "iso",
            Self::BinCue => "cue",
            Self::Ccd => "ccd",
            Self::Mds => "mds",
            Self::Nrg => "nrg",
            Self::Chd => "chd",
            Self::Zip => "zip",
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "iso" => Some(Self::Iso),
            "bin-cue" | "bincue" | "cue" | "bin" => Some(Self::BinCue),
            "ccd" | "clonecd" => Some(Self::Ccd),
            "mds" | "mdf" | "alcohol" => Some(Self::Mds),
            "nrg" | "nero" => Some(Self::Nrg),
            "chd" => Some(Self::Chd),
            "zip" => Some(Self::Zip),
            _ => None,
        }
    }
    fn core(self) -> Option<discforge_core::detect::Format> {
        use discforge_core::detect::Format;
        Some(match self {
            Self::Iso => Format::Iso,
            Self::BinCue => Format::BinCue,
            Self::Ccd => Format::Ccd,
            Self::Mds => Format::Mds,
            Self::Nrg => Format::Nrg,
            Self::Chd => Format::Chd,
            Self::Zip => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ThemeMode {
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy)]
enum SourceState {
    Empty,
    Loading,
    Loaded,
    Failed,
}

struct TrackRow {
    number: String,
    mode: String,
    start: String,
    length: String,
    pregap: String,
    sub: String,
}

struct Loaded {
    meta: Option<ImageMetadata>,
    files: Vec<TreeEntry>,
    tracks: Vec<TrackRow>,
    external: bool,
    message: String,
}

struct LoadResult {
    path: String,
    meta: Result<ImageMetadata, String>,
    files: Result<Vec<TreeEntry>, String>,
}

#[derive(Clone)]
enum JobEvent {
    Progress(ProgressUpdate),
    Warning(String),
    Finished(Result<String, String>),
}

struct ChannelSink {
    tx: Sender<JobEvent>,
    ctx: egui::Context,
}

impl ProgressSink for ChannelSink {
    fn update(&mut self, update: &ProgressUpdate) {
        let _ = self.tx.send(JobEvent::Progress(update.clone()));
        self.ctx.request_repaint();
    }
    fn warning(&mut self, msg: &str) {
        let _ = self.tx.send(JobEvent::Warning(msg.to_string()));
        self.ctx.request_repaint();
    }
}

struct Job {
    rx: Receiver<JobEvent>,
    cancel: CancelToken,
}

struct ProgressView {
    update: ProgressUpdate,
    last_time: Instant,
    last_done: u64,
    speed: f64,
}

#[derive(Default, Clone)]
struct Prefill {
    source: Option<PathBuf>,
    output: Option<PathBuf>,
    action: Option<Action>,
    target: Option<Target>,
    split_bin: bool,
    drop_subchannel: bool,
    allow_lossy: bool,
    overwrite: bool,
    track_filter: Option<String>,
    cue_encoding: Option<String>,
    track: Option<u8>,
    raw: bool,
    zip_output: bool,
}

struct App {
    ctx: egui::Context,
    config: Config,
    i18n: I18n,
    themes: ThemeRegistry,
    theme_choice: ThemeChoice,
    theme_family: String,
    system_theme: SystemTheme,
    palette: ThemePalette,
    app_icon: Option<egui::TextureHandle>,
    source: String,
    output: String,
    action: Action,
    target: Target,
    split_bin: bool,
    preserve_sub: bool,
    allow_lossy: bool,
    overwrite: bool,
    zip_output: bool,
    raw_audio: bool,
    selected_track: Option<u8>,
    track_filter: String,
    cue_encoding: String,
    state: SourceState,
    loaded: Option<Loaded>,
    load_error: String,
    load_rx: Option<Receiver<LoadResult>>,
    job: Option<Job>,
    progress: Option<ProgressView>,
    status: String,
    plan_text: String,
    go_blocked: Option<String>,
    file_query: String,
    drop_hover: bool,
    last_window_position: Option<[f32; 2]>,
    window_position_dirty: bool,
    window_position_changed_at: Instant,
    #[cfg(target_os = "linux")]
    x11_window: Option<u32>,
    #[cfg(target_os = "linux")]
    x11_frame_top: Option<i32>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, prefill: Prefill) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        fonts::install(&cc.egui_ctx);

        let config = Config::load();
        let language = config
            .language
            .as_deref()
            .and_then(Language::from_config)
            .unwrap_or_else(Language::detect);
        let i18n = I18n::new(language);
        let themes = ThemeRegistry::default();
        let mut theme_choice =
            ThemeChoice::from_config(config.theme.as_deref().unwrap_or("system"));
        if let ThemeChoice::Theme(id) = &theme_choice
            && !themes.contains(id)
        {
            theme_choice = ThemeChoice::System;
        }
        let system = SystemTheme::detect(&cc.egui_ctx);
        let theme_family = match &theme_choice {
            ThemeChoice::Theme(id) if themes.contains(id) => id.clone(),
            _ => config
                .theme_family
                .clone()
                .filter(|id| themes.contains(id))
                .unwrap_or_else(|| "fusion-light".to_owned()),
        };
        let initial_id = match &theme_choice {
            ThemeChoice::System => themes
                .entry_for_system(&theme_family, system)
                .id()
                .to_owned(),
            ThemeChoice::Theme(id) if themes.contains(id) => id.clone(),
            ThemeChoice::Theme(_) => "fusion-light".to_owned(),
        };
        let entry = themes
            .get(&initial_id)
            .or_else(|| themes.get("fusion-light"))
            .cloned()
            .expect("fusion-light is always registered");
        let palette = theme::apply_entry(&cc.egui_ctx, &entry);
        let app_icon = app_icon_texture(&cc.egui_ctx);

        let source = prefill
            .source
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let output = prefill
            .output
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let action = prefill.action.or_else(|| {
            config.action.as_deref().and_then(|value| match value {
                "extract-files" => Some(Action::ExtractFiles),
                "extract-audio" => Some(Action::ExtractAudio),
                "convert" => Some(Action::Convert),
                _ => None,
            })
        });
        let target = prefill
            .target
            .or_else(|| config.target.as_deref().and_then(Target::from_str));
        let prefill_for_config = prefill.clone();
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            config,
            i18n,
            themes,
            theme_choice,
            theme_family,
            system_theme: system,
            palette,
            app_icon,
            source,
            output,
            action: action.unwrap_or(Action::Convert),
            target: target.unwrap_or(Target::Chd),
            split_bin: prefill.split_bin,
            preserve_sub: !prefill.drop_subchannel,
            allow_lossy: prefill.allow_lossy,
            overwrite: prefill.overwrite,
            zip_output: prefill.zip_output,
            raw_audio: prefill.raw,
            selected_track: prefill.track,
            track_filter: prefill.track_filter.unwrap_or_default(),
            cue_encoding: prefill.cue_encoding.unwrap_or_else(|| "auto".into()),
            state: SourceState::Empty,
            loaded: None,
            load_error: String::new(),
            load_rx: None,
            job: None,
            progress: None,
            status: String::new(),
            plan_text: String::new(),
            go_blocked: None,
            file_query: String::new(),
            drop_hover: false,
            last_window_position: None,
            window_position_dirty: false,
            window_position_changed_at: Instant::now(),
            #[cfg(target_os = "linux")]
            x11_window: x11_window(cc),
            #[cfg(target_os = "linux")]
            x11_frame_top: None,
        };
        app.restore_config_options(&prefill_for_config);
        app.status = app.i18n.t("status.open_hint").to_owned();
        app.apply_action_extension();
        app.save_config();
        if !app.source.is_empty() {
            app.start_load();
        }
        app
    }

    fn restore_config_options(&mut self, prefill: &Prefill) {
        if prefill.split_bin {
            self.split_bin = true;
        } else {
            self.split_bin = self.config.split_bin;
        }
        if prefill.drop_subchannel {
            self.preserve_sub = false;
        } else {
            self.preserve_sub = self.config.preserve_sub;
        }
        if !prefill.allow_lossy {
            self.allow_lossy = self.config.allow_lossy;
        }
        if !prefill.overwrite {
            self.overwrite = self.config.overwrite;
        }
        if !prefill.zip_output {
            self.zip_output = self.config.zip_output;
        }
        if !prefill.raw {
            self.raw_audio = self.config.raw_audio;
        }
        if prefill.track_filter.is_none() {
            self.track_filter = self.config.track_filter.clone().unwrap_or_default();
        }
        if prefill.cue_encoding.is_none() {
            self.cue_encoding = self
                .config
                .cue_encoding
                .clone()
                .unwrap_or_else(|| "auto".into());
        }
    }

    fn track_window_position(&mut self) {
        #[cfg(target_os = "linux")]
        {
            if self.x11_frame_top.is_none()
                && let Some(window) = self.x11_window
            {
                self.x11_frame_top = x11_frame_top(window);
                if self.x11_frame_top.is_some() {
                    self.ctx.request_repaint();
                }
            }
            // Do not persist an uncompensated position while the WM has not
            // published _NET_FRAME_EXTENTS yet.
            if self.x11_frame_top.is_none() {
                self.ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        }

        let position = self.ctx.input(|input| {
            #[cfg(target_os = "macos")]
            {
                let rect = input.viewport().inner_rect?;
                return Some([rect.min.x, rect.min.y]);
            }
            #[cfg(not(target_os = "macos"))]
            {
                let rect = input.viewport().outer_rect?;
                #[cfg(target_os = "linux")]
                let top = self.x11_frame_top.unwrap_or(0) as f32 / input.pixels_per_point();
                #[cfg(not(target_os = "linux"))]
                let top = 0.0;
                Some([rect.min.x, rect.min.y - top])
            }
        });
        let Some(position) = position else {
            return;
        };
        let position = [position[0].round(), position[1].round()];
        if self.last_window_position != Some(position) {
            self.last_window_position = Some(position);
            self.config.window_position = Some(position);
            self.window_position_dirty = true;
            self.window_position_changed_at = Instant::now();
            self.ctx.request_repaint_after(Duration::from_millis(500));
        } else if self.window_position_dirty
            && (self.window_position_changed_at.elapsed() >= Duration::from_millis(500)
                || self.ctx.input(|i| i.viewport().focused == Some(false)))
        {
            self.save_config();
            self.window_position_dirty = false;
        }
    }

    fn save_config(&mut self) {
        self.config.theme = Some(self.theme_choice.config_value().to_owned());
        self.config.theme_family = Some(self.theme_family.clone());
        self.config.language = Some(self.i18n.lang().code().to_owned());
        self.config.action = Some(
            match self.action {
                Action::Convert => "convert",
                Action::ExtractFiles => "extract-files",
                Action::ExtractAudio => "extract-audio",
            }
            .to_owned(),
        );
        self.config.target = Some(self.target.as_str().to_owned());
        self.config.split_bin = self.split_bin;
        self.config.preserve_sub = self.preserve_sub;
        self.config.allow_lossy = self.allow_lossy;
        self.config.overwrite = self.overwrite;
        self.config.zip_output = self.zip_output;
        self.config.raw_audio = self.raw_audio;
        self.config.track_filter =
            (!self.track_filter.trim().is_empty()).then(|| self.track_filter.clone());
        self.config.cue_encoding = Some(self.cue_encoding.clone());
        let _ = self.config.save();
    }

    fn resolved_theme_id(&self) -> String {
        match &self.theme_choice {
            ThemeChoice::System => self
                .themes
                .entry_for_system(&self.theme_family, self.system_theme)
                .id()
                .to_owned(),
            ThemeChoice::Theme(id) => id.clone(),
        }
    }

    fn theme_mode(&self) -> ThemeMode {
        let ThemeChoice::Theme(id) = &self.theme_choice else {
            return ThemeMode::System;
        };
        self.themes
            .get(id)
            .map(|entry| {
                if entry.palette().dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            })
            .unwrap_or(ThemeMode::Light)
    }

    fn set_theme(&mut self, choice: ThemeChoice) {
        let system = SystemTheme::detect(&self.ctx);
        let (target_id, entry) = match &choice {
            ThemeChoice::System => {
                let entry = self
                    .themes
                    .entry_for_system(&self.theme_family, system)
                    .clone();
                (entry.id().to_owned(), entry)
            }
            ThemeChoice::Theme(id) => {
                let Some(entry) = self.themes.get(id).cloned() else {
                    return;
                };
                (id.clone(), entry)
            }
        };
        if let ThemeChoice::Theme(_) = &choice {
            self.theme_family = target_id;
        }
        self.theme_choice = choice;
        self.system_theme = system;
        self.palette = theme::apply_entry(&self.ctx, &entry);
        self.save_config();
    }

    fn sync_system_theme(&mut self) {
        if self.theme_choice != ThemeChoice::System {
            return;
        }
        let system = SystemTheme::detect(&self.ctx);
        if system == self.system_theme {
            return;
        }
        self.system_theme = system;
        let entry = self
            .themes
            .entry_for_system(&self.theme_family, system)
            .clone();
        self.palette = theme::apply_entry(&self.ctx, &entry);
    }

    fn set_language(&mut self, language: Language) {
        let was_initial = self.status == self.i18n.t("status.open_hint");
        self.i18n.set_lang(language);
        if was_initial {
            self.status = self.i18n.t("status.open_hint").to_owned();
        }
        let i18n = self.i18n;
        if let Some(loaded) = self.loaded.as_mut() {
            let old_message = loaded.message.clone();
            if let Some(meta) = &loaded.meta {
                for track in &mut loaded.tracks {
                    track.sub = if meta.subchannel_present {
                        i18n.t("table.yes").to_owned()
                    } else {
                        "-".to_owned()
                    };
                }
            }
            let new_message = loaded_summary(&i18n, loaded);
            loaded.message = new_message.clone();
            if self.status == old_message {
                self.status = new_message;
            }
        }
        self.save_config();
    }

    fn picker_directory(&self) -> Option<PathBuf> {
        let path = PathBuf::from(self.config.last_picker_dir.as_deref()?);
        path.is_dir().then_some(path)
    }

    fn remember_picker_path(&mut self, path: &Path) {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        self.config.last_picker_dir = Some(dir.display().to_string());
        self.save_config();
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        let i18n = self.i18n;
        let muted = self.palette.muted_text(self.palette.bg);
        ui.horizontal(|ui| {
            if let Some(icon) = &self.app_icon {
                ui.add(egui::Image::new((icon.id(), egui::vec2(32.0, 32.0))));
            }
            ui.heading("discforge");
            ui.label(egui::RichText::new(env!("CARGO_PKG_VERSION")).color(muted));
            ui.add_space(8.0);
            ui.add_sized(
                [260.0, 20.0],
                egui::Label::new(egui::RichText::new(i18n.t("action.convert_image")).color(muted))
                    .truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                let current_language = self.i18n.lang().code();
                let languages: Vec<ComboItem> = Language::ALL
                    .iter()
                    .map(|language| ComboItem::item(language.code(), language.label()))
                    .collect();
                if let Some(value) =
                    select_combo(ui, "language", current_language, &languages, 150.0, true)
                    && let Some(language) = Language::from_config(&value)
                    && language != self.i18n.lang()
                {
                    self.set_language(language);
                }

                let current_theme = self.resolved_theme_id();
                let mut themes = Vec::new();
                let sections = self.themes.sections();
                for entry in &sections.fixed {
                    themes.push(ComboItem::item(entry.id(), entry.label()));
                }
                themes.push(ComboItem::header(i18n.t("theme.dark")));
                for entry in &sections.dark {
                    themes.push(ComboItem::item(entry.id(), entry.label()));
                }
                themes.push(ComboItem::header(i18n.t("theme.light")));
                for entry in &sections.light {
                    themes.push(ComboItem::item(entry.id(), entry.label()));
                }
                if let Some(value) = select_combo(ui, "theme", &current_theme, &themes, 180.0, true)
                {
                    let choice = ThemeChoice::from_config(&value);
                    let system = SystemTheme::detect(&self.ctx);
                    let valid = choice.resolve(&self.themes, system).is_some();
                    if valid && choice != self.theme_choice {
                        self.set_theme(choice);
                    }
                }

                let mode = self.theme_mode();
                let (icon, label) = match mode {
                    ThemeMode::System => (Icon::Monitor, i18n.t("theme.system")),
                    ThemeMode::Dark => (Icon::Moon, i18n.t("theme.dark")),
                    ThemeMode::Light => (Icon::Sun, i18n.t("theme.light")),
                };
                let tooltip = format!("{}: {label}", i18n.t("label.theme"));
                let color = self.palette.readable_text(self.palette.bg);
                if ui
                    .add_sized(
                        [28.0, 24.0],
                        Button::image(icons::button_icon(icon, color, 16.0)),
                    )
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    let family = self.theme_family.clone();
                    let next = match mode {
                        ThemeMode::System => {
                            ThemeChoice::theme(self.themes.entry_for_side(&family, true).id())
                        }
                        ThemeMode::Dark => {
                            ThemeChoice::theme(self.themes.entry_for_side(&family, false).id())
                        }
                        ThemeMode::Light => ThemeChoice::System,
                    };
                    self.set_theme(next);
                }
            });
        });
        section_separator(ui);
    }

    fn start_load(&mut self) {
        let path = self.source.trim().to_string();
        if path.is_empty() {
            self.state = SourceState::Empty;
            return;
        }
        let p = PathBuf::from(&path);
        if !p.exists() {
            self.state = SourceState::Failed;
            self.load_error = format!("{}: {path}", self.i18n.t("status.no_such_file"));
            return;
        }
        self.state = SourceState::Loading;
        self.loaded = None;
        self.load_error.clear();
        self.status = format!("{} {}", self.i18n.t("status.reading"), p.display());
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let path_for_thread = p.clone();
        let cue_encoding = cue_encoding(&self.cue_encoding);
        std::thread::spawn(move || {
            let meta =
                convert::inspect_with(&path_for_thread, cue_encoding).map_err(|e| format!("{e}"));
            let files = tree::list(&path_for_thread).map_err(|e| format!("{e}"));
            let _ = tx.send(LoadResult {
                path: path_for_thread.display().to_string(),
                meta,
                files,
            });
            ctx.request_repaint();
        });
        self.load_rx = Some(rx);
    }

    fn poll_load(&mut self) {
        let Some(rx) = self.load_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.load_rx = None;
                if result.path != self.source.trim() {
                    return;
                }
                let meta = result.meta.ok();
                let files = result.files.unwrap_or_default();
                let external = meta.is_none();
                if meta.is_none() && files.is_empty() {
                    self.state = SourceState::Failed;
                    self.load_error = self.i18n.t("error.inspect_failed").to_owned();
                    self.status = self.load_error.clone();
                    return;
                }
                let tracks = meta
                    .as_ref()
                    .map(|m| {
                        m.tracks()
                            .map(|t| TrackRow {
                                number: format!("{:02}", t.number),
                                mode: format!("{:?}", t.mode),
                                start: t.start_lba.to_string(),
                                length: t.length.to_string(),
                                pregap: t.pregap.to_string(),
                                sub: if m.subchannel_present {
                                    self.i18n.t("table.yes").to_owned()
                                } else {
                                    "-".to_owned()
                                },
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let msg = meta
                    .as_ref()
                    .map(|m| {
                        let mut text = format!(
                            "{} · {} {} · {} {}",
                            m.source_format,
                            m.total_sectors,
                            self.i18n.t("unit.sectors"),
                            m.tracks().count(),
                            self.i18n.t("unit.tracks")
                        );
                        if m.subchannel_present {
                            text.push_str(" · ");
                            text.push_str(self.i18n.t("unit.subchannel"));
                        }
                        text
                    })
                    .unwrap_or_else(|| {
                        format!(
                            "{} · {} {}",
                            self.i18n.t("status.external_image"),
                            files.len(),
                            self.i18n.t("unit.files")
                        )
                    });
                self.selected_track = meta.as_ref().and_then(|m| {
                    m.tracks()
                        .find(|t| t.mode == TrackMode::Audio)
                        .map(|t| t.number)
                });
                self.state = SourceState::Loaded;
                self.status = msg.clone();
                self.loaded = Some(Loaded {
                    meta,
                    files,
                    tracks,
                    external,
                    message: msg,
                });
                if self.output.is_empty() {
                    self.suggest_output();
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.load_rx = None;
                self.state = SourceState::Failed;
                self.load_error = self.i18n.t("status.reader_stopped").to_owned();
            }
        }
    }

    fn suggest_output(&mut self) {
        let Some(src) = self.loaded.as_ref().map(|_| self.source.trim().to_string()) else {
            return;
        };
        if src.is_empty() {
            return;
        }
        let p = Path::new(&src);
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("disc");
        let parent = p.parent().unwrap_or(Path::new("."));
        let name = match self.action {
            Action::Convert => format!("{stem}.{}", self.target.extension()),
            Action::ExtractFiles => format!("{stem}-files"),
            Action::ExtractAudio => format!("{stem}-track.wav"),
        };
        self.output = parent.join(name).display().to_string();
    }

    /// Keep the output suffix in step with the selected action/format.
    /// Only the suffix changes; the directory and file stem are preserved.
    fn apply_action_extension(&mut self) {
        if self.output.trim().is_empty() {
            return;
        }
        let mut path = PathBuf::from(self.output.trim());
        match self.action {
            Action::Convert => {
                path.set_extension(self.target.extension());
            }
            Action::ExtractFiles => {
                if self.zip_output {
                    path.set_extension("zip");
                } else {
                    path.set_extension("");
                }
            }
            Action::ExtractAudio => {
                path.set_extension(if self.raw_audio { "bin" } else { "wav" });
            }
        }
        self.output = path.display().to_string();
        self.save_config();
    }

    fn core_format(&self) -> Option<discforge_core::detect::Format> {
        self.target.core()
    }

    fn evaluate_plan(&mut self) {
        self.plan_text.clear();
        self.go_blocked = None;
        let Some(loaded) = self.loaded.as_ref() else {
            return;
        };
        if self.job.is_some() {
            self.go_blocked = Some(self.i18n.t("error.job_running").into());
            return;
        }
        if self.source.trim().is_empty() {
            self.go_blocked = Some(self.i18n.t("empty.choose_source").into());
            return;
        }
        if self.output.trim().is_empty() {
            self.go_blocked = Some(self.i18n.t("error.choose_output").into());
            return;
        }
        if self.action == Action::Convert
            && let Some(meta) = &loaded.meta
            && let Some(format) = self.core_format()
        {
            match discforge_core::plan_build(meta, format, !self.preserve_sub, self.split_bin) {
                Ok(report) => {
                    self.plan_text = report
                        .warnings
                        .iter()
                        .map(|w| format!("{}: {w}", self.i18n.t("status.warning")))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if report.is_lossy && !self.allow_lossy {
                        self.go_blocked = Some(self.i18n.t("error.lossy_confirmation").into());
                    }
                }
                Err(e) => {
                    self.go_blocked = Some(format!("{e}"));
                }
            }
        }
        if self.action == Action::ExtractAudio && self.selected_track.is_none() {
            self.go_blocked = Some(self.i18n.t("error.no_audio_track").into());
        }
    }

    fn start_job(&mut self) {
        self.evaluate_plan();
        if self.go_blocked.is_some() || self.job.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let progress = ProgressHandle::new(ChannelSink {
            tx: tx.clone(),
            ctx: ctx.clone(),
        });
        let cancel = progress.cancel_token();
        let kind = self.action;
        let source = PathBuf::from(self.source.trim());
        let output = PathBuf::from(self.output.trim());
        let target = self.target;
        let allow_lossy = self.allow_lossy;
        let overwrite = self.overwrite;
        let split_bin = self.split_bin;
        let preserve_sub = self.preserve_sub;
        let zip_output = self.zip_output;
        let raw_audio = self.raw_audio;
        let track = self.selected_track.unwrap_or(1);
        let track_filter =
            (!self.track_filter.trim().is_empty()).then(|| self.track_filter.clone());
        let cue_encoding = cue_encoding(&self.cue_encoding);
        let i18n = self.i18n;
        self.job = Some(Job { rx, cancel });
        self.progress = None;
        self.status = self.i18n.t("status.starting").to_owned();
        let tx_finish = tx;
        std::thread::spawn(move || {
            let result = match kind {
                Action::Convert => {
                    let req = ConvertRequest {
                        src: source,
                        dst: output,
                        target_format: Some(target.as_str().into()),
                        allow_lossy,
                        dry_run: false,
                        overwrite,
                        split_bin,
                        drop_subchannel: !preserve_sub,
                        cue_encoding,
                        track_filter,
                    };
                    match convert::convert(&req, &progress) {
                        Ok(_) => Ok(i18n.t("status.done").to_owned()),
                        Err(e) => Err(format!("{e}")),
                    }
                }
                Action::ExtractFiles => {
                    if zip_output {
                        tree::write_zip(&source, &output, overwrite, &progress)
                            .map(|n| {
                                format!(
                                    "{} {n} {} {}",
                                    i18n.t("status.wrote"),
                                    i18n.t("status.entries_to"),
                                    output.display()
                                )
                            })
                            .map_err(|e| format!("{e}"))
                    } else {
                        tree::extract(&source, &output, overwrite, &progress)
                            .map(|n| {
                                format!(
                                    "{} {n} {} {}",
                                    i18n.t("status.extracted"),
                                    i18n.t("status.entries_to"),
                                    output.display()
                                )
                            })
                            .map_err(|e| format!("{e}"))
                    }
                }
                Action::ExtractAudio => {
                    let req = discforge_core::ExtractRequest {
                        src: source,
                        track,
                        output,
                        raw: raw_audio,
                        cooked: false,
                        cue_encoding,
                    };
                    match extract_track(&req, &progress) {
                        Ok(()) => Ok(format!(
                            "{} {}",
                            i18n.t("status.wrote"),
                            req.output.display()
                        )),
                        Err(e) => Err(format!("{e}")),
                    }
                }
            };
            let _ = tx_finish.send(JobEvent::Finished(result));
            ctx.request_repaint();
        });
    }

    fn poll_job(&mut self) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        loop {
            match job.rx.try_recv() {
                Ok(JobEvent::Progress(update)) => {
                    let now = Instant::now();
                    let mut speed = 0.0;
                    if let Some(previous) = &self.progress {
                        let dt = now.duration_since(previous.last_time).as_secs_f64();
                        if dt > 0.0 {
                            let delta = update.done.saturating_sub(previous.last_done);
                            speed = delta as f64 / dt;
                        }
                    }
                    self.progress = Some(ProgressView {
                        update,
                        last_time: now,
                        last_done: self.progress.as_ref().map_or(0, |p| p.update.done),
                        speed,
                    });
                }
                Ok(JobEvent::Warning(w)) => {
                    self.plan_text = if self.plan_text.is_empty() {
                        format!("{}: {w}", self.i18n.t("status.warning"))
                    } else {
                        format!("{}\n{}: {w}", self.plan_text, self.i18n.t("status.warning"))
                    };
                }
                Ok(JobEvent::Finished(result)) => {
                    self.job = None;
                    match result {
                        Ok(msg) => {
                            self.status = msg;
                            self.progress = self.progress.take().map(|mut p| {
                                p.update.done = p.update.total.unwrap_or(p.update.done);
                                p
                            });
                        }
                        Err(e) if e == "cancelled" => {
                            self.status = self.i18n.t("status.cancelled").to_owned();
                            self.progress = None;
                        }
                        Err(e) => {
                            self.status = format!("{}: {e}", self.i18n.t("status.error"));
                            self.progress = None;
                        }
                    }
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.status = self.i18n.t("status.worker_stopped").to_owned();
                    return;
                }
            }
        }
    }

    fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter(
            self.i18n.t("dialog.disc_images"),
            &[
                "iso", "cue", "bin", "ccd", "img", "mds", "mdf", "nrg", "chd", "rvz", "wia",
                "wbfs", "ciso", "gcz", "tgc", "nfs", "cdi", "mdx", "cso", "gz",
            ],
        );
        if let Some(dir) = self.picker_directory() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.source = path.display().to_string();
            self.output.clear();
            self.remember_picker_path(&path);
            self.start_load();
        }
    }

    fn browse_output(&mut self) {
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = self.picker_directory() {
            dialog = dialog.set_directory(dir);
        }
        let path = if self.action == Action::ExtractFiles && !self.zip_output {
            dialog.pick_folder()
        } else {
            dialog
                .set_file_name(
                    Path::new(self.output.trim())
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("discforge-output"),
                )
                .save_file()
        };
        if let Some(path) = path {
            self.output = path.display().to_string();
            self.remember_picker_path(&path);
        }
    }

    fn cancel_job(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.cancel();
            self.status = self.i18n.t("status.cancelling").to_owned();
        }
    }

    fn handle_drop(&mut self) {
        self.drop_hover = self.ctx.input(|i| !i.raw.hovered_files.is_empty());
        if self.drop_hover {
            self.ctx
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        let dropped = self.ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .next()
        });
        if let Some(path) = dropped {
            self.source = path.display().to_string();
            self.output.clear();
            self.start_load();
        }
    }

    fn render_empty(&mut self, ui: &mut egui::Ui) {
        let i18n = self.i18n;
        let muted = self.palette.muted_text(self.palette.bg);
        ui.add_space(48.0);
        egui::Frame::group(ui.style())
            .inner_margin(24.0)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    if let Some(icon) = &self.app_icon {
                        ui.add(egui::Image::new((icon.id(), egui::vec2(72.0, 72.0))));
                    }
                    ui.heading(i18n.t("empty.title"));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(i18n.t("empty.choose_source")).color(muted));
                    ui.add_space(16.0);
                    if fixed_button(ui, i18n.t("action.open"), 170.0).clicked() {
                        self.open_dialog();
                    }
                    ui.add_space(36.0);
                });
            });
        if self.drop_hover {
            ui.add_space(8.0);
            ui.colored_label(self.palette.selection, i18n.t("empty.drop_hint"));
        }
    }

    fn render_left(&mut self, ui: &mut egui::Ui) {
        let i18n = self.i18n;
        fixed_labeled_row(ui, i18n.t("label.source"), |ui| {
            let field_width = field_width(ui);
            let response = ui
                .allocate_ui_with_layout(
                    egui::vec2(field_width, 32.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.source)
                                .desired_width(field_width)
                                .hint_text(i18n.t("hint.image_file")),
                        )
                    },
                )
                .inner;
            if text_edit_enter_committed(ui, &response) {
                self.start_load();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if fixed_button(ui, i18n.t("action.open"), FIELD_BUTTON_WIDTH).clicked() {
                    self.open_dialog();
                }
            });
        });

        // Reserve a fixed info strip so loading/errors do not shift the form.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                if matches!(self.state, SourceState::Loading) {
                    spinner(ui);
                    label(ui, i18n.t("status.reading_image"));
                } else if matches!(self.state, SourceState::Failed) {
                    ui.add_sized(
                        [ui.available_width(), 20.0],
                        egui::Label::new(
                            egui::RichText::new(&self.load_error)
                                .color(egui::Color32::from_rgb(190, 64, 48)),
                        )
                        .truncate(),
                    );
                } else if let Some(loaded) = &self.loaded {
                    ui.add_sized(
                        [ui.available_width(), 20.0],
                        egui::Label::new(
                            egui::RichText::new(&loaded.message)
                                .color(self.palette.muted_text(self.palette.panel)),
                        )
                        .truncate(),
                    );
                }
            },
        );
        if self.drop_hover {
            ui.colored_label(self.palette.selection, i18n.t("empty.drop_hint"));
        }
        section_separator(ui);

        let old_action = self.action;
        ui.horizontal(|ui| {
            fixed_radio(
                ui,
                &mut self.action,
                Action::Convert,
                i18n.t("action.convert_image"),
                ACTION_RADIO_WIDTH,
            );
            fixed_radio(
                ui,
                &mut self.action,
                Action::ExtractFiles,
                i18n.t("action.extract_files"),
                ACTION_RADIO_WIDTH,
            );
            fixed_radio(
                ui,
                &mut self.action,
                Action::ExtractAudio,
                i18n.t("action.extract_audio"),
                ACTION_RADIO_WIDTH,
            );
        });
        if self.action != old_action {
            self.apply_action_extension();
        }
        section_separator(ui);

        // Every row stays present; only enablement changes with the action.
        fixed_labeled_row(ui, i18n.t("label.output"), |ui| {
            let field_width = field_width(ui);
            ui.allocate_ui_with_layout(
                egui::vec2(field_width, 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| ui.add(TextEdit::singleline(&mut self.output).desired_width(field_width)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if fixed_button(ui, i18n.t("action.browse"), FIELD_BUTTON_WIDTH).clicked() {
                    self.browse_output();
                }
            });
        });

        fixed_labeled_row(ui, i18n.t("label.format"), |ui| {
            let items = [
                ComboItem::item("iso", "ISO"),
                ComboItem::item("bin-cue", "BIN/CUE"),
                ComboItem::item("ccd", "CloneCD"),
                ComboItem::item("mds", "MDS/MDF"),
                ComboItem::item("nrg", "NRG"),
                ComboItem::item("chd", "CHD"),
                ComboItem::item("zip", "ZIP"),
            ];
            ui.add_enabled_ui(self.action == Action::Convert, |ui| {
                if let Some(v) = select_combo(
                    ui,
                    "target_format",
                    self.target.as_str(),
                    &items,
                    FIELD_COMBO_WIDTH,
                    false,
                ) && let Some(t) = Target::from_str(&v)
                    && t != self.target
                {
                    self.target = t;
                    self.apply_action_extension();
                }
            });
        });

        fixed_labeled_row(ui, i18n.t("label.type"), |ui| {
            let old_zip = self.zip_output;
            ui.add_enabled_ui(self.action == Action::ExtractFiles, |ui| {
                fixed_radio(
                    ui,
                    &mut self.zip_output,
                    false,
                    i18n.t("label.folder"),
                    96.0,
                );
                fixed_radio(ui, &mut self.zip_output, true, "ZIP", 72.0);
            });
            if self.zip_output != old_zip {
                self.apply_action_extension();
            }
        });

        let audio_tracks: Vec<u8> = self
            .loaded
            .as_ref()
            .and_then(|l| l.meta.as_ref())
            .map(|m| {
                m.tracks()
                    .filter(|t| t.mode == TrackMode::Audio)
                    .map(|t| t.number)
                    .collect()
            })
            .unwrap_or_default();
        fixed_labeled_row(ui, i18n.t("label.track"), |ui| {
            let current = self
                .selected_track
                .map(|n| format!("{n:02}"))
                .unwrap_or_else(|| i18n.t("table.none").into());
            ui.add_enabled_ui(self.action == Action::ExtractAudio, |ui| {
                if audio_tracks.is_empty() {
                    ui.add_sized(
                        [FIELD_COMBO_WIDTH, 32.0],
                        egui::Label::new(i18n.t("status.no_audio_tracks")).truncate(),
                    );
                } else {
                    let items: Vec<ComboItem> = audio_tracks
                        .iter()
                        .map(|n| {
                            ComboItem::item(
                                n.to_string(),
                                format!("{n:02} — {}", i18n.t("label.audio")),
                            )
                        })
                        .collect();
                    if let Some(v) = select_combo(
                        ui,
                        "audio_track",
                        &current,
                        &items,
                        FIELD_COMBO_WIDTH,
                        false,
                    ) && let Ok(n) = v.parse::<u8>()
                    {
                        self.selected_track = Some(n);
                    }
                }
            });
        });

        section_separator(ui);

        let convert = self.action == Action::Convert;
        let supports_sub = convert && !matches!(self.target, Target::Iso | Target::Zip);
        fixed_checkbox_enabled(
            ui,
            &mut self.preserve_sub,
            i18n.t("option.preserve_subchannel"),
            OPTION_WIDTH,
            supports_sub,
        );
        fixed_checkbox_enabled(
            ui,
            &mut self.split_bin,
            i18n.t("option.split_bin"),
            OPTION_WIDTH,
            convert && self.target == Target::BinCue,
        );
        let old_raw = self.raw_audio;
        fixed_checkbox_enabled(
            ui,
            &mut self.raw_audio,
            i18n.t("option.raw_audio"),
            OPTION_WIDTH,
            self.action == Action::ExtractAudio,
        );
        if self.raw_audio != old_raw {
            self.apply_action_extension();
        }

        fixed_labeled_row(ui, i18n.t("label.tracks"), |ui| {
            ui.add_enabled_ui(convert, |ui| {
                ui.add_sized(
                    [FIELD_COMBO_WIDTH, 32.0],
                    TextEdit::singleline(&mut self.track_filter)
                        .hint_text(i18n.t("hint.track_filter"))
                        .desired_width(FIELD_COMBO_WIDTH),
                );
            });
        });
        fixed_labeled_row(ui, i18n.t("label.cue_encoding"), |ui| {
            let items = [
                ComboItem::item("auto", i18n.t("label.auto")),
                ComboItem::item("utf8", "UTF-8"),
                ComboItem::item("sjis", "Shift-JIS"),
                ComboItem::item("cp1252", "Windows-1252"),
                ComboItem::item("cp1251", "Windows-1251"),
                ComboItem::item("cp949", "CP949"),
            ];
            if let Some(v) = select_combo(
                ui,
                "cue_encoding",
                &self.cue_encoding,
                &items,
                FIELD_COMBO_WIDTH,
                false,
            ) {
                self.cue_encoding = v;
            }
        });
        fixed_checkbox(
            ui,
            &mut self.allow_lossy,
            i18n.t("option.allow_lossy"),
            OPTION_WIDTH,
        );
        fixed_checkbox(
            ui,
            &mut self.overwrite,
            i18n.t("option.overwrite"),
            OPTION_WIDTH,
        );
    }

    fn render_right(&mut self, ui: &mut egui::Ui) {
        let i18n = self.i18n;
        ui.heading(i18n.t("label.details"));
        let Some(loaded) = self.loaded.as_ref() else {
            ui.label(i18n.t("status.no_image_loaded"));
            return;
        };
        if loaded.external {
            ui.label(i18n.t("status.external_container"));
        }
        if let Some(meta) = &loaded.meta {
            let media = if meta.media_dvd {
                format!(" · {}", i18n.t("label.dvd"))
            } else {
                String::new()
            };
            ui.label(format!(
                "{} · {} {}{}",
                meta.source_format,
                meta.total_sectors,
                i18n.t("unit.sectors"),
                media
            ));
            if meta.subchannel_present {
                ui.label(i18n.t("status.subchannel_present"));
            }
            for warning in &meta.warnings {
                ui.colored_label(
                    egui::Color32::from_rgb(170, 120, 30),
                    format!("{}: {warning}", i18n.t("status.warning")),
                );
            }
        }
        section_separator(ui);
        if !loaded.tracks.is_empty() {
            ui.label(
                self.palette
                    .strong_text(i18n.t("label.tracks"), self.palette.panel, 14.0),
            );
            let columns = vec![
                ColumnSpec {
                    label: "#".to_string(),
                    kind: ColumnKind::Flexible { min_width: 36.0 },
                },
                ColumnSpec {
                    label: i18n.t("table.mode").to_string(),
                    kind: ColumnKind::Flexible { min_width: 78.0 },
                },
                ColumnSpec {
                    label: i18n.t("table.start").to_string(),
                    kind: ColumnKind::Flexible { min_width: 70.0 },
                },
                ColumnSpec {
                    label: i18n.t("table.length").to_string(),
                    kind: ColumnKind::Flexible { min_width: 82.0 },
                },
                ColumnSpec {
                    label: i18n.t("table.pregap").to_string(),
                    kind: ColumnKind::Flexible { min_width: 64.0 },
                },
                ColumnSpec {
                    label: i18n.t("table.sub").to_string(),
                    kind: ColumnKind::Flexible { min_width: 44.0 },
                },
            ];
            let mut selected = None;
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), TRACK_TABLE_HEIGHT),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    SelectableTable {
                        columns: &columns,
                        rows: &loaded.tracks,
                        selected_index: selected,
                        sort: None,
                        palette: self.palette,
                        row_height: DEFAULT_ROW_HEIGHT,
                        header_height: DEFAULT_HEADER_HEIGHT,
                        cell_pad_left: DEFAULT_CELL_PAD_LEFT,
                        keyboard_blocked: self.job.is_some(),
                        keyboard_skip_home_end: false,
                        activate_on_space: false,
                        tab_focus_target: None,
                        tab_next_target: None,
                        column_menu: None,
                        render_row: |row, item, _selected| {
                            row.col(|ui| {
                                label(ui, &item.number);
                            });
                            row.col(|ui| {
                                label(ui, &item.mode);
                            });
                            row.col(|ui| {
                                label(ui, &item.start);
                            });
                            row.col(|ui| {
                                label(ui, &item.length);
                            });
                            row.col(|ui| {
                                label(ui, &item.pregap);
                            });
                            row.col(|ui| {
                                label(ui, &item.sub);
                            });
                        },
                    }
                    .show(ui);
                },
            );
            let _ = &mut selected;
        }
        ui.add_space(4.0);
        ui.label(
            self.palette
                .strong_text(i18n.t("label.files"), self.palette.panel, 14.0),
        );
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.file_query)
                    .hint_text(i18n.t("hint.filter_files"))
                    .desired_width(ui.available_width()),
            );
        });
        let q = self.file_query.to_ascii_lowercase();
        let available_height = ui.available_height();
        let file_list_height = if available_height.is_finite() {
            (available_height - 4.0).max(120.0)
        } else {
            320.0
        };
        egui::ScrollArea::vertical()
            .max_height(file_list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut shown = 0usize;
                for entry in &loaded.files {
                    if !q.is_empty() && !entry.path.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    shown += 1;
                    if shown > 2000 {
                        label(ui, i18n.t("status.preview_truncated"));
                        break;
                    }
                    ui.horizontal(|ui| {
                        if entry.is_dir {
                            label(ui, format!("{}/", entry.path));
                        } else if let Some(link) = &entry.symlink_target {
                            label(ui, format!("{} -> {}", entry.path, link));
                        } else {
                            label(ui, format!("{}  [{} B]", entry.path, entry.size));
                        }
                    });
                }
                if shown == 0 {
                    label(ui, i18n.t("status.no_matching_files"));
                }
            });
    }

    fn render_status(&mut self, ui: &mut egui::Ui) {
        let i18n = self.i18n;
        let job = self.job.is_some();
        let status = self.status.clone();
        let plan = self.plan_text.clone();
        let blocked = self.go_blocked.clone();
        let progress = self.progress.as_ref().map(|p| {
            (
                p.update.fraction().unwrap_or(0.0),
                p.update.stage.as_str().to_owned(),
                p.update.total,
                p.update.done,
                p.speed,
            )
        });

        let (fraction, stage, detail) = match progress {
            Some((fraction, stage, total, done, speed)) => {
                let detail = match total {
                    Some(total) => format!("{}/{} · {:.1}/s", done.min(total), total, speed),
                    None => format!("{done} · {speed:.1}/s"),
                };
                (fraction, stage, detail)
            }
            None if job => (0.0, i18n.t("status.starting").to_owned(), String::new()),
            None => (0.0, i18n.t("status.ready").to_owned(), String::new()),
        };

        let go = if job {
            i18n.t("button.cancel")
        } else {
            match self.action {
                Action::Convert => i18n.t("button.convert"),
                Action::ExtractFiles => i18n.t("button.extract"),
                Action::ExtractAudio => self.action.label(&i18n),
            }
        };
        let go_enabled = job || blocked.is_none();
        let mut clicked = false;

        // One fixed-height row: small progress bar on the left, action button
        // anchored to the right. The spinner slot is reserved in every mode.
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            ui.allocate_ui_with_layout(
                egui::vec2(18.0, 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if job {
                        spinner(ui);
                    }
                },
            );

            const ACTION_WIDTH: f32 = 170.0;
            let gap = 12.0;
            let bar_width = (ui.available_width() - ACTION_WIDTH - gap - 8.0).max(160.0);
            let old_extreme_bg = ui.visuals().extreme_bg_color;
            ui.visuals_mut().extreme_bg_color = self.palette.button;
            let response = ui.add_sized(
                [bar_width, 22.0],
                egui::ProgressBar::new(fraction)
                    .show_percentage()
                    .text(stage),
            );
            ui.visuals_mut().extreme_bg_color = old_extreme_bg;
            if !detail.is_empty() {
                response.on_hover_text(detail);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(gap);
                let mut response = fixed_button_enabled(ui, go, ACTION_WIDTH, go_enabled);
                if let Some(blocked) = &blocked
                    && !job
                {
                    response = response.on_disabled_hover_text(blocked);
                }
                clicked = response.clicked();
            });
        });

        // Fixed status/message viewport. Two lines are enough for the
        // status and the usual warning; longer warning text scrolls.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), MESSAGE_HEIGHT),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                egui::ScrollArea::vertical()
                    .max_height(MESSAGE_HEIGHT)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(self.palette.strong_text(
                                &status,
                                self.palette.panel,
                                14.0,
                            ))
                            .truncate(),
                        );
                        if !plan.is_empty() {
                            ui.colored_label(egui::Color32::from_rgb(170, 120, 30), &plan);
                        }
                        if let Some(blocked) = &blocked
                            && !job
                        {
                            ui.colored_label(egui::Color32::from_rgb(170, 120, 30), blocked);
                        }
                    });
            },
        );

        if clicked {
            if job {
                self.cancel_job();
            } else {
                self.start_job();
            }
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The debounced save may not get a frame after the user closes the
        // window shortly after moving it. Flush the in-memory position and
        // options on shutdown.
        self.save_config();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.track_window_position();
        self.handle_drop();
        self.poll_load();
        self.poll_job();
        self.sync_system_theme();
        if self.job.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.cancel_job();
        }
        if self.job.is_none() {
            self.evaluate_plan();
        }
        if self.load_rx.is_some() || self.job.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::Panel::bottom("status_panel")
            .frame(egui::Frame::central_panel(ui.style()))
            .show(ui, |ui| {
                self.render_status(ui);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()))
            .show(ui, |ui| {
                self.render_header(ui);
                if self.source.trim().is_empty() && self.loaded.is_none() {
                    self.render_empty(ui);
                    return;
                }
                ui.horizontal_top(|ui| {
                    let width = (ui.available_width() * 0.54).max(440.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, ui.available_height()),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.render_left(ui));
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), ui.available_height()),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.render_right(ui));
                        },
                    );
                });
            });
    }
}

const FIELD_LABEL_WIDTH: f32 = 100.0;
const FIELD_BUTTON_WIDTH: f32 = 120.0;
const FIELD_COMBO_WIDTH: f32 = 190.0;
const OPTION_WIDTH: f32 = 300.0;
const ACTION_RADIO_WIDTH: f32 = 150.0;
const TRACK_TABLE_HEIGHT: f32 = 150.0;
const MESSAGE_HEIGHT: f32 = 32.0;

fn field_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() - FIELD_BUTTON_WIDTH - ui.spacing().item_spacing.x - 8.0).max(80.0)
}

fn fixed_labeled_row(ui: &mut egui::Ui, label: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        egui::vec2(width, 32.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(FIELD_LABEL_WIDTH, 32.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add_sized(
                        [FIELD_LABEL_WIDTH, 20.0],
                        egui::Label::new(label)
                            .selectable(false)
                            .halign(egui::Align::LEFT)
                            .truncate(),
                    );
                },
            );
            add_contents(ui);
        },
    );
}

fn fixed_button(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    ui.add_sized([width, 32.0], Button::new(text))
        .on_hover_text(text)
}

fn fixed_button_enabled(
    ui: &mut egui::Ui,
    text: &str,
    width: f32,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, 32.0], Button::new(text)))
        .inner
        .on_hover_text(text)
}

fn fixed_checkbox(ui: &mut egui::Ui, checked: &mut bool, text: &str, width: f32) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| ui.add(Checkbox::new(checked, text)),
    )
    .inner
    .on_hover_text(text)
}

fn fixed_checkbox_enabled(
    ui: &mut egui::Ui,
    checked: &mut bool,
    text: &str,
    width: f32,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| fixed_checkbox(ui, checked, text, width))
        .inner
}

fn fixed_radio<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    current: &mut T,
    alternative: T,
    text: &str,
    width: f32,
) -> egui::Response {
    let response = ui.allocate_ui_with_layout(
        egui::vec2(width, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_sized(
                [width, 24.0],
                egui::RadioButton::new(*current == alternative, text),
            )
        },
    );
    let response = response.inner.on_hover_text(text);
    if response.clicked() {
        *current = alternative;
    }
    response
}

fn section_separator(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    separator(ui);
}

fn loaded_summary(i18n: &I18n, loaded: &Loaded) -> String {
    loaded
        .meta
        .as_ref()
        .map(|meta| {
            let mut text = format!(
                "{} · {} {} · {} {}",
                meta.source_format,
                meta.total_sectors,
                i18n.t("unit.sectors"),
                meta.tracks().count(),
                i18n.t("unit.tracks")
            );
            if meta.subchannel_present {
                text.push_str(" · ");
                text.push_str(i18n.t("unit.subchannel"));
            }
            text
        })
        .unwrap_or_else(|| {
            format!(
                "{} · {} {}",
                i18n.t("status.external_image"),
                loaded.files.len(),
                i18n.t("unit.files")
            )
        })
}

fn cue_encoding(name: &str) -> CueEncoding {
    CueEncoding::parse(name).unwrap_or_default()
}

fn parse_target(s: Option<&str>, output: &Path) -> Option<Target> {
    if let Some(s) = s {
        return Target::from_str(s);
    }
    output
        .extension()
        .and_then(|e| e.to_str())
        .and_then(Target::from_str)
}

/// Friendly GUI prefill: optional positional input/output plus common flags.
#[derive(Debug, Parser)]
#[command(
    name = "discforge-gui",
    version,
    about = "GUI for discforge (pass --gui to open it with flags prefilled)"
)]
struct GuiCli {
    /// Source disc image
    #[arg(value_name = "INPUT")]
    input: Option<PathBuf>,

    /// Output path
    #[arg(value_name = "OUTPUT")]
    output: Option<PathBuf>,

    /// Convert target: iso, bin-cue, ccd, mds, nrg, chd, zip
    #[arg(long, value_name = "FORMAT")]
    to: Option<String>,

    /// Action: convert, extract-files, extract-audio
    #[arg(long, value_name = "ACTION")]
    action: Option<String>,

    #[arg(long)]
    allow_lossy: bool,

    #[arg(long)]
    overwrite: bool,

    #[arg(long)]
    split_bin: bool,

    #[arg(long)]
    drop_subchannel: bool,

    #[arg(long, value_name = "N")]
    track: Option<u8>,

    #[arg(long)]
    raw: bool,

    #[arg(long)]
    zip: bool,

    #[arg(long = "tracks", value_name = "LIST")]
    track_filter: Option<String>,

    #[arg(long, value_name = "ENC", default_value = "auto")]
    cue_encoding: String,
}

fn parse_gui_action(value: Option<&str>) -> Option<Action> {
    match value? {
        "convert" => Some(Action::Convert),
        "extract-files" | "files" => Some(Action::ExtractFiles),
        "extract-audio" | "audio" | "extract" => Some(Action::ExtractAudio),
        _ => None,
    }
}

fn prefill_from_args(args: &[OsString]) -> Result<Prefill, String> {
    if args.is_empty() {
        return Ok(Prefill::default());
    }
    let first = args
        .first()
        .and_then(|arg| arg.to_str())
        .unwrap_or_default();
    let is_subcommand = matches!(
        first,
        "info" | "convert" | "check" | "extract" | "list" | "extract-files"
    );
    if !is_subcommand {
        let gui = <GuiCli as clap::Parser>::try_parse_from(
            std::iter::once(OsString::from("discforge-gui")).chain(args.iter().cloned()),
        )
        .map_err(|error| error.to_string())?;
        let output = gui
            .output
            .or_else(|| derived_output(gui.input.as_deref()?, gui.to.as_deref()?));
        let target = parse_target(
            gui.to.as_deref(),
            output.as_deref().unwrap_or(Path::new("")),
        );
        let action = parse_gui_action(gui.action.as_deref());
        return Ok(Prefill {
            source: gui.input,
            output,
            action,
            target,
            split_bin: gui.split_bin,
            drop_subchannel: gui.drop_subchannel,
            allow_lossy: gui.allow_lossy,
            overwrite: gui.overwrite,
            track_filter: gui.track_filter,
            cue_encoding: Some(gui.cue_encoding),
            track: gui.track,
            raw: gui.raw,
            zip_output: gui.zip,
        });
    }

    let cli = <Cli as clap::Parser>::try_parse_from(
        std::iter::once(OsString::from("discforge-gui")).chain(args.iter().cloned()),
    )
    .map_err(|e| e.to_string())?;
    let global = cli.global.clone();
    let mut prefill = Prefill {
        cue_encoding: Some(global.cue_encoding),
        ..Prefill::default()
    };
    match cli.command {
        Command::Convert(a) => {
            let output = a.destination();
            prefill.source = Some(a.src.clone());
            prefill.output = output.clone();
            prefill.action = Some(Action::Convert);
            prefill.target =
                parse_target(a.to.as_deref(), output.as_deref().unwrap_or(Path::new("")));
            prefill.split_bin = a.split_bin;
            prefill.drop_subchannel = a.drop_subchannel;
            prefill.allow_lossy = a.allow_lossy;
            prefill.overwrite = a.overwrite;
            prefill.track_filter = a.track;
        }
        Command::ExtractFiles(a) => {
            prefill.source = Some(a.path);
            prefill.output = Some(a.to);
            prefill.action = Some(Action::ExtractFiles);
            prefill.overwrite = a.overwrite;
        }
        Command::Extract(a) => {
            prefill.source = Some(a.src);
            prefill.output = Some(a.output);
            prefill.action = Some(Action::ExtractAudio);
            prefill.track = Some(a.track);
            prefill.raw = a.raw;
            prefill.overwrite = true;
        }
        Command::Info(a) => {
            prefill.source = Some(a.path);
        }
        Command::List(a) => {
            prefill.source = Some(a.path);
        }
        Command::Check(a) => {
            prefill.source = Some(a.path);
        }
    }
    Ok(prefill)
}

#[cfg(windows)]
fn attach_parent_console() {
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::os::windows::io::AsRawHandle;

    type Handle = *mut c_void;
    const ATTACH_PARENT_PROCESS: u32 = 0xffff_ffff;
    const STD_OUTPUT_HANDLE: u32 = 0xffff_fff5;
    const STD_ERROR_HANDLE: u32 = 0xffff_fff4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn SetStdHandle(which: u32, handle: Handle) -> i32;
    }

    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } == 0 {
        return;
    }
    for (which, name) in [
        (STD_OUTPUT_HANDLE, "CONOUT$"),
        (STD_ERROR_HANDLE, "CONOUT$"),
    ] {
        let Ok(file) = OpenOptions::new().write(true).open(name) else {
            continue;
        };
        unsafe {
            SetStdHandle(which, file.as_raw_handle().cast());
        }
        std::mem::forget(file);
    }
}

fn gui_main(prefill: Prefill) -> eframe::Result<()> {
    let config = Config::load();
    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id("discforge")
        .with_inner_size([1100.0, 760.0])
        .with_min_inner_size([900.0, 620.0]);
    if let Some(position) = config.window_position {
        viewport = viewport.with_position(position);
    }
    if let Some(icon) = app_icon_data() {
        viewport = viewport.with_icon(icon);
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DISPLAY").is_some() {
            options.event_loop_builder = Some(Box::new(|builder| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                builder.with_x11();
            }));
        }
    }
    eframe::run_native(
        "discforge",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc, prefill)))),
    )
}

fn main() -> eframe::Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let gui_flag = args.iter().any(|a| a == "--gui");
    if args.is_empty() || gui_flag {
        let cleaned: Vec<OsString> = args
            .iter()
            .filter(|a| a.as_os_str() != "--gui")
            .cloned()
            .collect();
        let prefill = match prefill_from_args(&cleaned) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        };
        return gui_main(prefill);
    }
    #[cfg(windows)]
    attach_parent_console();
    let code =
        discforge_cli::run_from_env_with(std::iter::once(OsString::from("discforge")).chain(args));
    std::process::exit(code);
}

#[cfg(target_os = "linux")]
fn x11_window(cc: &eframe::CreationContext<'_>) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Xlib(handle) => Some(handle.window as u32),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn x11_frame_top(window: u32) -> Option<i32> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let (conn, _) = x11rb::connect(None).ok()?;
    let atom = conn
        .intern_atom(false, b"_NET_FRAME_EXTENTS")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let property = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let values: Vec<u32> = property.value32()?.collect();
    // _NET_FRAME_EXTENTS = left, right, top, bottom
    values.get(2).map(|value| *value as i32)
}

fn app_icon_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let (width, height, rgba) = render_app_icon().ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
    Some(ctx.load_texture("discforge-header-icon", image, egui::TextureOptions::LINEAR))
}

fn app_icon_data() -> Option<egui::IconData> {
    let (width, height, rgba) = render_app_icon().ok()?;
    Some(egui::IconData {
        rgba,
        width: width as u32,
        height: height as u32,
    })
}

fn render_app_icon() -> Result<(usize, usize, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(APP_ICON_PNG));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| "icon PNG has no output size".to_string())?;
    let mut buffer = vec![0; buffer_size];
    let info = reader.next_frame(&mut buffer).map_err(|e| e.to_string())?;
    if info.color_type != png::ColorType::Rgba {
        return Err(format!("icon PNG is {:?}, expected RGBA", info.color_type));
    }
    buffer.truncate(info.buffer_size());
    Ok((info.width as usize, info.height as usize, buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn positional_gui_prefill_works_without_a_subcommand() {
        let p = prefill_from_args(&args(&[
            "in.cue",
            "out.chd",
            "--allow-lossy",
            "--overwrite",
        ]))
        .unwrap();
        assert_eq!(p.action, None);
        assert_eq!(p.target, Some(Target::Chd));
        assert_eq!(p.source.unwrap(), PathBuf::from("in.cue"));
        assert_eq!(p.output.unwrap(), PathBuf::from("out.chd"));
        assert!(p.allow_lossy);
        assert!(p.overwrite);

        let p = prefill_from_args(&args(&[
            "in.iso",
            "files",
            "--action",
            "extract-files",
            "--zip",
        ]))
        .unwrap();
        assert_eq!(p.action, Some(Action::ExtractFiles));
        assert!(p.zip_output);
    }

    #[test]
    fn gui_prefill_accepts_flexible_convert_paths() {
        let p = prefill_from_args(&args(&["convert", "in.cue", "out.iso", "--overwrite"])).unwrap();
        assert_eq!(p.source.unwrap(), PathBuf::from("in.cue"));
        assert_eq!(p.output.unwrap(), PathBuf::from("out.iso"));
        assert!(p.overwrite);

        let p = prefill_from_args(&args(&["in.cue", "--to", "iso", "--overwrite"])).unwrap();
        assert_eq!(p.output.unwrap(), PathBuf::from("in.iso"));
        assert_eq!(p.target, Some(Target::Iso));

        let p = prefill_from_args(&args(&["convert", "in.cue", "--to", "iso"])).unwrap();
        assert_eq!(p.output.unwrap(), PathBuf::from("in.iso"));
    }

    #[test]
    fn prefill_convert_infers_chd_and_flags() {
        let p = prefill_from_args(&args(&[
            "convert",
            "in.cue",
            "-o",
            "out.chd",
            "--allow-lossy",
            "--overwrite",
        ]))
        .unwrap();
        assert_eq!(p.action, Some(Action::Convert));
        assert_eq!(p.target, Some(Target::Chd));
        assert_eq!(p.source.unwrap(), PathBuf::from("in.cue"));
        assert_eq!(p.output.unwrap(), PathBuf::from("out.chd"));
        assert!(p.allow_lossy);
        assert!(p.overwrite);
    }

    #[test]
    fn prefill_extract_files_and_audio() {
        let p = prefill_from_args(&args(&[
            "extract-files",
            "in.iso",
            "--to",
            "files",
            "--overwrite",
        ]))
        .unwrap();
        assert_eq!(p.action, Some(Action::ExtractFiles));
        assert_eq!(p.output.unwrap(), PathBuf::from("files"));
        assert!(p.overwrite);

        let p = prefill_from_args(&args(&[
            "extract",
            "in.nrg",
            "--track",
            "2",
            "-o",
            "track02.wav",
        ]))
        .unwrap();
        assert_eq!(p.action, Some(Action::ExtractAudio));
        assert_eq!(p.track, Some(2));
        assert_eq!(p.output.unwrap(), PathBuf::from("track02.wav"));
    }
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn embedded_app_icon_decodes() {
        let (width, height, rgba) = super::render_app_icon().unwrap();
        assert_eq!((width, height), (256, 256));
        assert_eq!(rgba.len(), 256 * 256 * 4);
    }
}
