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

## TODO backlog — handed off, not started

These are design-level issues found during the 2026-12-10 review, not bugs
in the sense of "wrong output right now" (except where noted). Pick one,
read the referenced code, and append a journal entry when you start/finish.

### 1. (high) `linux.rs` / `windows.rs` are near-duplicate App implementations
- **Where**: `spektrum/src/linux.rs` (~1350 lines) and `spektrum/src/windows.rs`
  (~1060 lines). `apply_profile`, `create_source_slot`, the whole `update()`
  match arms, `restart_dsp`, `sync_active_source_settings`, etc. are
  substantially copy-pasted between the two platform files.
- **Why it matters**: every bug living in this layer (like the one fixed
  above) has to be hunted down and fixed twice, and the two copies will keep
  drifting — a fix applied to one can silently not exist on the other
  platform. This is the single biggest maintainability risk in the app
  crate.
- **Suggested approach**: extract a platform-agnostic module (e.g. `app.rs`)
  owning `App`, `Message`, `update()`, and all `apply_*`/`sync_*` helpers,
  parameterized by a small trait for the few genuinely platform-specific
  operations (spawn capture / move capture to a target — pipewire on Linux,
  cpal on Windows; window creation — `iced_layershell` vs plain `iced`).
  `linux.rs`/`windows.rs` should shrink to just that trait impl + `main()`
  wiring.

### 2. (high) Parallel per-source `Vec<T>` fields in `SettingsState`
- **Where**: `spektrum/src/settings.rs:245-251` — `SettingsState` has
  `source_labels`, `source_selections`, `source_contrasts`,
  `source_saturations`, `source_opacities`, `source_gammas`,
  `source_colormaps`: 7 separate `Vec`s, all indexed by source id and kept
  in sync by hand (manual `.resize()` / `.insert()` / `.remove()` at ~140
  call sites total across `linux.rs`, `windows.rs`, `settings.rs`).
- **Why it matters**: this is the same positional-correspondence bug class
  just fixed in `spectrogram.rs` (item 1 in the entry above), just one layer
  up — `AddSource`/`RemoveSource` have to touch all 7 Vecs in lockstep, and
  it is easy to add an 8th per-source setting later and forget one of them,
  or to get an index wrong on removal.
- **Suggested approach**: introduce `struct SourceSettings { label,
  selection, contrast, saturation, opacity, gamma, colormap }` and replace
  the 7 Vecs with one `Vec<SourceSettings>`. Collapse the per-field
  accessor code at each call site accordingly.

### 3. (medium) Duplicate capture functions + vestigial `SampleRing` mutex path
- **Where**: `spektrum-core/src/pipewire.rs` — `run_capture` (line 203) and
  `run_capture_lockfree` (line 113) are ~90-line near-duplicates. `run_capture`
  and the mutex-based `SampleRing` (`spektrum-core/src/ring.rs:61`) are now
  only reachable from `spektrum/src/bin/kde_overlay.rs` — a binary earlier
  journal history (see git log `44c96bf`) says was dropped from the release
  workflow, but it still compiles today via Cargo's automatic
  `src/bin/*.rs` binary discovery (no `[[bin]]` entry excludes it).
- **Why it matters**: dead-ish weight and a second code path that can bit-rot
  without anyone noticing (it doesn't ship, so nobody will see it break).
- **Suggested approach**: decide if `kde_overlay` is still wanted. If not,
  delete it along with `run_capture` and the mutex `SampleRing` (keep only
  `SampleRingProducer`/`SampleRingConsumer`, the lock-free path everything
  else uses). If it is wanted, at least dedupe the two capture functions.

### 4. (low) Audio routing shells out to `pactl` and scrapes its text output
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

### 5. (low) Fixed IPC socket path is stealable by a second instance
- **Where**: `spektrum/src/ipc.rs:7` — `SOCKET_PATH = "/tmp/vividspektrum.sock"`.
  `spawn_ipc_server` unconditionally `remove_file`s then `bind`s on startup,
  with no instance-uniqueness check.
- **Why it matters**: running two `vividspektrum` instances at once (e.g. for
  two monitors) means the second one silently deletes and rebinds the
  first's control socket — external IPC tooling now talks to the wrong
  process with no warning from either side.
- **Suggested approach**: suffix the path with the PID, or probe-connect to
  the existing socket before removing it and warn/skip binding if another
  instance already owns it.

### 6. (low) `hsl_to_rgb` hue wraparound bug (cosmetic, IPC-only)
- **Where**: `spektrum/src/ipc.rs:311` — `hsl_to_rgb`'s inner `hue_to_rgb`
  closure clamps `t` to `[0,1]` instead of wrapping it modulo 1 before
  checking the 1/6, 1/2, 2/3 breakpoints.
- **Why it matters**: only reachable via the IPC `colormap-stops`/
  `colormap-save` commands with `light-contrast`/`chroma-scale` adjustments;
  skews the result for stops with hue near the 0°/360° wrap (reds/magentas).
- **Suggested approach**: replace the clamp with `t.rem_euclid(1.0)`.
