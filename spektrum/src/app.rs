//! Platform-agnostic application core shared by the Linux (PipeWire) and
//! Windows (cpal) live spectrogram window. Platform backends implement
//! `Platform` in `linux.rs` / `windows.rs`.
use crate::Args;
use spektrum::dev::{effective_spectrogram_history, SpectrogramDevConfig};
use spektrum::settings::{DspSlider, SettingsMessage, SettingsState, SourceSettings};
use spektrum::source::{spawn_dsp_thread, DspCommand, RetargetFn, SourceSlot};
use spektrum_core::{overlay, profiles, resolve_colormap, sample_ring_pair, spectrum_output_bins, SampleRingProducer, SpectrumConfig};
use iced::widget::{container, stack};
use iced::widget::shader::Shader;
use iced::{Element, Event, Length, Subscription, Task};
use iced::keyboard;
use iced::mouse;
use std::collections::{HashMap, VecDeque};
use std::marker::PhantomData;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_SOURCES: usize = 4;

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    WindowEvent(Event),
    Settings(SettingsMessage),
    #[cfg(target_os = "linux")]
    Ipc(Vec<SettingsMessage>),
}

/// Handle keeping a backend capture referenced. `retarget` moves the running
/// capture to another target.
pub struct CaptureHandle {
    pub _join: std::thread::JoinHandle<()>,
    pub retarget: RetargetFn,
}

pub trait Platform: 'static {
    /// (label, backend target) pairs for the source pick list.
    fn audio_sources() -> Vec<(String, String)>;
    /// Fallback capture target for system audio output.
    fn default_output_target() -> Option<String>;
    /// Fallback capture target for mic/line input.
    fn default_input_target() -> Option<String>;
    /// Display label for a target not present in `audio_sources()`.
    fn source_label(index: usize, target: &str) -> String;
    /// Spawn audio capture writing into `producer`.
    fn spawn_capture(id: usize, target: &str, producer: SampleRingProducer) -> CaptureHandle;
    /// Whether a fresh capture must be explicitly retargeted after spawn.
    /// PipeWire AUTOCONNECT lands the stream on the default source regardless
    /// of target.object; cpal opens the requested device directly.
    const RETARGET_AFTER_SPAWN: bool;
    fn ipc_receiver() -> Option<Arc<Mutex<mpsc::Receiver<SettingsMessage>>>> {
        None
    }
    fn extra_subscription() -> Subscription<Message>;
}

pub struct App<P: Platform> {
    sources: Vec<SourceSlot>,
    settings: SettingsState,
    args: Args,
    spectrum: SpectrumConfig,
    fullscreen: bool,
    last_click: Option<Instant>,
    colormaps: Vec<String>,
    profiles: Vec<String>,
    dsp_settings: Vec<String>,
    overlays: Vec<String>,
    source_list: Vec<String>,
    source_targets: HashMap<String, String>,
    _capture_handles: Vec<CaptureHandle>,
    ipc_rx: Option<Arc<Mutex<mpsc::Receiver<SettingsMessage>>>>,
    config_dirty: bool,
    last_session_save: Instant,
    _platform: PhantomData<P>,
}

impl<P: Platform> App<P> {
    pub fn bootstrap(args: Args) -> Self {
        let profile = initial_profile(&args);
        let mut spectrum = profile.dsp.clone();
        apply_spectrum_overrides(&args, &mut spectrum);
        let img = profile.image.as_ref();
        let colormap_name = args.colormap.as_deref()
            .unwrap_or(&profile.colors.colormap);
        let contrast = args.contrast.unwrap_or(profile.colors.contrast);
        let saturation = args.saturation.unwrap_or(profile.colors.saturation);

        let rtl = if args.legacy_vertical_scroll { false } else { img.is_none_or(|i| i.scroll_right_to_left) };
        let history = effective_spectrogram_history(args.history);
        let capture_target = args.target_object.first().cloned()
            .or_else(|| profile.audio.source.clone())
            .or_else(P::default_output_target)
            .or_else(P::default_input_target);
        let mut source_targets = HashMap::new();
        let mut source_list = Vec::new();
        for (label, target) in P::audio_sources() {
            source_targets.insert(label.clone(), target);
            source_list.push(label);
        }
        let source_label_str = capture_target.as_deref()
            .and_then(|target| source_targets.iter().find_map(|(label, value)| (value == target).then(|| label.clone())))
            .unwrap_or_else(|| {
                let target = capture_target.clone().unwrap_or_else(|| "default input".to_string());
                let label = P::source_label(source_list.len(), &target);
                source_targets.insert(label.clone(), target);
                source_list.push(label.clone());
                label
            });

        let dev = SpectrogramDevConfig { scroll_right_to_left: rtl };
        let debug_profile = args.debug_profile;

        let first_target = capture_target.clone().unwrap_or_else(|| {
            source_targets.get(&source_label_str).cloned().unwrap_or_default()
        });
        let (mut slot, handle) = create_source_slot::<P>(
            0,
            first_target,
            &spectrum,
            colormap_name,
            contrast,
            saturation,
            1.0,
            spectrum.amplitude_gamma,
            history,
            dev,
            debug_profile,
        );
        if P::RETARGET_AFTER_SPAWN {
            if let Some(target) = &capture_target {
                let target = target.clone();
                let retarget = slot.retarget.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if retarget(&target).is_ok() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    eprintln!("failed to select startup audio source '{target}'");
                });
            }
        }

        let overlay_name = args.overlay.as_deref().unwrap_or(&profile.colors.overlay);
        let (overlay_lines, overlay_color, overlay_opacity, overlay_thickness) =
            compute_overlay(overlay_name, &spectrum, 0);
        slot.prog.overlay_lines = overlay_lines;
        slot.prog.overlay_color = overlay_color;
        slot.prog.overlay_opacity = overlay_opacity;
        slot.prog.overlay_thickness = overlay_thickness;

        let mut sources = vec![slot];
        let mut capture_handles = vec![handle];

        for (i, extra_target) in args.target_object.iter().skip(1).enumerate() {
            let id = i + 1;
            if id >= MAX_SOURCES { break; }
            let (extra_slot, extra_handle) = create_source_slot::<P>(
                id,
                extra_target.clone(),
                &spectrum,
                "magma",
                1.0,
                1.0,
                0.5,
                spectrum.amplitude_gamma,
                history,
                dev,
                debug_profile,
            );
            sources.push(extra_slot);
            capture_handles.push(extra_handle);
        }

        let profile_name = args.config.as_ref()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .or(args.profile.clone())
            .unwrap_or_else(|| "high_quality".to_string());

        let colormaps = spektrum_core::all_colormap_names();
        let profiles = list_profile_names();
        let dsp_settings = list_dsp_settings_names();
        let overlays = list_overlay_names();

        let mut settings = SettingsState::new(
            true,
            contrast,
            saturation,
            colormap_name,
            profile_name,
            "default",
            overlay_name.to_string(),
            source_label_str,
            &spectrum,
            history as f32,
        );
        sync_source_settings(&sources, &source_targets, &mut settings);

        Self {
            sources,
            settings,
            args,
            spectrum,
            fullscreen: false,
            last_click: None,
            colormaps,
            profiles,
            dsp_settings,
            overlays,
            source_list,
            source_targets,
            _capture_handles: capture_handles,
            ipc_rx: P::ipc_receiver(),
            config_dirty: false,
            last_session_save: Instant::now(),
            _platform: PhantomData,
        }
    }
}

