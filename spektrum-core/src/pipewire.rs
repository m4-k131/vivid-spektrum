use crate::error::CoreError;
use crate::ring::SampleRingProducer;
use pipewire as pw;
use std::sync::Mutex;
use pw::properties::properties;
use pw::spa;
use spa::param::format::{MediaSubtype, MediaType};
use spa::param::format_utils;
use spa::pod::Pod;
use std::cell::{Cell, RefCell};
use std::convert::TryInto;
use std::mem;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static CAPTURE_GEN: AtomicU64 = AtomicU64::new(0);

pub fn next_capture_name(source_index: usize) -> String {
    let gen = CAPTURE_GEN.fetch_add(1, Ordering::Relaxed);
    format!("vividspektrum-{}-{}-{}", std::process::id(), gen, source_index)
}

const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(3);

type StoredGlobal = pw::registry::GlobalObject<pw::properties::PropertiesBox>;

/// Short-lived PipeWire client for one-shot registry and metadata queries.
struct PwClient {
    mainloop: pw::main_loop::MainLoopRc,
    core: pw::core::CoreRc,
    registry: pw::registry::RegistryRc,
    globals: Rc<RefCell<Vec<StoredGlobal>>>,
    last_done: Rc<Cell<i32>>,
    _registry_listener: pw::registry::Listener,
    _core_listener: pw::core::Listener,
}

impl PwClient {
    /// Connect and collect one roundtrip of registry globals.
    fn connect() -> Result<Self, CoreError> {
        pw::init();
        let mainloop = pw::main_loop::MainLoopRc::new(None)?;
        let context = pw::context::ContextRc::new(&mainloop, None)?;
        let core = context.connect_rc(None)?;
        let registry = core.get_registry_rc()?;
        let globals = Rc::new(RefCell::new(Vec::new()));
        let _registry_listener = registry
            .add_listener_local()
            .global({
                let globals = globals.clone();
                move |global| globals.borrow_mut().push(global.to_owned())
            })
            .register();
        let last_done = Rc::new(Cell::new(-1));
        let _core_listener = core
            .add_listener_local()
            .done({
                let last_done = last_done.clone();
                move |id, seq| {
                    if id == pw::core::PW_ID_CORE {
                        last_done.set(seq.seq());
                    }
                }
            })
            .register();
        let client = Self {
            mainloop,
            core,
            registry,
            globals,
            last_done,
            _registry_listener,
            _core_listener,
        };
        client.roundtrip()?;
        Ok(client)
    }

    /// Pump the main loop until the sync's seq comes back `done`.
    fn roundtrip(&self) -> Result<(), CoreError> {
        let seq = self.core.sync(0)?.seq();
        let deadline = Instant::now() + ROUNDTRIP_TIMEOUT;
        while self.last_done.get() != seq {
            if Instant::now() > deadline {
                return Err(CoreError::Pipewire(
                    "timed out waiting for PipeWire".to_string(),
                ));
            }
            self.mainloop.loop_().iterate(Duration::from_millis(20));
        }
        Ok(())
    }

    fn node_props(global: &StoredGlobal) -> Option<&pw::spa::utils::dict::DictRef> {
        (global.type_ == pw::types::ObjectType::Node)
            .then(|| global.props.as_ref().map(|p| p.as_ref()))?
    }

    fn find_node(&self, pred: impl Fn(&pw::spa::utils::dict::DictRef) -> bool) -> Option<(u32, i64)> {
        let globals = self.globals.borrow();
        globals.iter().find_map(|g| {
            let props = Self::node_props(g)?;
            pred(props).then(|| {
                let serial = props
                    .get("object.serial")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(-1);
                (g.id, serial)
            })
        })
    }

    /// Bind the session manager's "default" metadata (WirePlumber creates it).
    fn default_metadata(&self) -> Result<pw::metadata::Metadata, CoreError> {
        let globals = self.globals.borrow();
        let global = globals
            .iter()
            .find(|g| {
                g.type_ == pw::types::ObjectType::Metadata
                    && g.props.as_ref().and_then(|p| {
                        let d: &pw::spa::utils::dict::DictRef = p.as_ref();
                        d.get("metadata.name")
                    }) == Some("default")
            })
            .ok_or_else(|| {
                CoreError::Audio("PipeWire session manager metadata not found".to_string())
            })?;
        self.registry
            .bind::<pw::metadata::Metadata, _>(global)
            .map_err(CoreError::from)
    }
}

fn audio_node_name(global: &StoredGlobal) -> Option<(&str, &str)> {
    let props = PwClient::node_props(global)?;
    let name = props.get("node.name")?;
    let class = props.get("media.class").unwrap_or("");
    Some((name, class))
}

/// Pulse-compatible source names: Audio/Source (+Virtual/Duplex) node names
/// plus "<sink>.monitor" for every sink — the same list `pactl list short
/// sources` produced.
pub fn pulse_sources() -> Vec<String> {
    let Ok(client) = PwClient::connect() else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for g in client.globals.borrow().iter() {
        let Some((name, class)) = audio_node_name(g) else {
            continue;
        };
        match class {
            "Audio/Source" | "Audio/Source/Virtual" | "Audio/Duplex" => {
                sources.push(name.to_string());
                if class == "Audio/Duplex" {
                    sources.push(format!("{name}.monitor"));
                }
            }
            "Audio/Sink" => sources.push(format!("{name}.monitor")),
            _ => {}
        }
    }
    sources.sort();
    sources.dedup();
    sources
}

