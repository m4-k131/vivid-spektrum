//! Shared settings overlay panel used by the live spectrogram window (Linux & Windows).
use iced::widget::{button, checkbox, column, container, pick_list, row, scrollable, slider, text, text_input, toggler, Space, Tooltip};
use iced::widget::tooltip::Position;
use iced::{Alignment, Element, Length, Theme};
use spektrum_core::{BandAggregation, SpectrumConfig, Transform, Weighting, WindowFunction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DspSlider {
    WindowSize,
    HopSize,
    LogBins,
    FMin,
    FMax,
    DbFloor,
    DbCeil,
    Smoothing,
    Gamma,
    TemporalAlpha,
    PeakDecay,
    CqtBins,
    FreqScaleExp,
    History,
}

impl DspSlider {
    pub fn label(self) -> &'static str {
        match self {
            DspSlider::WindowSize => "FFT window size",
            DspSlider::HopSize => "Time step / scroll speed",
            DspSlider::LogBins => "Log frequency bins",
            DspSlider::FMin => "Freq min (Hz)",
            DspSlider::FMax => "Maximum frequency (Hz)",
            DspSlider::DbFloor => "Minimum magnitude (dB)",
            DspSlider::DbCeil => "Maximum magnitude (dB)",
            DspSlider::Smoothing => "Frequency-domain smoothing",
            DspSlider::Gamma => "Amplitude power curve",
            DspSlider::TemporalAlpha => "Temporal blend (new column weight)",
            DspSlider::PeakDecay => "Peak hold decay",
            DspSlider::CqtBins => "CQT bins / octave",
            DspSlider::FreqScaleExp => "Freq scale exp",
            DspSlider::History => "History / buffer",
        }
    }

    pub fn range(self) -> std::ops::RangeInclusive<f32> {
        match self {
            DspSlider::WindowSize => 256.0..=32768.0,
            DspSlider::HopSize => 64.0..=8192.0,
            DspSlider::LogBins => 64.0..=8192.0,
            DspSlider::FMin => 10.0..=2000.0,
            DspSlider::FMax => 2000.0..=24000.0,
            DspSlider::DbFloor => -120.0..=0.0,
            DspSlider::DbCeil => -60.0..=6.0,
            DspSlider::Smoothing => 0.0..=5.0,
            DspSlider::Gamma => 0.0..=2.0,
            DspSlider::TemporalAlpha => 0.0..=1.0,
            DspSlider::PeakDecay => 0.0..=0.999,
            DspSlider::CqtBins => 12.0..=96.0,
            DspSlider::FreqScaleExp => 0.1..=2.0,
            DspSlider::History => 100.0..=10000.0,
        }
    }

    pub fn step(self) -> f32 {
        match self {
            DspSlider::WindowSize => 64.0,
            DspSlider::HopSize => 64.0,
            DspSlider::LogBins => 64.0,
            DspSlider::FMin => 10.0,
            DspSlider::FMax => 100.0,
            DspSlider::DbFloor => 1.0,
            DspSlider::DbCeil => 1.0,
            DspSlider::Smoothing => 0.1,
            DspSlider::Gamma => 0.05,
            DspSlider::TemporalAlpha => 0.05,
            DspSlider::PeakDecay => 0.01,
            DspSlider::CqtBins => 6.0,
            DspSlider::FreqScaleExp => 0.05,
            DspSlider::History => 100.0,
        }
    }

    pub fn is_runtime(self) -> bool {
        matches!(
            self,
            DspSlider::History
                | DspSlider::HopSize
                | DspSlider::DbFloor
                | DspSlider::DbCeil
                | DspSlider::Smoothing
                | DspSlider::Gamma
                | DspSlider::TemporalAlpha
                | DspSlider::PeakDecay
        )
    }

    pub fn needs_restart(self) -> bool {
        !self.is_runtime()
    }

    pub fn tip(self) -> &'static str {
        match self {
            DspSlider::WindowSize => "FFT length in samples. Larger = better frequency resolution but more latency.",
            DspSlider::HopSize => "Samples between spectrogram columns. Smaller = smoother time/scroll.",
            DspSlider::LogBins => "Number of frequency bins on the vertical axis.",
            DspSlider::FMin => "Lowest visible frequency in Hz.",
            DspSlider::FMax => "Highest visible frequency in Hz.",
            DspSlider::DbFloor => "Magnitude mapped to the darkest color (dB).",
            DspSlider::DbCeil => "Magnitude mapped to the brightest color (dB).",
            DspSlider::Smoothing => "Frequency-domain Gaussian smoothing width. 0 = off.",
            DspSlider::Gamma => "Amplitude power curve. <1 brightens quiet parts, >1 darkens them.",
            DspSlider::TemporalAlpha => "Blend factor with previous column. 0 = no temporal smoothing.",
            DspSlider::PeakDecay => "Peak-hold decay per column. 0 = disabled.",
            DspSlider::CqtBins => "Bins per octave when using Constant-Q transform.",
            DspSlider::FreqScaleExp => "Vertical frequency scale non-linearity. <1 stretches low frequencies.",
            DspSlider::History => "Number of spectrogram columns kept in the live buffer.",
        }
    }

    fn is_integer(self) -> bool {
        matches!(
            self,
            DspSlider::WindowSize | DspSlider::HopSize | DspSlider::LogBins | DspSlider::CqtBins | DspSlider::History
        )
    }
}

