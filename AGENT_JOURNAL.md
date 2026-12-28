# AGENT_JOURNAL.md — vividspektrum (hyprgram)

Append-only shared log for agents (claude, devin, codex, opencode, ...) working
on this repo. Newest entries at the bottom. See `AGENTS.md` for the codebase
overview. On starting work, read the recent entries relevant to your task
before changing anything; after meaningful work, append a compact entry in
the same format. Keep entries short — a journal, not a transcript.

Entry format:

```
## YYYY-MM-DD · <agent-name> · <short-topic>
- task: what you were doing
- found: key findings / decisions / problems hit
- status: done | in-progress | blocked (reason)
- next: what a follow-up agent should know
```

---

## 2026-12-10 · claude · scroll-glitch bug review + fix (multi-source GPU state)

- task: user reported a long-standing, hard-to-reproduce bug where the
  spectrogram's scroll position looks wrong right after switching presets or
  sources. Reviewed the codebase (both crates) and tracked it down.
- found: root cause was in `MultiSpectrogramPrimitive::prepare`
  (`spektrum/src/spectrogram.rs`). It matched GPU-side per-source state
  (`SourceGpuState`: texture, `write_row`, `scroll`) to logical sources by
  **Vec position**, growing/shrinking with plain `push`/`pop`. But:
  - `apply_profile` (`spektrum/src/linux.rs` and the duplicate in
    `windows.rs`) always tears down and recreates *every* `SourceSlot` —
    with a brand-new `pending_spectra` `Arc` — whenever the target profile
    defines `sources`, even if a source's target/config didn't change.
  - `RemoveSource(idx)` removes an arbitrary index from `app.sources`,
    shifting everything after it left by one.
  Both cases left a GPU slot holding the texture/`write_row` that belonged
  to a *different* logical source than the one now at that position. There
  *was* an `Arc`-pointer identity check (`spectra_changed`), but on a
  mismatch it recreated the texture and then still **copied the old (now
  unrelated) texture's pixels into the new one**, and never reset
  `write_row`/`scroll`. Net effect: switching presets/sources could show
  stale pixel content at the wrong scroll offset — exactly the reported bug.
  Reproduction was flaky because it depended on texture-size coincidence and
  frame timing relative to the slot swap.
- status: done — fixed by reconciling `pipeline.sources` to `self.sources`
  by `Arc` pointer identity every frame instead of by position/length
  (diff only in `spektrum/src/spectrogram.rs`, `MultiSpectrogramPrimitive`).
  A genuinely new source still gets a blank texture and inherits the
  group's current `write_row` (phase-aligned start, same as the existing
  `AddSource` behavior) instead of a stale copy or a jarring reset. Removed
  the now-dead `spectra_changed` recreate branch. `cargo check`, `cargo
  clippy` (no new warnings), `cargo test --workspace` (78 passed) all clean.
- next: if a scroll-start glitch is still reported after this fix, it is
  **not** this code path — suspect the single-source path instead
  (`SpectrogramPrimitive::prepare` in the same file), which still copies old
  pixel content across a bins/history resize (e.g. DSP-settings change)
  without reinterpreting it under the new bin mapping. That's a lesser,
  cosmetic issue (briefly-wrong-looking old data, not wrong scroll offset)
  and was deliberately left alone this pass. Did a broader review while in
  there — see the TODO backlog below for structural issues found but not
  fixed (out of scope for a bug-fix pass; handing off for a deliberate
  refactor).

---

## TODO backlog

### (low) Audio routing shells out to `pactl` and scrapes its text output
- **Where**: `spektrum-core/src/pipewire.rs` — `pulse_sources`,
  `default_pulse_source`, `default_pulse_output_monitor`,
  `move_capture_to_pulse_source`. The last one in particular greps
  `pactl list source-outputs` output for an exact
  `application.name = "..."` substring to find the stream to move.
- **Why it matters**: works today, but is fragile to `pactl` output-format
  or locale changes; no compile-time or test-time signal if it silently
  breaks.