/// Metadata values are stored as JSON `{"name": "..."}`; accept a bare name too.
fn metadata_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let name = serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|v| v["name"].as_str().map(str::to_owned))
        .unwrap_or_else(|| trimmed.to_string());
    (!name.is_empty()).then_some(name)
}

fn default_metadata_name(client: &PwClient, key: &'static str) -> Option<String> {
    let metadata = client.default_metadata().ok()?;
    let found = Rc::new(RefCell::new(None::<String>));
    let _listener = metadata
        .add_listener_local()
        .property({
            let found = found.clone();
            move |subject, k, _type, value| {
                if subject == 0 && k == Some(key) {
                    *found.borrow_mut() = value.map(str::to_owned);
                }
                0
            }
        })
        .register();
    client.roundtrip().ok()?;
    let value = found.borrow().clone();
    value.as_deref().and_then(metadata_name)
}

pub fn default_pulse_source() -> Option<String> {
    let client = PwClient::connect().ok()?;
    default_metadata_name(&client, "default.audio.source")
}

pub fn default_pulse_output_monitor() -> Option<String> {
    let client = PwClient::connect().ok()?;
    default_metadata_name(&client, "default.audio.sink").map(|sink| format!("{sink}.monitor"))
}

/// Retarget our capture stream, mirroring what `pactl move-source-output`
/// does through pipewire-pulse: write `target.object`/`target.node` for the
/// stream node into the session manager's "default" metadata, which relinks
/// it. A "<sink>.monitor" source resolves to the sink node, like pactl.
pub fn move_capture_to_pulse_source(source: &str, application_name: &str) -> Result<(), CoreError> {
    let client = PwClient::connect()?;
    let (stream_id, _) = client
        .find_node(|p| {
            p.get("media.class") == Some("Stream/Input/Audio")
                && p.get("application.name") == Some(application_name)
        })
        .ok_or_else(|| {
            CoreError::Audio("vividspektrum capture stream was not found in PipeWire".to_string())
        })?;
    let target_name = source.strip_suffix(".monitor").unwrap_or(source);
    let (target_id, target_serial) = client
        .find_node(|p| {
            p.get("node.name") == Some(target_name)
                && matches!(
                    p.get("media.class"),
                    Some("Audio/Sink" | "Audio/Source" | "Audio/Source/Virtual" | "Audio/Duplex")
                )
        })
        .filter(|(_, serial)| *serial >= 0)
        .ok_or_else(|| {
            CoreError::Audio(format!("audio source '{source}' was not found in PipeWire"))
        })?;
    let metadata = client.default_metadata()?;
    metadata.set_property(
        stream_id,
        "target.object",
        Some("Spa:Id"),
        Some(target_serial.to_string().as_str()),
    );
    metadata.set_property(
        stream_id,
        "target.node",
        Some("Spa:Id"),
        Some(target_id.to_string().as_str()),
    );
    client.roundtrip()?;
    Ok(())
}

struct UserData {
    format: spa::param::audio::AudioInfoRaw,
    producer: Mutex<SampleRingProducer>,
}

pub fn spawn_capture(target: Option<String>, producer: SampleRingProducer, application_name: String) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Err(e) = run_capture(target, producer, application_name) {
            eprintln!("pipewire capture ended: {}", e);
        }
    })
}

fn run_capture(target: Option<String>, producer: SampleRingProducer, application_name: String) -> Result<(), CoreError> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let data = UserData {
        format: Default::default(),
        producer: Mutex::new(producer),
    };
    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Music",
        "application.name" => application_name,
    };
    if let Some(t) = target {
        props.insert("target.object", t);
    }
    let stream = pw::stream::StreamBox::new(&core, "vividspektrum-capture", props)?;
    let _listener = stream
        .add_local_listener_with_user_data(data)
        .param_changed(|_, user_data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != pw::spa::param::ParamType::Format.as_raw() {
                return;
            }
            let (media_type, media_subtype) = match format_utils::parse_format(param) {
                Ok(v) => v,
                Err(_) => return,
            };
            if media_type != MediaType::Audio || media_subtype != MediaSubtype::Raw {
                return;
            }
            let _ = user_data.format.parse(param);
        })
        .process(|stream, user_data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            if datas.is_empty() {
                return;
            }
            let data = &mut datas[0];
            let bpe = mem::size_of::<f32>();
            let n_ch = user_data.format.channels().max(1) as usize;
            let frame_bytes = data.chunk().size() as usize;
            let n_frames = frame_bytes / (bpe * n_ch);
            if let Some(samples) = data.data() {
                let need = n_frames * n_ch * bpe;
                if samples.len() < need {
                    return;
                }
                let mut interleaved = Vec::with_capacity(n_frames * n_ch);
                for chunk in samples[..need].chunks_exact(bpe) {
                    interleaved.push(f32::from_le_bytes(chunk.try_into().unwrap()));
                }
                let _ = user_data.producer.lock().unwrap().push_interleaved(&interleaved, n_ch);
            }
        })
        .register()?;
    let mut audio_info = spa::param::audio::AudioInfoRaw::new();
    audio_info.set_format(spa::param::audio::AudioFormat::F32LE);
    let obj = pw::spa::pod::Object {
        type_: pw::spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: pw::spa::param::ParamType::EnumFormat.as_raw(),
        properties: audio_info.into(),
    };
    let values: Vec<u8> = pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(obj),
    )
    .unwrap()
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&values).unwrap()];
    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT
            | pw::stream::StreamFlags::MAP_BUFFERS
            | pw::stream::StreamFlags::RT_PROCESS,
        &mut params,
    )?;
    mainloop.run();
    Ok(())
}