fn info_icon<'a>(tip: &'a str) -> Element<'a, SettingsMessage> {
    Tooltip::new(
        text("(i)").size(10),
        container(text(tip).size(12))
            .padding(8)
            .style(container::rounded_box),
        Position::Bottom,
    )
    .into()
}

fn section_header<'a>(title: &'a str, tip: &'a str) -> Element<'a, SettingsMessage> {
    row![
        text(title).size(14).style(|_theme: &Theme| text::Style {
            color: Some(iced::Color::from_rgb8(140, 160, 210)),
            ..Default::default()
        }),
        Space::new().width(Length::Fill),
        info_icon(tip),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn section_box<'a>(content: Element<'a, SettingsMessage>) -> Element<'a, SettingsMessage> {
    container(content)
        .padding(10)
        .style(|_theme: &Theme| container::Style {
            background: Some(iced::Color::from_rgb8(28, 28, 34).into()),
            border: iced::Border {
                color: iced::Color::from_rgb8(50, 50, 60),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn label_row<'a>(label: &'a str, tip: &'a str) -> Element<'a, SettingsMessage> {
    row![
        text(label).size(12),
        Space::new().width(Length::Fill),
        info_icon(tip),
    ]
    .align_y(Alignment::Center)
    .into()
}

#[derive(Debug, Clone)]
pub enum LibraryManager {
    Profiles,
    Colormaps,
    DspSettings,
}

#[derive(Debug, Clone)]
pub enum SettingsMessage {
    Toggle,
    Close,
    SetContrast(f32),
    SetSaturation(f32),
    SetOpacity(f32),
    SetAmplitudeGamma(f32),
    SetColormap(String),
    SetColormapStops(String, Vec<(f32, f32, f32, f32)>),
    SaveColormapStops(String, Vec<(f32, f32, f32, f32)>),
    SetProfile(String),
    SetDspSettings(String),
    SetOverlay(String),
    OverlayShift(i32),
    SetSource(String),
    SetSourceFor(usize, String),
    SetContrastFor(usize, f32),
    SetSaturationFor(usize, f32),
    SetOpacityFor(usize, f32),
    SetAmplitudeGammaFor(usize, f32),
    SetColormapFor(usize, String),
    AddSource,
    RemoveSource(usize),
    SelectSource(usize),
    OpenManager(LibraryManager),
    CloseManager,
    SetLibraryName(String),
    SaveProfile,
    DeleteProfile,
    SaveDspSettings,
    DeleteDspSettings,
    SaveColormap,
    DeleteColormap,
    SetColorStop(usize, u8, f32),
    AddColorStop,
    DeleteColorStop(usize),
    AdvancedSlider(DspSlider, f32),
    AdvancedSliderRelease(DspSlider),
    SetWindowFn(WindowFunction),
    SetBandAggregation(BandAggregation),
    SetWeighting(Weighting),
    SetTransform(Transform),
    SetCentered(bool),
    SetSharedBg(bool),
    SetAdditiveBlend(bool),
}

#[derive(Debug, Clone)]
pub struct SourceSettings {
    pub label: String,
    pub selection: String,
    pub contrast: f32,
    pub saturation: f32,
    pub opacity: f32,
    pub gamma: f32,
    pub colormap: String,
}

pub struct SettingsState {
    pub open: bool,
    pub contrast: f32,
    pub saturation: f32,
    pub opacity: f32,
    pub amplitude_gamma: f32,
    pub colormap: String,
    pub profile: String,
    pub dsp_settings: String,
    pub overlay: String,
    pub semitone_shift: i32,
    pub source: String,
    pub active_source: usize,
    pub sources: Vec<SourceSettings>,
    pub width: f32,
    pub advanced: SpectrumConfig,
    pub history: f32,
    pub manager: Option<LibraryManager>,
    pub library_name: String,
    pub colormap_stops: Vec<(f32, f32, f32, f32)>,
    pub shared_bg: bool,
    pub additive_blend: bool,
    pub error_msg: Option<String>,
}

impl SettingsState {
    pub fn new(
        open: bool,
        contrast: f32,
        saturation: f32,
        colormap: impl Into<String>,
        profile: impl Into<String>,
        dsp_settings: impl Into<String>,
        overlay: impl Into<String>,
        source: impl Into<String>,
        spectrum: &SpectrumConfig,
        history: f32,
    ) -> Self {
        let colormap_str: String = colormap.into();
        Self {
            open,
            contrast,
            saturation,
            opacity: 1.0,
            amplitude_gamma: spectrum.amplitude_gamma,
            colormap: colormap_str.clone(),
            profile: profile.into(),
            dsp_settings: dsp_settings.into(),
            overlay: overlay.into(),
            semitone_shift: 0,
            source: source.into(),
            active_source: 0,
            sources: vec![SourceSettings {
                label: "Source 1".to_string(),
                selection: String::new(),
                contrast,
                saturation,
                opacity: 1.0,
                gamma: spectrum.amplitude_gamma,
                colormap: colormap_str,
            }],
            width: 280.0,
            advanced: spectrum.clone(),
            history,
            manager: None,
            library_name: String::new(),
            colormap_stops: Vec::new(),
            shared_bg: true,
            additive_blend: false,
            error_msg: None,
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn from_spectrum(&mut self, spectrum: &SpectrumConfig, history: f32) {
        self.advanced = spectrum.clone();
        self.amplitude_gamma = spectrum.amplitude_gamma;
        self.history = history;
    }

    pub fn value(&self, s: DspSlider) -> f32 {
        match s {
            DspSlider::WindowSize => self.advanced.window_size as f32,
            DspSlider::HopSize => self.advanced.hop_size as f32,
            DspSlider::LogBins => self.advanced.log_bins as f32,
            DspSlider::FMin => self.advanced.f_min_hz,
            DspSlider::FMax => self.advanced.f_max_hz,
            DspSlider::DbFloor => self.advanced.db_floor,
            DspSlider::DbCeil => self.advanced.db_ceil,
            DspSlider::Smoothing => self.advanced.freq_smoothing_sigma,
            DspSlider::Gamma => self.amplitude_gamma,
            DspSlider::TemporalAlpha => self.advanced.temporal_alpha,
            DspSlider::PeakDecay => self.advanced.peak_hold_decay,
            DspSlider::CqtBins => self.advanced.cqt_bins_per_octave as f32,
            DspSlider::FreqScaleExp => self.advanced.freq_scale_exp,
            DspSlider::History => self.history,
        }
    }

    pub fn set(&mut self, s: DspSlider, v: f32) {
        match s {
            DspSlider::WindowSize => self.advanced.window_size = v.round() as usize,
            DspSlider::HopSize => self.advanced.hop_size = v.round() as usize,
            DspSlider::LogBins => self.advanced.log_bins = v.round() as usize,
            DspSlider::FMin => self.advanced.f_min_hz = v.min(self.advanced.f_max_hz - 1.0).max(1.0),
            DspSlider::FMax => self.advanced.f_max_hz = v.max(self.advanced.f_min_hz + 1.0),
            DspSlider::DbFloor => self.advanced.db_floor = v.min(self.advanced.db_ceil - 1.0),
            DspSlider::DbCeil => self.advanced.db_ceil = v.max(self.advanced.db_floor + 1.0),
            DspSlider::Smoothing => self.advanced.freq_smoothing_sigma = v.max(0.0),
            DspSlider::Gamma => {
                self.advanced.amplitude_gamma = v.max(0.0);
                self.amplitude_gamma = v.max(0.0);
            }
            DspSlider::TemporalAlpha => self.advanced.temporal_alpha = v.clamp(0.0, 1.0),
            DspSlider::PeakDecay => self.advanced.peak_hold_decay = v.clamp(0.0, 0.999),
            DspSlider::CqtBins => self.advanced.cqt_bins_per_octave = v.round() as u32,
            DspSlider::FreqScaleExp => self.advanced.freq_scale_exp = v.max(0.1),
            DspSlider::History => self.history = v,
        }
    }

    pub fn view<'a>(
        &'a self,
        colormaps: &'a [String],
        profiles: &'a [String],
        dsp_settings: &'a [String],
        overlays: &'a [String],
        sources: &'a [String],
        paused: bool,
    ) -> Element<'a, SettingsMessage> {
        if let Some(manager) = &self.manager {
            return self.manager_view(manager, paused);
        }
        let header = row![
            text("vividspektrum").size(20),
            Space::new().width(Length::Fill),
            button("X").on_press(SettingsMessage::Close),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let band_agg: Element<'a, SettingsMessage> = if self.advanced.transform == Transform::Stft {
            pick_list(AGGREGATIONS, Some(self.advanced.band_aggregation), SettingsMessage::SetBandAggregation).into()
        } else {
            text("CQT uses constant-Q triangular bands.").size(11).into()
        };

        let shift_text: Element<'a, SettingsMessage> = if self.semitone_shift != 0 {
            text(format!("{}{} semitones", if self.semitone_shift > 0 { "+" } else { "" }, self.semitone_shift)).size(11).into()
        } else {
            text("").into()
        };

        let global_section = section_box(column![
            section_header("Global", "Settings shared across all sources."),
            row![
                text("Shared background").size(12),
                Space::new().width(Length::Fill),
                info_icon("Use the darkest colormap color as a shared background. Prevents over-darkening when stacking multiple sources."),
            ].align_y(Alignment::Center),
            toggler(self.shared_bg).on_toggle(SettingsMessage::SetSharedBg),
            row![
                text("Additive blend").size(12),
                Space::new().width(Length::Fill),
                info_icon("Additively combine source colors. Overlapping signals sum toward white instead of alpha-blending."),
            ].align_y(Alignment::Center),
            toggler(self.additive_blend).on_toggle(SettingsMessage::SetAdditiveBlend),
            label_row("Overlay", "Optional frequency-line overlays (e.g. A440, guitar tuning). + and - shift all lines by one semitone."),
            row![
                pick_list(overlays, Some(self.overlay.clone()), SettingsMessage::SetOverlay).width(Length::Fill),
                button("+").on_press(SettingsMessage::OverlayShift(1)),
                button("-").on_press(SettingsMessage::OverlayShift(-1)),
            ].spacing(6),
            shift_text,
        ].spacing(6).into());

        let dsp_section = section_box(column![
            section_header("DSP", "Spectral analysis parameters shared by all sources."),
            label_row("DSP settings", "Reusable DSP slider presets. Applying one does not change profile colors, overlay, or audio source."),
            row![
                pick_list(dsp_settings, Some(self.dsp_settings.clone()), SettingsMessage::SetDspSettings).width(Length::Fill),
                button("…").on_press(SettingsMessage::OpenManager(LibraryManager::DspSettings)),
            ].spacing(6),
            label_row("Window function", "Time-domain window applied before FFT. Blackman-Harris reduces leakage."),
            pick_list(WINDOW_FUNCTIONS, Some(self.advanced.window_fn), SettingsMessage::SetWindowFn),
            label_row("Transform", "STFT: equal time/frequency resolution. CQT: musical pitch spacing."),
            pick_list(TRANSFORMS, Some(self.advanced.transform), SettingsMessage::SetTransform),
            label_row("Band aggregation", "How FFT bins are combined into each log-frequency band."),
            band_agg,
            label_row("Weighting", "A/C frequency-weighting curves (IEC 61672) or no weighting."),
            pick_list(WEIGHTINGS, Some(self.advanced.weighting), SettingsMessage::SetWeighting),
            row![
                checkbox(self.advanced.centered)
                    .label("Centered window")
                    .on_toggle(SettingsMessage::SetCentered),
                Space::new().width(Length::Fill),
                info_icon("Center the FFT window. Adds latency but reduces frame-boundary artifacts."),
            ].align_y(Alignment::Center),
            self.slider_row(DspSlider::WindowSize),
            self.slider_row(DspSlider::HopSize),
            if self.advanced.transform == Transform::Stft {
                self.slider_row(DspSlider::LogBins)
            } else {
                text("").into()
            },
            self.slider_row(DspSlider::FMin),
            self.slider_row(DspSlider::FMax),
            self.slider_row(DspSlider::DbFloor),
            self.slider_row(DspSlider::DbCeil),
            self.slider_row(DspSlider::Smoothing),
            self.slider_row(DspSlider::TemporalAlpha),
            self.slider_row(DspSlider::PeakDecay),
            if self.advanced.transform == Transform::Stft {
                self.slider_row(DspSlider::FreqScaleExp)
            } else {
                text("").into()
            },
            if self.advanced.transform == Transform::Cqt {
                self.slider_row(DspSlider::CqtBins)
            } else {
                text("").into()
            },
            self.slider_row(DspSlider::History),
        ].spacing(6).into());

        let controls = column![
            text("Right-click or press M to toggle this menu.").size(11),
            if paused { text("Spectrogram paused — press Space to resume.").size(12) } else { text("") },
            label_row("Profile", "A profile combines sources, colors, overlay, and DSP settings."),
            row![
                pick_list(profiles, Some(self.profile.clone()), SettingsMessage::SetProfile).width(Length::Fill),
                button("…").on_press(SettingsMessage::OpenManager(LibraryManager::Profiles)),
            ].spacing(6),
            self.source_list_view(colormaps, sources),
            global_section,
            dsp_section,
        ]
        .spacing(12)
        .padding(12);

        let panel = column![header, scrollable(controls).height(Length::Fill)]
            .spacing(12)
            .padding(16)
            .width(Length::Fixed(self.width))
            .height(Length::Fill);

        container(panel)
            .width(Length::Fixed(self.width))
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(iced::Color::from_rgb8(20, 20, 25).into()),
                ..Default::default()
            })
            .into()
    }

    fn manager_view<'a>(&'a self, manager: &LibraryManager, paused: bool) -> Element<'a, SettingsMessage> {
        let (title, current, save, delete) = match manager {
            LibraryManager::Profiles => ("Manage profiles", &self.profile, SettingsMessage::SaveProfile, SettingsMessage::DeleteProfile),
            LibraryManager::Colormaps => ("Manage colormaps", &self.colormap, SettingsMessage::SaveColormap, SettingsMessage::DeleteColormap),
            LibraryManager::DspSettings => ("Manage DSP settings", &self.dsp_settings, SettingsMessage::SaveDspSettings, SettingsMessage::DeleteDspSettings),
        };
        let mut body = column![
            row![text(title).size(20), Space::new().width(Length::Fill), button("Back").on_press(SettingsMessage::CloseManager)]
                .align_y(Alignment::Center),
            text(format!("Selected: {current}")).size(12),
            text("Right-click or press M to toggle this menu.").size(11),
            if paused { text("Spectrogram paused — press Space to resume.").size(12) } else { text("") },
            text("Built-ins are protected. Enter a new name to save a copy.").size(12),
            text("Names: letters, numbers, '-' and '_' only. No spaces.").size(11),
            text_input("new name (optional)", &self.library_name).on_input(SettingsMessage::SetLibraryName),
        ];
        if let Some(ref err) = self.error_msg {
            body = body.push(text(err).size(12).style(|_theme: &Theme| text::Style { color: Some(iced::Color::from_rgb(0.9, 0.3, 0.3)) }));
        }
        let protected = match manager {
            LibraryManager::Profiles => spektrum_core::profiles::is_builtin_profile(current),
            LibraryManager::Colormaps => spektrum_core::colormap::is_builtin_colormap(current),
            LibraryManager::DspSettings => current == "custom" || spektrum_core::profiles::is_builtin_dsp_settings(current),
        };
        let save_selected = if protected {
            button("Built-in is protected")
        } else {
            button("Save selected user item").on_press(save.clone())
        };
        let delete_selected = if protected {
            button("Built-in cannot be deleted")
        } else {
            button("Delete selected user item").on_press(delete)
        };
        body = body.push(save_selected).push(button("Save as user copy").on_press(save)).push(delete_selected);
        if matches!(manager, LibraryManager::Colormaps) {
            body = body.push(button("Add color stop").on_press(SettingsMessage::AddColorStop));
            for (index, &(position, r, g, b)) in self.colormap_stops.iter().enumerate() {
                body = body.push(column![
                    row![
                        text(format!("Stop {}", index + 1)).size(12),
                        Space::new().width(Length::Fill),
                        container(Space::new().width(Length::Fixed(18.0)).height(Length::Fixed(18.0)))
                            .style(move |_theme: &Theme| container::Style {
                                background: Some(iced::Color::from_rgb(r, g, b).into()),
                                border: iced::Border { color: iced::Color::from_rgb8(180, 180, 180), width: 1.0, radius: 3.0.into() },
                                ..Default::default()
                            }),
                        button("Remove").on_press(SettingsMessage::DeleteColorStop(index)),
                    ].spacing(6).align_y(Alignment::Center),
                    text(format!("Position {:.2}", position)).size(11),
                    slider(0.0..=1.0, position, move |value| SettingsMessage::SetColorStop(index, 0, value)).step(0.01_f32),
                    text(format!("Red {:.2}", r)).size(11),
                    slider(0.0..=1.0, r, move |value| SettingsMessage::SetColorStop(index, 1, value)).step(0.01_f32),
                    text(format!("Green {:.2}", g)).size(11),
                    slider(0.0..=1.0, g, move |value| SettingsMessage::SetColorStop(index, 2, value)).step(0.01_f32),
                    text(format!("Blue {:.2}", b)).size(11),
                    slider(0.0..=1.0, b, move |value| SettingsMessage::SetColorStop(index, 3, value)).step(0.01_f32),
                ].spacing(4));
            }
        }
        let body = scrollable(body.spacing(12).padding(16)).height(Length::Fill).width(Length::Fixed(self.width));
        container(body)
            .width(Length::Fixed(self.width))
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(iced::Color::from_rgb8(20, 20, 25).into()),
                ..Default::default()
            })
            .into()
    }

    fn source_list_view<'a>(&'a self, colormaps: &'a [String], sources: &'a [String]) -> Element<'a, SettingsMessage> {
        let mut list = column![].spacing(8);
        for (i, src) in self.sources.iter().enumerate() {
            let label = &src.label;
            let is_active = i == self.active_source;
            let label_text: Element<'a, SettingsMessage> = if is_active {
                text(format!("▶ {label}")).size(13).into()
            } else {
                text(format!("  {label}")).size(13).into()
            };
            let select_btn = if is_active {
                button(label_text)
            } else {
                button(label_text).on_press(SettingsMessage::SelectSource(i))
            };
            let remove_btn = if self.sources.len() > 1 {
                button("✕").on_press(SettingsMessage::RemoveSource(i))
            } else {
                button("✕")
            };
            let cm = src.colormap.clone();
            let contrast = src.contrast;
            let saturation = src.saturation;
            let opacity = src.opacity;
            let gamma = src.gamma;
            let audio_sel = src.selection.clone();
            let source_block = column![
                row![select_btn, Space::new().width(Length::Fill), remove_btn]
                    .spacing(6)
                    .align_y(Alignment::Center),
                label_row("Audio source", "PipeWire/PulseAudio capture source for this source slot."),
                pick_list(sources, Some(audio_sel), move |v| SettingsMessage::SetSourceFor(i, v))
                    .text_size(11)
                    .width(Length::Fill),
                label_row("Colormap", "Color map used to map magnitude to color."),
                row![
                    pick_list(colormaps, Some(cm.clone()), move |v| SettingsMessage::SetColormapFor(i, v)).width(Length::Fill),
                    button("…").on_press(SettingsMessage::OpenManager(LibraryManager::Colormaps)),
                ].spacing(6),
                row![
                    text(format!("Contrast {:.2}", contrast)).size(12),
                    Space::new().width(Length::Fill),
                    info_icon("GPU contrast. 1.0 is neutral, >1 increases, <1 decreases."),
                ].align_y(Alignment::Center),
                slider(0.0f32..=3.0f32, contrast, move |v| SettingsMessage::SetContrastFor(i, v)).step(0.05_f32),
                row![
                    text(format!("Saturation {:.2}", saturation)).size(12),
                    Space::new().width(Length::Fill),
                    info_icon("GPU saturation. 0 = grayscale, 1 = normal, >1 boosted."),
                ].align_y(Alignment::Center),
                slider(0.0f32..=3.0f32, saturation, move |v| SettingsMessage::SetSaturationFor(i, v)).step(0.05_f32),
                row![
                    text(format!("Opacity {:.2}", opacity)).size(12),
                    Space::new().width(Length::Fill),
                    info_icon("Layer opacity for alpha blending. 1.0 = fully opaque, 0.0 = invisible."),
                ].align_y(Alignment::Center),
                slider(0.0f32..=1.0f32, opacity, move |v| SettingsMessage::SetOpacityFor(i, v)).step(0.05_f32),
                row![
                    text(format!("Amplitude gamma {:.2}", gamma)).size(12),
                    Space::new().width(Length::Fill),
                    info_icon("Per-source amplitude power curve. <1 brightens quiet parts, >1 darkens them."),
                ].align_y(Alignment::Center),
                slider(0.0f32..=2.0f32, gamma, move |v| SettingsMessage::SetAmplitudeGammaFor(i, v)).step(0.05_f32),
            ].spacing(4);
            list = list.push(section_box(source_block.into()));
        }
        list = list.push(
            row![button("+ Add source").on_press(SettingsMessage::AddSource)]
                .spacing(6),
        );
        list.into()
    }

    fn slider_row<'b>(&'b self, s: DspSlider) -> Element<'b, SettingsMessage> {
        let value = self.value(s);
        let label = format_value(s, value);
        column![
            row![
                text(format!("{}: {}", s.label(), label)).size(12),
                Space::new().width(Length::Fill),
                info_icon(s.tip()),
            ]
            .align_y(Alignment::Center),
            slider(s.range(), value, move |v| SettingsMessage::AdvancedSlider(s, v))
                .step(s.step())
                .on_release(SettingsMessage::AdvancedSliderRelease(s))
        ]
        .spacing(4)
        .into()
    }
}

const WINDOW_FUNCTIONS: &[WindowFunction] = &[
    WindowFunction::Hann,
    WindowFunction::Hamming,
    WindowFunction::Blackman,
    WindowFunction::BlackmanHarris,
];

const TRANSFORMS: &[Transform] = &[Transform::Stft, Transform::Cqt];

const AGGREGATIONS: &[BandAggregation] = &[BandAggregation::Nearest, BandAggregation::Triangular];

const WEIGHTINGS: &[Weighting] = &[Weighting::None, Weighting::A, Weighting::C];

fn format_value(s: DspSlider, v: f32) -> String {
    if s.is_integer() {
        format!("{:.0}", v)
    } else {
        format!("{:.2}", v)
    }
}