- **Suggested approach**: not urgent. If source switching ever starts
  silently failing, this is the first place to look; consider using the
  `pipewire` crate (already a dependency) directly instead of shelling out.

The rest of the 2026-12-10 backlog (linux/windows App dedup, parallel
per-source Vecs, duplicate capture paths, IPC socket stealing,
hsl_to_rgb wrap) was completed 2026-12-28 — see entry below.

---

## 2026-12-28 · devin · backlog pass: platform dedup, per-source state, capture/IPC fixes

- task: worked the 2026-12-10 TODO backlog; items 1, 2, 3, 5, 6 done.
- did:
  - **linux/windows dedup (#1)**: new `spektrum/src/app.rs` (binary module
    next to `linux.rs`/`windows.rs`) owns `App<P: Platform>`, `Message`,
    `update`/`view`/`subscription`, `bootstrap`, `create_source_slot` and
    every `apply_*`/`sync_*` helper. `linux.rs` (~1350 → ~135 lines) and
    `windows.rs` (~1060 → ~80 lines) are now just a `Platform` impl +
    `run()`. `Platform` covers: `audio_sources()`, `default_output_target`
    /`default_input_target`, `source_label`, `spawn_capture`,
    `RETARGET_AFTER_SPAWN`, `ipc_receiver`, `extra_subscription`.
    `SourceSlot.capture_tx`/`capture_name` are gone — replaced by a
    `retarget: Arc<dyn Fn(&str) -> Result<(),String>>` closure
    (`RetargetFn`) so moving a capture is backend-agnostic.
  - **#2**: the 7 parallel `source_*` Vecs in `SettingsState` are now one
    `sources: Vec<SourceSettings>`; per-field resize/insert/remove
    bookkeeping at ~10 sites became single-vec ops plus a
    `sync_source_settings` helper in `app.rs`.
  - **#3**: `kde_overlay` is still a documented binary (README) — kept it,
    ported to `sample_ring_pair` + `pipewire::spawn_capture`. Mutex
    `SampleRing` deleted entirely; `cpal.rs` also moved to the lock-free
    producer (wrapped in `Arc<Mutex<>>` so it survives stream rebuilds on
    retarget). `spawn_capture_lockfree` renamed to `spawn_capture` (only
    path left); ring tests rewritten against the pair.
  - **#5**: `spawn_ipc_server` probe-connects to the socket before
    `remove_file`+`bind`; a second instance warns (`already owned by
    another instance; IPC disabled`) instead of stealing it. Verified live
    with two concurrent instances.
  - **#6**: `hsl_to_rgb` hue wrap is `t.rem_euclid(1.0)` instead of clamp.
- drift bugs fixed by unification (windows copy had fallen behind):
  - windows `apply_profile` did not re-apply CLI spectrum overrides and
    kept the old `dev.scroll_right_to_left` on profile switch;
  - windows `apply_advanced` never recomputed overlay lines after
    f-min/f-max/freq-scale changes;
  - windows `Delete*` failures were silent (no eprintln/error_msg);
  - windows gains session autosave/restore (`config_dirty` + tick save,
    `initial_profile` session restore) — it was linux-only before;
  - linux bug in `current_profile`: per-source `sources[].source` looked
    up `source_targets` by *target* value among *label* keys, so
    multi-source saves always wrote `source: None`. Now stores
    `Some(s.target.clone())`.
- windows behavior changes to be aware of: empty/new-source capture
  target now opens the default output instead of failing a name lookup;
  `settings.dsp_settings` starts at "default".
- verification: `cargo check`/`clippy` clean on linux **and**
  `--target x86_64-pc-windows-gnu` (warning count identical to baseline:
  11, all pre-existing); `cargo test --workspace` 77 passed (was 78 — one
  mutex-`SampleRing` test removed with the type). Smoke test on Hyprland:
  app starts, restores session, binds IPC, renders 8s no error.
- status: done — backlog now only holds the pactl-scraping item above.
- next: windows side compiles under `x86_64-pc-windows-gnu` but the
  merged path was never *run* on Windows — first real windows build will
  surface any runtime quirks. `Platform` is the seam for a future
  macOS/other backend.
