use crate::app::{self, App, CaptureHandle, Message, Platform};
use crate::Args;
use spektrum::ipc;
use spektrum::settings::SettingsMessage;
use spektrum_core::{profiles, SampleRingProducer};
use iced::{Size, Subscription};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

static IPC_RX: OnceLock<Arc<Mutex<mpsc::Receiver<SettingsMessage>>>> = OnceLock::new();

fn ipc_subscription() -> impl iced::futures::Stream<Item = Message> {
    let rx = IPC_RX.get().unwrap().clone();
    iced::futures::stream::unfold(rx, move |rx| async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let mut msgs = Vec::new();
        while let Ok(msg) = rx.lock().unwrap().try_recv() {
            msgs.push(msg);
        }
        Some((Message::Ipc(msgs), rx))
    })
}

struct LinuxPlatform;

impl Platform for LinuxPlatform {
    fn audio_sources() -> Vec<(String, String)> {
        spektrum_core::pipewire::pulse_sources()
            .into_iter()
            .enumerate()
            .map(|(index, target)| (source_label(index, &target), target))
            .collect()
    }

    fn default_output_target() -> Option<String> {
        spektrum_core::pipewire::default_pulse_output_monitor()
    }

    fn default_input_target() -> Option<String> {
        spektrum_core::pipewire::default_pulse_source()
    }

    fn source_label(index: usize, target: &str) -> String {
        source_label(index, target)
    }

    fn spawn_capture(id: usize, target: &str, producer: SampleRingProducer) -> CaptureHandle {
        let capture_name = spektrum_core::pipewire::next_capture_name(id);
        let pw_target = if target.is_empty() { None } else { Some(target.to_string()) };
        let join = spektrum_core::pipewire::spawn_capture(pw_target, producer, capture_name.clone());
        CaptureHandle {
            _join: join,
            retarget: Arc::new(move |new_target: &str| {
                spektrum_core::pipewire::move_capture_to_pulse_source(new_target, &capture_name)
                    .map_err(|e| e.to_string())
            }),
        }
    }

    const RETARGET_AFTER_SPAWN: bool = true;

    fn ipc_receiver() -> Option<Arc<Mutex<mpsc::Receiver<SettingsMessage>>>> {
        let rx = Arc::new(Mutex::new(ipc::spawn_ipc_server()));
        let _ = IPC_RX.set(rx.clone());
        Some(rx)
    }

    fn extra_subscription() -> Subscription<Message> {
        Subscription::run(ipc_subscription)
    }
}

fn source_label(index: usize, source: &str) -> String {
    let kind = if source.ends_with(".monitor") { "Output" } else { "Input" };
    let mut text = source.chars();
    let abbreviated: String = text.by_ref().take(32).collect();
    let suffix = if text.next().is_some() { "…" } else { "" };
    format!("{kind} {} · {abbreviated}{suffix}", index + 1)
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let profile_for_size = if let Some(path) = &args.config {
        profiles::load_profile(path).ok()
    } else if let Some(name) = &args.profile {
        profiles::builtin_profile(name)
    } else {
        profiles::builtin_profile("high_quality")
    };
    let img = profile_for_size.as_ref().and_then(|p| p.image.as_ref());
    let win_w = args.width.unwrap_or(img.map_or(800, |i| i.width));
    let win_h = args.height.unwrap_or(img.map_or(800, |i| i.height));
    let size = Size::new(win_w as f32, win_h as f32);
    let level = if args.always_on_top {
        iced::window::Level::AlwaysOnTop
    } else if args.always_on_bottom {
        iced::window::Level::AlwaysOnBottom
    } else {
        iced::window::Level::Normal
    };
    let position = args.position.as_deref().and_then(|s| {
        let mut parts = s.splitn(2, ',');
        let x: f32 = parts.next()?.trim().parse().ok()?;
        let y: f32 = parts.next()?.trim().parse().ok()?;
        Some(iced::window::Position::Specific(iced::Point::new(x, y)))
    });
    let no_decorations = args.no_decorations;
    let transparent = args.transparent;
    let mut app = iced::application(
            move || App::<LinuxPlatform>::bootstrap(args.clone()),
            app::update::<LinuxPlatform>,
            app::view::<LinuxPlatform>,
        )
        .title("vividspektrum")
        .window(iced::window::Settings {
            platform_specific: iced::window::settings::PlatformSpecific {
                application_id: "vividspektrum".to_string(),
                ..Default::default()
            },
            ..Default::default()
        })
        .window_size(size)
        .subscription(app::subscription::<LinuxPlatform>)
        .theme(iced::Theme::Dark)
        .decorations(!no_decorations)
        .transparent(transparent)
        .level(level);
    if let Some(pos) = position {
        app = app.position(pos);
    } else {
        app = app.centered();
    }
    app.run().map_err(|e| anyhow::anyhow!("{e:?}"))
}