fn create_source_slot<P: Platform>(
    id: usize,
    target: String,
    spectrum: &SpectrumConfig,
    colormap_name: &str,
    contrast: f32,
    saturation: f32,
    opacity: f32,
    amplitude_gamma: f32,
    history: u32,
    dev: SpectrogramDevConfig,
    debug_profile: bool,
) -> (SourceSlot, CaptureHandle) {
    let colormap = resolve_colormap(colormap_name).unwrap_or_else(|error| {
        eprintln!("{error}; using default colormap");
        spektrum_core::default_colormap()
    });
    let colormap_lut = Arc::new(colormap.build_lut_rgba(256));

    let pending_spectra = Arc::new(Mutex::new(VecDeque::new()));
    let pending_w = pending_spectra.clone();
    let (producer, consumer) = sample_ring_pair((spectrum.sample_rate as usize) * 2);
    let handle = P::spawn_capture(id, &target, producer);
    let retarget = handle.retarget.clone();

    let (restart_tx, restart_rx) = mpsc::channel::<DspCommand>();
    let initial_cfg = spectrum.clone();
    let consumer = std::sync::Mutex::new(consumer);
    spawn_dsp_thread(
        pending_w,
        restart_rx,
        initial_cfg,
        history,
        debug_profile,
        move |scratch| {
            let mut consumer = consumer.lock().unwrap();
            consumer.pop_into(scratch)
        },
    );

    let label = format!("Source {}", id + 1);
    let prog = spektrum::spectrogram::SpectrogramProgram {
        pending_spectra,
        bins: spectrum_output_bins(spectrum) as u32,
        min_history: history,
        paused: false,
        dev,
        colormap_lut,
        contrast,
        saturation,
        debug_profile,
        overlay_lines: Vec::new(),
        overlay_color: [0.9, 0.9, 0.9],
        overlay_opacity: 0.0,
        overlay_thickness: 0.003,
        opacity,
    };

    let slot = SourceSlot {
        id,
        label,
        target,
        pending_spectra: prog.pending_spectra.clone(),
        restart_tx,
        retarget,
        prog,
        opacity,
        colormap_name: colormap_name.to_string(),
        amplitude_gamma,
    };

    (slot, handle)
}

fn initial_profile(args: &Args) -> profiles::Profile {
    if let Some(path) = &args.config {
        profiles::load_profile(path).unwrap_or_else(|e| {
            eprintln!("failed to load config '{}': {e}; using default", path.display());
            profiles::builtin_profile("high_quality").unwrap()
        })
    } else if let Some(name) = &args.profile {
        profiles::resolve_profile(name).unwrap_or_else(|e| {
            eprintln!("{}. Available: {:?}; using default", e, profiles::list_profile_names());
            profiles::builtin_profile("high_quality").unwrap()
        })
    } else if let Some(session) = profiles::load_session_config() {
        eprintln!("[session] restored config from {}", profiles::session_config_path().display());
        session
    } else {
        profiles::builtin_profile("high_quality").unwrap()
    }
}

fn load_profile_by_name(name: &str) -> Option<profiles::Profile> {
    profiles::resolve_profile(name).ok()
}

fn list_profile_names() -> Vec<String> {
    profiles::list_profile_names()
}

fn list_dsp_settings_names() -> Vec<String> {
    let mut names = profiles::list_dsp_settings_names();
    names.push("custom".to_string());
    names
}

fn list_overlay_names() -> Vec<String> {
    let mut names = vec!["none".to_string()];
    names.extend(overlay::builtin_overlay_names());
    names
}

