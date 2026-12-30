use crate::app::{self, App, CaptureHandle, Message, Platform};
use crate::Args;
use spektrum_core::{profiles, SampleRingProducer};
use iced::{Size, Subscription};
use std::sync::Arc;

struct WindowsPlatform;

impl Platform for WindowsPlatform {
    fn audio_sources() -> Vec<(String, String)> {
        spektrum_core::cpal::output_device_names()
            .into_iter()
            .map(|name| (name.clone(), name))
            .collect()
    }

    fn default_output_target() -> Option<String> {
        Some("default output".to_string())
    }

    fn default_input_target() -> Option<String> {
        None
    }

    fn source_label(_index: usize, target: &str) -> String {
        target.to_string()
    }

    fn spawn_capture(_id: usize, target: &str, producer: SampleRingProducer) -> CaptureHandle {
        let device = if target.is_empty() { None } else { Some(target.to_string()) };
        let (join, tx) = spektrum_core::cpal::spawn_capture(device, producer);
        CaptureHandle {
            _join: join,
            retarget: Arc::new(move |new_target: &str| {
                tx.send(new_target.to_string()).map_err(|e| e.to_string())
            }),
        }
    }

    const RETARGET_AFTER_SPAWN: bool = false;

    fn extra_subscription() -> Subscription<Message> {
        Subscription::none()
    }
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let profile = args.config.as_ref().and_then(|path| profiles::load_profile(path).ok())
        .or_else(|| args.profile.as_deref().and_then(|name| profiles::resolve_profile(name).ok()))
        .unwrap_or_else(|| profiles::builtin_profile("high_quality").unwrap());
    let image = profile.image.as_ref();
    let size = Size::new(
        args.width.unwrap_or(image.map_or(800, |config| config.width)) as f32,
        args.height.unwrap_or(image.map_or(800, |config| config.height)) as f32,
    );
    let icon = load_window_icon();
    iced::application(
            move || App::<WindowsPlatform>::bootstrap(args.clone()),
            app::update::<WindowsPlatform>,
            app::view::<WindowsPlatform>,
        )
        .title("vividspektrum")
        .window(iced::window::Settings {
            icon,
            ..Default::default()
        })
        .window_size(size)
        .centered()
        .subscription(app::subscription::<WindowsPlatform>)
        .theme(iced::Theme::Dark)
        .run()
        .map_err(|e| anyhow::anyhow!("{e:?}"))
}

fn load_window_icon() -> Option<iced::window::Icon> {
    let png = include_bytes!("../../favicon-256.png");
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    iced::window::icon::from_rgba(img.into_raw(), w, h).ok()
}
