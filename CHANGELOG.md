# Changelog

## 1.3.1

- Removes shared locks from the VST3 audio processing path and sends SysEx using CoreMIDI
  event lists.
- Updates the editor to GPUI 0.3 and centres the MIDI input and output indicators.
- Firmware and SysEx messages are unchanged. If you already use v1.3.0, update only the VST3.

## 1.3.0

### VST3 Bridge

- Adds **Automation** mode for direct 12-bit control of each DAC. Draw an envelope for **DAC 1**
  through **DAC 8** in your DAW, or drag the percentage in the editor. The gate still follows notes.
- Lets each **Pitch** row follow an MPE voice or use **Mono** for last-note priority.
- Shows live DAC levels in a narrower editor with muted, colour-matched meters.
- Remembers the MIDI output in each project. If the saved device is offline, the bridge uses
  the first available output. Switching outputs releases held gates on the previous port.
- Paces SysEx updates for standard MIDI and sends the latest DAC values during fast automation.

### Firmware

- Preloads DAC values as a SysEx frame arrives. Once the frame is complete and valid, the
  firmware updates the gates and activates all eight DACs together.

### Upgrading

- Existing projects keep their saved routing. Only DAC levels are now automatable. Older
  automation lanes for routing and SysEx settings no longer control the plugin.
- The firmware now requires 19-byte full-state frames. If your bridge predates v1.1.0, update
  it before installing this firmware. The older 20-byte format is no longer supported.

## 1.2.1

- Keeps the VST3 editor at a fixed size when opening Settings or editing gate controls.
- Opens color-matched dropdowns over the gate grid, with each menu aligned to its cell.

## 1.2.0

- Rewrites the macOS VST3 bridge in Rust with a native GPUI editor.
- Preserves existing project settings, including MIDI mappings and the Fixed size and Efficient
  SysEx modes.
- Continues to work with firmware v1.1.0 and later.

## 1.1.1

- Adds a Settings panel for MIDI output and SysEx updates.
- Defaults to fixed-size SysEx updates. Choose Efficient to use shorter messages when possible.

## 1.1.0 - 2026-12-09

### Firmware and SysEx

- Packs all eight gates and eight 12-bit DAC values into a 19-byte full-state frame, saving one MIDI
  byte (0.32 ms) per full update.
- Accepts the older 20-byte full-state frames. Install the new firmware before updating the VST3
  bridge.
- Makes MIDI learn cancellation restore the saved note mapping and allows entering note learn from
  SysEx mode.
- Validates saved note mappings and rejects unsupported SysEx frame lengths.

### VST3 Bridge

- Keeps short gate pulses active for one audio block and respects DAC MIDI channel filters in CC
  mode.
- Applies MIDI port changes on the processing thread and preserves the selected output when
  reopening the editor.
- Keeps editor controls synchronized with host parameters and saves plugin state in a versioned
  format.

## 1.0.0 - 2026-05-17

Initial public release of tram8+.

### Firmware

- Adds custom firmware for the TRAM8 MIDI-to-CV module.
- Supports 8 gate outputs with independent MIDI note mappings.
- Provides velocity mode, where each DAC follows the velocity of the active note for its gate.
- Provides CC mode, where gates follow mapped notes while DACs track a fixed MIDI CC bank: CC 69-76
  map to DAC 0-7.
- Provides SysEx mode for direct DAW control of all gates and DAC outputs.
- Supports MIDI learn for assigning notes to gates from the hardware.
- Tracks held notes per gate so overlapping mapped notes release back to the previous held note.

### VST3 Bridge

- Adds a macOS VST3 plugin for sending MIDI-driven control data from a DAW to tram8+ over CoreMIDI.
- Provides per-gate channel and note filtering.
- Provides per-gate DAC modes: velocity, pitch, CC, and off.
- Supports DAC channel filtering for pitch mode and configurable CC numbers for CC mode.
- Preserves plugin state for gate mappings, DAC modes, DAC channels, and CC assignments.
- Shows MIDI input and output activity in the plugin UI.

### SysEx Protocol

- Adds a shared packed SysEx protocol for firmware and VST communication.
- Supports gate-only, coarse DAC, and full 12-bit DAC state messages.
- Supports targeted single-gate and single-DAC messages for lower-latency updates.
- Batches DAC and gate writes in firmware for faster application of full state updates.

### Releases

- Publishes firmware as `tram8-firmware.syx`.
- Publishes the macOS VST3 plugin as `tram8-bridge-macos.zip`.
- Uses a repo-level `VERSION` file as the release version source of truth.
- Validates release tags against `VERSION` before building release artifacts.