fn apply_spectrum_overrides(args: &Args, spectrum: &mut SpectrumConfig) {
    if let Some(v) = args.log_bins { spectrum.log_bins = v; }
    if let Some(v) = args.window { spectrum.window_size = v; }
    if let Some(v) = args.hop { spectrum.hop_size = v; }
    if let Some(v) = args.sample_rate { spectrum.sample_rate = v; }
    if let Some(ref v) = args.window_fn {
        spectrum.window_fn = match v.to_lowercase().as_str() {
            "hann" => spektrum_core::WindowFunction::Hann,
            "hamming" => spektrum_core::WindowFunction::Hamming,
            "blackman" => spektrum_core::WindowFunction::Blackman,
            "blackman-harris" => spektrum_core::WindowFunction::BlackmanHarris,
            other => panic!("unknown window function '{}'", other),
        };
    }
    if let Some(ref v) = args.band_agg {
        spectrum.band_aggregation = match v.to_lowercase().as_str() {
            "nearest" => spektrum_core::BandAggregation::Nearest,
            "triangular" => spektrum_core::BandAggregation::Triangular,
            other => panic!("unknown band aggregation '{}'", other),
        };
    }
    if let Some(v) = args.f_min { spectrum.f_min_hz = v; }
    if let Some(v) = args.f_max { spectrum.f_max_hz = v; }
    if let Some(v) = args.db_floor { spectrum.db_floor = v; }
    if let Some(v) = args.db_ceil { spectrum.db_ceil = v; }
    if let Some(v) = args.smoothing { spectrum.freq_smoothing_sigma = v; }
    if let Some(v) = args.gamma { spectrum.amplitude_gamma = v; }
    if let Some(v) = args.temporal_alpha { spectrum.temporal_alpha = v; }
    if let Some(v) = args.peak_decay { spectrum.peak_hold_decay = v; }
    if let Some(ref v) = args.weighting {
        spectrum.weighting = match v.to_lowercase().as_str() {
            "none" => spektrum_core::Weighting::None,
            "a" => spektrum_core::Weighting::A,
            "c" => spektrum_core::Weighting::C,
            other => panic!("unknown weighting '{}'", other),
        };
    }
    if let Some(ref v) = args.transform {
        spectrum.transform = match v.to_lowercase().as_str() {
            "stft" => spektrum_core::Transform::Stft,
            "cqt" => spektrum_core::Transform::Cqt,
            other => panic!("unknown transform '{}'", other),
        };
    }
    if let Some(v) = args.cqt_bpo { spectrum.cqt_bins_per_octave = v; }
    if let Some(v) = args.freq_scale_exp { spectrum.freq_scale_exp = v; }
    if args.centered { spectrum.centered = true; }
}

fn compute_overlay(name_or_path: &str, spectrum: &SpectrumConfig, semitone_shift: i32) -> (Vec<f32>, [f32; 3], f32, f32) {
    if name_or_path.is_empty() || name_or_path == "none" {
        return (Vec::new(), [0.9, 0.9, 0.9], 0.0, 0.003);
    }
    let cfg = match overlay::load_overlay(name_or_path) {
        Some(c) => c,
        None => return (Vec::new(), [0.9, 0.9, 0.9], 0.0, 0.003),
    };
    let shift_ratio = 2.0f32.powf(semitone_shift as f32 / 12.0);
    let f_min = spectrum.f_min_hz;
    let f_max = spectrum.f_max_hz;
    let exp = spectrum.freq_scale_exp.max(0.1);
    let log_range = (f_max / f_min).ln();
    let lines: Vec<f32> = cfg.lines.iter()
        .map(|l| l.freq * shift_ratio)
        .filter(|freq| *freq >= f_min && *freq <= f_max)
        .map(|freq| {
            let t = (freq / f_min).ln() / log_range;
            let bin_pos = t.powf(1.0 / exp);
            1.0 - bin_pos
        })
        .collect();
    let color = [cfg.color[0] as f32 / 255.0, cfg.color[1] as f32 / 255.0, cfg.color[2] as f32 / 255.0];
    (lines, color, cfg.opacity, cfg.thickness)
}

fn apply_profile<P: Platform>(app: &mut App<P>, name: &str) {
    let Some(profile) = load_profile_by_name(name) else { return; };
    let mut spectrum = profile.dsp.clone();
    apply_spectrum_overrides(&app.args, &mut spectrum);
    spectrum.sample_rate = app.spectrum.sample_rate;

    let img = profile.image.as_ref();
    let rtl = if app.args.legacy_vertical_scroll { false } else { img.is_none_or(|i| i.scroll_right_to_left) };
    let history = profile.history.unwrap_or(app.settings.history.max(1.0) as u32).max(1);
    let dev = SpectrogramDevConfig { scroll_right_to_left: rtl };
    let debug_profile = app.sources.first().map_or(app.args.debug_profile, |s| s.prog.debug_profile);

    if !profile.sources.is_empty() {
        while !app.sources.is_empty() {
            app.sources.pop();
            app._capture_handles.pop();
        }
        let default_output = P::default_output_target().unwrap_or_default();
        let default_input = P::default_input_target().unwrap_or_default();
        let n = profile.sources.len().min(MAX_SOURCES);
        for (i, sc) in profile.sources.iter().take(n).enumerate() {
            let target = if app.args.target_object.is_empty() {
                match sc.source.as_deref() {
                    Some(s) => s.to_string(),
                    None => {
                        if i == 0 { default_output.clone() }
                        else { default_input.clone() }
                    }
                }
            } else {
                app.args.target_object.get(i).cloned().unwrap_or_default()
            };
            let (slot, handle) = create_source_slot::<P>(
                i,
                target.clone(),
                &spectrum,
                &sc.colormap,
                sc.contrast,
                sc.saturation,
                sc.opacity,
                sc.amplitude_gamma,
                history,
                dev,
                debug_profile,
            );

            if P::RETARGET_AFTER_SPAWN && !target.is_empty() {
                let retarget = slot.retarget.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if retarget(&target).is_ok() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    eprintln!("failed to select audio source '{target}' for source {i}");
                });
            }

            app.sources.push(slot);
            app._capture_handles.push(handle);
        }
        app.settings.active_source = 0;
        let first = &profile.sources[0];
        app.settings.contrast = first.contrast;
        app.settings.saturation = first.saturation;
        app.settings.opacity = first.opacity;
        app.settings.amplitude_gamma = first.amplitude_gamma;
        app.settings.colormap = first.colormap.clone();
    } else {
        while app.sources.len() > 1 {
            app.sources.pop();
            app._capture_handles.pop();
        }
        if app.sources.is_empty() {
            return;
        }
        let colormap_name = app.args.colormap.as_deref()
            .unwrap_or(&profile.colors.colormap);
        let contrast = app.args.contrast.unwrap_or(profile.colors.contrast);
        let saturation = app.args.saturation.unwrap_or(profile.colors.saturation);
        let colormap = resolve_colormap(colormap_name).unwrap_or_else(|error| {
            eprintln!("{error}; using default colormap");
            spektrum_core::default_colormap()
        });

        for slot in &app.sources {
            let mut cfg = spectrum.clone();
            cfg.amplitude_gamma = slot.amplitude_gamma;
            slot.restart_dsp(&cfg, history);
        }
        for slot in app.sources.iter_mut() {
            slot.prog.bins = spectrum_output_bins(&spectrum) as u32;
            slot.prog.min_history = history;
            slot.prog.dev.scroll_right_to_left = rtl;
        }
        let active = app.settings.active_source.min(app.sources.len() - 1);
        app.settings.active_source = active;
        if let Some(slot) = app.sources.get_mut(active) {
            slot.prog.contrast = contrast;
            slot.prog.saturation = saturation;
            slot.prog.colormap_lut = Arc::new(colormap.build_lut_rgba(256));
            slot.colormap_name = colormap_name.to_string();
        }
        app.settings.contrast = contrast;
        app.settings.saturation = saturation;
        app.settings.colormap = colormap_name.to_string();
        if app.args.target_object.is_empty() {
            if let Some(source) = profile.audio.source.as_deref() {
                move_capture_to_source::<P>(app, source, active);
            }
        }
    }

    app.spectrum = spectrum;
    app.settings.profile = name.to_string();
    app.settings.dsp_settings = "custom".to_string();
    app.settings.additive_blend = profile.additive_blend;
    app.settings.from_spectrum(&app.spectrum, history as f32);
    let overlay_name = app.args.overlay.clone().unwrap_or_else(|| profile.colors.overlay.clone());
    apply_overlay(app, &overlay_name);
    sync_source_settings(&app.sources, &app.source_targets, &mut app.settings);
    sync_active_source_settings(app);
}

