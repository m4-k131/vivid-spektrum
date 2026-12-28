//! Live-session checks for the PipeWire registry/metadata queries in
//! `pipewire.rs`. Needs a running PipeWire daemon with a session manager
//! (WirePlumber), so it is `#[ignore]`d: run with
//! `cargo test -p spektrum-core --test pw_queries -- --ignored --nocapture`.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::process::Command;

struct Dump {
    /// node name -> node id
    nodes: HashMap<String, u32>,
    /// (output node, input node) link pairs
    links: Vec<(u32, u32)>,
    stream_id: Option<u32>,
}

fn dump(app_name: &str) -> Dump {
    let out = Command::new("pw-dump").output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut d = Dump {
        nodes: HashMap::new(),
        links: Vec::new(),
        stream_id: None,
    };
    for o in v.as_array().unwrap() {
        let p = &o["info"]["props"];
        match o["type"].as_str() {
            Some("PipeWire:Interface:Node") => {
                if let Some(name) = p["node.name"].as_str() {
                    d.nodes.insert(name.to_string(), o["id"].as_u64().unwrap() as u32);
                }
                if p["media.class"].as_str() == Some("Stream/Input/Audio")
                    && p["application.name"].as_str() == Some(app_name)
                {
                    d.stream_id = Some(o["id"].as_u64().unwrap() as u32);
                }
            }
            Some("PipeWire:Interface:Link") => d.links.push((
                p["link.output.node"].as_u64().unwrap_or(0) as u32,
                p["link.input.node"].as_u64().unwrap_or(0) as u32,
            )),
            _ => {}
        }
    }
    d
}

/// Node ids our stream is currently linked to.
fn linked_nodes(d: &Dump) -> Vec<u32> {
    let Some(sid) = d.stream_id else {
        return Vec::new();
    };
    d.links
        .iter()
        .filter_map(|&(o, i)| (o == sid).then_some(i).or((i == sid).then_some(o)))
        .collect()
}

#[test]
#[ignore]
fn retarget() {
    let (producer, _consumer) = spektrum_core::ring::sample_ring_pair(1 << 16);
    let _handle = spektrum_core::pipewire::spawn_capture(
        None,
        producer,
        "vividspektrum-test-retarget".into(),
    );

    let mut before = Dump {
        nodes: HashMap::new(),
        links: Vec::new(),
        stream_id: None,
    };
    for _ in 0..40 {
        before = dump("vividspektrum-test-retarget");
        if !linked_nodes(&before).is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!linked_nodes(&before).is_empty(), "stream never linked");
    println!("links before move: {:?}", linked_nodes(&before));

    // Pick a source resolving to a node we are not already linked to.
    let target = spektrum_core::pipewire::pulse_sources()
        .into_iter()
        .find(|name| {
            let resolved = name.strip_suffix(".monitor").unwrap_or(name);
            before
                .nodes
                .get(resolved)
                .is_some_and(|id| !linked_nodes(&before).contains(id))
        });
    let Some(target) = target else {
        eprintln!("only one audio source on this system; skipping");
        return;
    };

    spektrum_core::pipewire::move_capture_to_pulse_source(&target, "vividspektrum-test-retarget")
        .expect("move failed");

    let mut after = Vec::new();
    for _ in 0..40 {
        let d = dump("vividspektrum-test-retarget");
        after = linked_nodes(&d);
        if !after.is_empty() && after != linked_nodes(&before) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    println!("links after move to '{target}': {after:?}");
    assert!(!after.is_empty(), "stream lost all links after move");
    assert_ne!(linked_nodes(&before), after, "links did not change");
}