fn sync_source_settings(sources: &[SourceSlot], source_targets: &HashMap<String, String>, settings: &mut SettingsState) {
    settings.sources = sources.iter().map(|slot| {
        let selection = source_targets.iter()
            .find_map(|(label, value)| (value == &slot.target).then(|| label.clone()))
            .unwrap_or_else(|| slot.target.clone());
        SourceSettings {
            label: slot.label.clone(),
            selection,
            contrast: slot.prog.contrast,
            saturation: slot.prog.saturation,
            opacity: slot.opacity,
            gamma: slot.amplitude_gamma,
            colormap: slot.colormap_name.clone(),
        }
    }).collect();
}

fn move_capture_to_source<P: Platform>(app: &mut App<P>, target: &str, source_index: usize) {
    let Some(slot) = app.sources.get(source_index) else { return; };
    match (slot.retarget)(target) {
        Ok(()) => {
            let source = app.source_targets.iter()
                .find_map(|(label, value)| (value == target).then(|| label.clone()))
                .unwrap_or_else(|| {
                    let label = P::source_label(app.source_list.len(), target);
                    app.source_targets.insert(label.clone(), target.to_string());
                    app.source_list.push(label.clone());
                    label
                });
            app.settings.source = source.clone();
            if let Some(s) = app.settings.sources.get_mut(source_index) {
                s.selection = source;
            }
            if let Some(slot) = app.sources.get_mut(source_index) {
                slot.target = target.to_string();
            }
        }
        Err(e) => eprintln!("failed to change audio source: {e}"),
    }
}

fn apply_overlay<P: Platform>(app: &mut App<P>, name: &str) {
    app.settings.overlay = name.to_string();
    app.settings.semitone_shift = 0;
    if name == "none" {
        for slot in app.sources.iter_mut() {
            slot.prog.overlay_lines.clear();
            slot.prog.overlay_opacity = 0.0;
        }
        return;
    }
    let (lines, color, opacity, thickness) = compute_overlay(name, &app.spectrum, app.settings.semitone_shift);
    for slot in app.sources.iter_mut() {
        slot.prog.overlay_lines = lines.clone();
        slot.prog.overlay_color = color;
        slot.prog.overlay_opacity = opacity;
        slot.prog.overlay_thickness = thickness;
    }
}

fn current_profile<P: Platform>(app: &App<P>) -> profiles::Profile {
    let active = app.settings.active_source;
    let slot = app.sources.get(active);
    let sources: Vec<profiles::SourceConfig> = if app.sources.len() > 1 {
        app.sources.iter().map(|s| profiles::SourceConfig {
            source: Some(s.target.clone()),
            colormap: s.colormap_name.clone(),
            contrast: s.prog.contrast,
            saturation: s.prog.saturation,
            opacity: s.prog.opacity,
            amplitude_gamma: s.amplitude_gamma,
        }).collect()
    } else {
        Vec::new()
    };
    profiles::Profile {
        dsp: app.spectrum.clone(),
        colors: profiles::ColorSettings {
            colormap: app.settings.colormap.clone(),
            contrast: app.settings.contrast,
            saturation: app.settings.saturation,
            overlay: app.settings.overlay.clone(),
        },
        audio: profiles::AudioSettings {
            source: app.source_targets.get(&app.settings.source).cloned(),
        },
        image: Some(profiles::ProfileImage {
            width: 800,
            height: 800,
            scroll_right_to_left: slot.map_or(true, |s| s.prog.dev.scroll_right_to_left),
        }),
        history: slot.map(|s| s.prog.min_history),
        sources,
        additive_blend: app.settings.additive_blend,
    }
}

fn refresh_libraries<P: Platform>(app: &mut App<P>) {
    app.profiles = list_profile_names();
    app.dsp_settings = list_dsp_settings_names();
    app.colormaps = spektrum_core::all_colormap_names();
}

fn apply_dsp_settings<P: Platform>(app: &mut App<P>, name: &str) {
    if name == "custom" {
        app.settings.dsp_settings = name.to_string();
        return;
    }
    let Ok(mut spectrum) = profiles::resolve_dsp_settings(name) else { return; };
    apply_spectrum_overrides(&app.args, &mut spectrum);
    spectrum.sample_rate = app.spectrum.sample_rate;
    app.spectrum = spectrum;
    let history = app.sources.first().map_or(1, |s| s.prog.min_history);
    app.settings.from_spectrum(&app.spectrum, history as f32);
    app.settings.dsp_settings = name.to_string();
    restart_dsp(app);
}

fn apply_colormap<P: Platform>(app: &mut App<P>, name: &str) {
    if let Ok(cm) = resolve_colormap(name) {
        let lut = Arc::new(cm.build_lut_rgba(256));
        let active = app.settings.active_source;
        if let Some(slot) = app.sources.get_mut(active) {
            slot.update_colormap(lut, name);
        }
        app.settings.colormap = name.to_string();
        if let Some(s) = app.settings.sources.get_mut(active) {
            s.colormap = name.to_string();
        }
    }
}

fn apply_colormap_for<P: Platform>(app: &mut App<P>, idx: usize, name: &str) {
    if let Ok(cm) = resolve_colormap(name) {
        let lut = Arc::new(cm.build_lut_rgba(256));
        if let Some(slot) = app.sources.get_mut(idx) {
            slot.update_colormap(lut, name);
        }
        if let Some(s) = app.settings.sources.get_mut(idx) {
            s.colormap = name.to_string();
        }
        if idx == app.settings.active_source {
            app.settings.colormap = name.to_string();
        }
    }
}

fn apply_colormap_stops<P: Platform>(app: &mut App<P>, name: &str, stops: &[(f32, f32, f32, f32)]) {
    let mut sorted = stops.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let colormap = spektrum_core::Colormap::new(name, sorted);
    let lut = Arc::new(colormap.build_lut_rgba(256));
    let active = app.settings.active_source;
    if let Some(slot) = app.sources.get_mut(active) {
        slot.prog.colormap_lut = lut;
        slot.colormap_name = name.to_string();
    }
}

fn apply_edited_colormap<P: Platform>(app: &mut App<P>) {
    if app.settings.colormap_stops.len() < 2 {
        return;
    }
    let mut stops = app.settings.colormap_stops.clone();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let colormap = spektrum_core::Colormap::new(&app.settings.colormap, stops);
    let lut = Arc::new(colormap.build_lut_rgba(256));
    let active = app.settings.active_source;
    if let Some(slot) = app.sources.get_mut(active) {
        slot.prog.colormap_lut = lut;
    }
}

fn apply_advanced<P: Platform>(app: &mut App<P>, field: DspSlider) {
    app.settings.dsp_settings = "custom".to_string();
    if field == DspSlider::History {
        let history = app.settings.history.max(1.0) as u32;
        for slot in &mut app.sources {
            slot.prog.min_history = history;
            slot.set_history(history);
        }
        return;
    }

    if field == DspSlider::Gamma {
        let gamma = app.settings.amplitude_gamma;
        let active = app.settings.active_source;
        if let Some(slot) = app.sources.get_mut(active) {
            slot.amplitude_gamma = gamma;
            let mut cfg = app.spectrum.clone();
            cfg.amplitude_gamma = gamma;
            slot.update_runtime(&cfg);
        }
        return;
    }

    let mut new = app.spectrum.clone();
    copy_spectrum_field(&mut new, &app.settings.advanced, field);
    app.spectrum = new;

    if field.is_runtime() {
        for slot in &app.sources {
            let mut cfg = app.spectrum.clone();
            cfg.amplitude_gamma = slot.amplitude_gamma;
            slot.update_runtime(&cfg);
        }
    } else {
        let history = app.sources.first().map_or(1, |s| s.prog.min_history);
        for slot in &mut app.sources {
            let mut cfg = app.spectrum.clone();
            cfg.amplitude_gamma = slot.amplitude_gamma;
            slot.restart_dsp(&cfg, history);
            slot.prog.bins = spectrum_output_bins(&app.spectrum) as u32;
        }
    }

    if app.settings.overlay != "none" {
        let (lines, color, opacity, thickness) = compute_overlay(&app.settings.overlay, &app.spectrum, app.settings.semitone_shift);
        for slot in app.sources.iter_mut() {
            slot.prog.overlay_lines = lines.clone();
            slot.prog.overlay_color = color;
            slot.prog.overlay_opacity = opacity;
            slot.prog.overlay_thickness = thickness;
        }
    }
}

fn copy_spectrum_field(dst: &mut SpectrumConfig, src: &SpectrumConfig, field: DspSlider) {
    match field {
        DspSlider::WindowSize => dst.window_size = src.window_size,
        DspSlider::HopSize => dst.hop_size = src.hop_size,
        DspSlider::LogBins => dst.log_bins = src.log_bins,
        DspSlider::FMin => dst.f_min_hz = src.f_min_hz,
        DspSlider::FMax => dst.f_max_hz = src.f_max_hz,
        DspSlider::DbFloor => dst.db_floor = src.db_floor,
        DspSlider::DbCeil => dst.db_ceil = src.db_ceil,
        DspSlider::Smoothing => dst.freq_smoothing_sigma = src.freq_smoothing_sigma,
        DspSlider::Gamma => dst.amplitude_gamma = src.amplitude_gamma,
        DspSlider::TemporalAlpha => dst.temporal_alpha = src.temporal_alpha,
        DspSlider::PeakDecay => dst.peak_hold_decay = src.peak_hold_decay,
        DspSlider::CqtBins => dst.cqt_bins_per_octave = src.cqt_bins_per_octave,
        DspSlider::FreqScaleExp => dst.freq_scale_exp = src.freq_scale_exp,
        DspSlider::History => {}
    }
}

fn restart_dsp<P: Platform>(app: &mut App<P>) {
    let history = app.sources.first().map_or(1, |s| s.prog.min_history);
    for slot in &app.sources {
        let mut cfg = app.spectrum.clone();
        cfg.amplitude_gamma = slot.amplitude_gamma;
        slot.restart_dsp(&cfg, history);
    }
    for slot in app.sources.iter_mut() {
        slot.prog.bins = spectrum_output_bins(&app.spectrum) as u32;
    }
    let overlay = app.settings.overlay.clone();
    apply_overlay(app, &overlay);
}

fn sync_active_source_settings<P: Platform>(app: &mut App<P>) {
    let active = app.settings.active_source;
    if let Some(slot) = app.sources.get(active) {
        app.settings.contrast = slot.prog.contrast;
        app.settings.saturation = slot.prog.saturation;
        app.settings.opacity = slot.opacity;
        app.settings.colormap = slot.colormap_name.clone();
        app.settings.amplitude_gamma = slot.amplitude_gamma;
        let target_label = app.source_targets.iter()
            .find_map(|(label, value)| (value == &slot.target).then(|| label.clone()))
            .unwrap_or_else(|| slot.target.clone());
        app.settings.source = target_label.clone();
        if let Some(s) = app.settings.sources.get_mut(active) {
            s.selection = target_label;
        }
    }
}

pub fn update<P: Platform>(app: &mut App<P>, message: Message) -> Task<Message> {
    match message {
        Message::Tick => {
            if app.config_dirty && app.last_session_save.elapsed() > Duration::from_secs(2) {
                let profile = current_profile(app);
                if let Err(e) = profiles::save_session_config(&profile) {
                    eprintln!("[session] failed to save config: {e}");
                }
                app.config_dirty = false;
                app.last_session_save = Instant::now();
            }
            Task::none()
        }
        Message::WindowEvent(Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) => {
            let now = Instant::now();
            if let Some(prev) = app.last_click {
                if now.duration_since(prev) < Duration::from_millis(400) {
                    app.fullscreen = !app.fullscreen;
                    let mode = if app.fullscreen {
                        iced::window::Mode::Fullscreen
                    } else {
                        iced::window::Mode::Windowed
                    };
                    app.last_click = None;
                    return iced::window::latest()
                        .and_then(move |id| iced::window::set_mode(id, mode));
                }
            }
            app.last_click = Some(now);
            Task::none()
        }
        Message::WindowEvent(Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))) => {
            app.settings.toggle();
            Task::none()
        }
        Message::WindowEvent(Event::Keyboard(keyboard::Event::KeyPressed { key, .. })) => {
            match key {
                keyboard::Key::Character(c) if c == "m" || c == "M" => {
                    app.settings.toggle();
                }
                keyboard::Key::Named(keyboard::key::Named::Escape) => {
                    app.settings.close();
                }
                keyboard::Key::Named(keyboard::key::Named::Space) => {
                    let paused = app.sources.first().map_or(false, |s| s.prog.paused);
                    let new_paused = !paused;
                    for slot in &mut app.sources {
                        slot.prog.paused = new_paused;
                        slot.prog.pending_spectra.lock().unwrap().clear();
                        slot.set_paused(new_paused);
                    }
                }
                _ => {}
            }
            Task::none()
        }
        Message::WindowEvent(_) => Task::none(),
        Message::Settings(msg) => {
            match msg {
                SettingsMessage::Toggle => app.settings.toggle(),
                SettingsMessage::Close => app.settings.close(),
                SettingsMessage::SetContrast(v) => {
                    let active = app.settings.active_source;
                    if let Some(slot) = app.sources.get_mut(active) {
                        slot.update_contrast(v);
                    }
                    app.settings.contrast = v;
                }
                SettingsMessage::SetSaturation(v) => {
                    let active = app.settings.active_source;
                    if let Some(slot) = app.sources.get_mut(active) {
                        slot.update_saturation(v);
                    }
                    app.settings.saturation = v;
                }
                SettingsMessage::SetOpacity(v) => {
                    let active = app.settings.active_source;
                    if let Some(slot) = app.sources.get_mut(active) {
                        slot.update_opacity(v);
                    }
                    app.settings.opacity = v;
                }
                SettingsMessage::SetAmplitudeGamma(v) => {
                    let active = app.settings.active_source;
                    if let Some(slot) = app.sources.get_mut(active) {
                        slot.amplitude_gamma = v;
                        let mut cfg = app.spectrum.clone();
                        cfg.amplitude_gamma = v;
                        slot.update_runtime(&cfg);
                    }
                    app.settings.amplitude_gamma = v;
                }
                SettingsMessage::SetColormap(name) => apply_colormap(app, &name),
                SettingsMessage::SetColormapStops(name, stops) => {
                    if stops.len() < 2 {
                        return Task::none();
                    }
                    app.settings.colormap = name.clone();
                    app.settings.colormap_stops = stops.clone();
                    apply_colormap_stops(app, &name, &stops);
                }
                SettingsMessage::SaveColormapStops(name, stops) => {
                    if stops.len() < 2 {
                        return Task::none();
                    }
                    let colormap = spektrum_core::Colormap::new(&name, stops.clone());
                    match spektrum_core::colormap::save_user_colormap(&name, &colormap) {
                        Ok(()) => {
                            app.settings.colormap = name.clone();
                            app.settings.colormap_stops = stops.clone();
                            apply_colormap_stops(app, &name, &stops);
                            refresh_libraries(app);
                        }
                        Err(e) => eprintln!("[ipc] failed to save colormap: {e}"),
                    }
                }
                SettingsMessage::SetProfile(name) => apply_profile(app, &name),
                SettingsMessage::SetDspSettings(name) => apply_dsp_settings(app, &name),
                SettingsMessage::SetOverlay(name) => apply_overlay(app, &name),
                SettingsMessage::OverlayShift(delta) => {
                    app.settings.semitone_shift += delta;
                    if app.settings.overlay != "none" {
                        let (lines, color, opacity, thickness) = compute_overlay(&app.settings.overlay, &app.spectrum, app.settings.semitone_shift);
                        for slot in app.sources.iter_mut() {
                            slot.prog.overlay_lines = lines.clone();
                            slot.prog.overlay_color = color;
                            slot.prog.overlay_opacity = opacity;
                            slot.prog.overlay_thickness = thickness;
                        }
                    }
                }
                SettingsMessage::OpenManager(manager) => {
                    app.settings.library_name.clear();
                    if matches!(manager, spektrum::settings::LibraryManager::Colormaps) {
                        app.settings.colormap_stops = resolve_colormap(&app.settings.colormap)
                            .map(|map| map.stops().to_vec())
                            .unwrap_or_default();
                    }
                    app.settings.manager = Some(manager);
                }
                SettingsMessage::CloseManager => { app.settings.manager = None; app.settings.error_msg = None; }
                SettingsMessage::SetLibraryName(name) => { app.settings.library_name = name; app.settings.error_msg = None; }
                SettingsMessage::SaveProfile => {
                    let name = if app.settings.library_name.trim().is_empty() {
                        app.settings.profile.clone()
                    } else {
                        app.settings.library_name.trim().to_string()
                    };
                    if let Err(e) = profiles::save_user_profile(&name, &current_profile(app)) {
                        app.settings.error_msg = Some(format!("{e}"));
                    } else {
                        app.settings.profile = name;
                        app.settings.library_name.clear();
                        refresh_libraries(app);
                    }
                }
                SettingsMessage::DeleteProfile => {
                    let name = app.settings.profile.clone();
                    match profiles::delete_user_profile(&name) {
                        Ok(()) => {
                            app.settings.profile = "high_quality".to_string();
                            refresh_libraries(app);
                        }
                        Err(e) => eprintln!("failed to delete profile: {e}"),
                    }
                }
                SettingsMessage::SaveDspSettings => {
                    let name = if app.settings.library_name.trim().is_empty() {
                        app.settings.dsp_settings.clone()
                    } else {
                        app.settings.library_name.trim().to_string()
                    };
                    if let Err(e) = profiles::save_user_dsp_settings(&name, &app.spectrum) {
                        app.settings.error_msg = Some(format!("{e}"));
                    } else {
                        app.settings.dsp_settings = name;
                        app.settings.library_name.clear();
                        refresh_libraries(app);
                    }
                }
                SettingsMessage::DeleteDspSettings => {
                    let name = app.settings.dsp_settings.clone();
                    match profiles::delete_user_dsp_settings(&name) {
                        Ok(()) => {
                            app.settings.dsp_settings = "custom".to_string();
                            refresh_libraries(app);
                        }
                        Err(e) => eprintln!("failed to delete DSP settings: {e}"),
                    }
                }
                SettingsMessage::SaveColormap => {
                    let name = if app.settings.library_name.trim().is_empty() {
                        app.settings.colormap.clone()
                    } else {
                        app.settings.library_name.trim().to_string()
                    };
                    let colormap = if app.settings.colormap_stops.len() >= 2 {
                        spektrum_core::Colormap::new(&name, app.settings.colormap_stops.clone())
                    } else {
                        match resolve_colormap(&app.settings.colormap) {
                            Ok(colormap) => colormap,
                            Err(e) => {
                                eprintln!("failed to load colormap: {e}");
                                return Task::none();
                            }
                        }
                    };
                    match spektrum_core::colormap::save_user_colormap(&name, &colormap) {
                            Ok(()) => {
                                apply_colormap(app, &name);
                                app.settings.library_name.clear();
                                refresh_libraries(app);
                            }
                            Err(e) => app.settings.error_msg = Some(format!("{e}")),
                    }
                }
                SettingsMessage::SetColorStop(index, component, value) => {
                    if let Some(stop) = app.settings.colormap_stops.get_mut(index) {
                        match component {
                            0 => stop.0 = value.clamp(0.0, 1.0),
                            1 => stop.1 = value.clamp(0.0, 1.0),
                            2 => stop.2 = value.clamp(0.0, 1.0),
                            3 => stop.3 = value.clamp(0.0, 1.0),
                            _ => {}
                        }
                        apply_edited_colormap(app);
                    }
                }
                SettingsMessage::AddColorStop => {
                    app.settings.colormap_stops.push((0.5, 0.5, 0.5, 0.5));
                    app.settings.colormap_stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                    apply_edited_colormap(app);
                }
                SettingsMessage::DeleteColorStop(index) => {
                    if app.settings.colormap_stops.len() > 2 && index < app.settings.colormap_stops.len() {
                        app.settings.colormap_stops.remove(index);
                        apply_edited_colormap(app);
                    }
                }
                SettingsMessage::DeleteColormap => {
                    let name = app.settings.colormap.clone();
                    match spektrum_core::colormap::delete_user_colormap(&name) {
                        Ok(()) => {
                            apply_colormap(app, "magma");
                            refresh_libraries(app);
                        }
                        Err(e) => eprintln!("failed to delete colormap: {e}"),
                    }
                }
                SettingsMessage::SetSource(source) => {
                    let Some(target) = app.source_targets.get(&source).cloned() else {
                        return Task::none();
                    };
                    let active = app.settings.active_source;
                    move_capture_to_source::<P>(app, &target, active);
                }
                SettingsMessage::SetSourceFor(idx, source) => {
                    let Some(target) = app.source_targets.get(&source).cloned() else {
                        return Task::none();
                    };
                    move_capture_to_source::<P>(app, &target, idx);
                }
                SettingsMessage::SetContrastFor(idx, v) => {
                    if let Some(slot) = app.sources.get_mut(idx) {
                        slot.update_contrast(v);
                    }
                    if let Some(s) = app.settings.sources.get_mut(idx) {
                        s.contrast = v;
                    }
                    if idx == app.settings.active_source {
                        app.settings.contrast = v;
                    }
                }
                SettingsMessage::SetSaturationFor(idx, v) => {
                    if let Some(slot) = app.sources.get_mut(idx) {
                        slot.update_saturation(v);
                    }
                    if let Some(s) = app.settings.sources.get_mut(idx) {
                        s.saturation = v;
                    }
                    if idx == app.settings.active_source {
                        app.settings.saturation = v;
                    }
                }
                SettingsMessage::SetOpacityFor(idx, v) => {
                    if let Some(slot) = app.sources.get_mut(idx) {
                        slot.update_opacity(v);
                    }
                    if let Some(s) = app.settings.sources.get_mut(idx) {
                        s.opacity = v;
                    }
                    if idx == app.settings.active_source {
                        app.settings.opacity = v;
                    }
                }
                SettingsMessage::SetAmplitudeGammaFor(idx, v) => {
                    if let Some(slot) = app.sources.get_mut(idx) {
                        slot.amplitude_gamma = v;
                        let mut cfg = app.spectrum.clone();
                        cfg.amplitude_gamma = v;
                        slot.update_runtime(&cfg);
                    }
                    if let Some(s) = app.settings.sources.get_mut(idx) {
                        s.gamma = v;
                    }
                    if idx == app.settings.active_source {
                        app.settings.amplitude_gamma = v;
                    }
                }
                SettingsMessage::SetColormapFor(idx, name) => apply_colormap_for(app, idx, &name),
                SettingsMessage::AddSource => {
                    if app.sources.len() < MAX_SOURCES {
                        let id = app.sources.len();
                        let dev = app.sources.first().map(|s| s.prog.dev).unwrap_or_default();
                        let history = app.sources.first().map(|s| s.prog.min_history).unwrap_or(1);
                        let debug_profile = app.sources.first().map(|s| s.prog.debug_profile).unwrap_or(false);
                        let default_target = P::default_input_target()
                            .or_else(|| app.source_targets.values().next().cloned())
                            .unwrap_or_default();
                        let default_label = app.source_targets.iter()
                            .find_map(|(label, value)| (value == &default_target).then(|| label.clone()))
                            .unwrap_or_else(|| default_target.clone());
                        let (slot, handle) = create_source_slot::<P>(
                            id,
                            default_target,
                            &app.spectrum,
                            "magma",
                            1.0,
                            1.0,
                            0.5,
                            app.spectrum.amplitude_gamma,
                            history,
                            dev,
                            debug_profile,
                        );
                        app.sources.push(slot);
                        app._capture_handles.push(handle);
                        app.settings.sources.push(SourceSettings {
                            label: format!("Source {}", id + 1),
                            selection: default_label,
                            contrast: 1.0,
                            saturation: 1.0,
                            opacity: 0.5,
                            gamma: app.spectrum.amplitude_gamma,
                            colormap: "magma".to_string(),
                        });
                    }
                }
                SettingsMessage::RemoveSource(idx) => {
                    if app.sources.len() > 1 && idx < app.sources.len() {
                        app.sources.remove(idx);
                        app._capture_handles.remove(idx);
                        for (i, slot) in app.sources.iter_mut().enumerate() {
                            slot.id = i;
                            slot.label = format!("Source {}", i + 1);
                        }
                        if app.settings.sources.len() > idx {
                            app.settings.sources.remove(idx);
                        }
                        for (i, s) in app.settings.sources.iter_mut().enumerate() {
                            s.label = format!("Source {}", i + 1);
                        }
                        if app.settings.active_source >= app.sources.len() {
                            app.settings.active_source = app.sources.len() - 1;
                        }
                        sync_active_source_settings(app);
                    }
                }
                SettingsMessage::SelectSource(idx) => {
                    if idx < app.sources.len() {
                        app.settings.active_source = idx;
                        sync_active_source_settings(app);
                    }
                }
                SettingsMessage::AdvancedSlider(field, value) => app.settings.set(field, value),
                SettingsMessage::AdvancedSliderRelease(field) => apply_advanced(app, field),
                SettingsMessage::SetWindowFn(w) => {
                    app.settings.dsp_settings = "custom".to_string();
                    app.settings.advanced.window_fn = w;
                    app.spectrum.window_fn = w;
                    restart_dsp(app);
                }
                SettingsMessage::SetBandAggregation(a) => {
                    app.settings.dsp_settings = "custom".to_string();
                    app.settings.advanced.band_aggregation = a;
                    app.spectrum.band_aggregation = a;
                    restart_dsp(app);
                }
                SettingsMessage::SetWeighting(w) => {
                    app.settings.dsp_settings = "custom".to_string();
                    app.settings.advanced.weighting = w;
                    app.spectrum.weighting = w;
                    restart_dsp(app);
                }
                SettingsMessage::SetTransform(t) => {
                    app.settings.dsp_settings = "custom".to_string();
                    app.settings.advanced.transform = t;
                    app.spectrum.transform = t;
                    restart_dsp(app);
                }
                SettingsMessage::SetCentered(c) => {
                    app.settings.dsp_settings = "custom".to_string();
                    app.settings.advanced.centered = c;
                    app.spectrum.centered = c;
                    restart_dsp(app);
                }
                SettingsMessage::SetSharedBg(v) => {
                    app.settings.shared_bg = v;
                }
                SettingsMessage::SetAdditiveBlend(v) => {
                    app.settings.additive_blend = v;
                }
            }
            app.config_dirty = true;
            Task::none()
        }
        #[cfg(target_os = "linux")]
        Message::Ipc(msgs) => {
            for msg in msgs {
                let _ = update(app, Message::Settings(msg));
            }
            Task::none()
        }
    }
}

pub fn view<P: Platform>(app: &App<P>) -> Element<'_, Message> {
    let dev = app.sources.first().map(|s| s.prog.dev).unwrap_or_default();
    let debug_profile = app.sources.first().map(|s| s.prog.debug_profile).unwrap_or(false);
    let multi = spektrum::spectrogram::MultiSpectrogramProgram {
        sources: app.sources.iter().map(|s| s.prog.clone()).collect(),
        dev,
        debug_profile,
        shared_bg: app.settings.shared_bg,
        additive_blend: app.settings.additive_blend,
    };
    let spectrogram = container(
        Shader::new(multi).width(Length::Fill).height(Length::Fill)
    )
    .width(Length::Fill)
    .height(Length::Fill);

    if !app.settings.open {
        return spectrogram.into();
    }

    let active = app.settings.active_source;
    let paused = app.sources.get(active).map_or(false, |s| s.prog.paused);
    let rtl = app.sources.get(active).map_or(true, |s| s.prog.dev.scroll_right_to_left);
    let menu = app.settings.view(&app.colormaps, &app.profiles, &app.dsp_settings, &app.overlays, &app.source_list, paused)
        .map(Message::Settings);
    let panel: Element<'_, Message> = container(menu)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(if rtl {
            iced::alignment::Horizontal::Left
        } else {
            iced::alignment::Horizontal::Right
        })
        .into();

    stack![spectrogram, panel].into()
}

pub fn subscription<P: Platform>(app: &App<P>) -> Subscription<Message> {
    let _ = app.ipc_rx.clone();
    Subscription::batch([
        iced::time::every(Duration::from_millis(16)).map(|_| Message::Tick),
        iced::event::listen().map(Message::WindowEvent),
        P::extra_subscription(),
    ])
}
