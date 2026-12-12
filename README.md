# tram8+

Custom firmware for the [TRAM8](https://github.com/kay-lpzw/TRAM8) MIDI-to-CV module. Adds multiple
operating modes, MIDI learn, and a packed SysEx protocol for direct DAW control. Also includes an
optional VST3 plugin for bridging a DAW to the hardware.

## Firmware Modes

| Mode | Description |
|------|-------------|
| Velocity | Gate on/off from note events, DAC outputs note velocity as 0–5V |
| CC | Gates follow mapped notes. CC 69–76 drive DAC outputs 1–8 at 0–5V |
| SysEx | Direct control of all 8 gates and 12-bit DAC values via packed SysEx messages |

In Velocity and CC modes, MIDI learn assigns one note per gate. The first note sets the
shared MIDI channel for all eight gates.

### Install

Download `tram8-firmware.syx` from the [latest release](../../releases/latest), start the module
in bootloader mode, and send the file with a MIDI SysEx tool.

## VST3 Plugin

Optional companion plugin that receives MIDI in the DAW and sends packed SysEx to the hardware via
CoreMIDI. Each row has its own channel, note, and DAC mode (Velocity, Pitch, CC, Off, or Automation).

<p align="center">
  <img src="assets/tram8-dac-levels.png" width="494"
       alt="tram8+ editor with velocity, pitch, CC and automation level meters">
</p>

The bar at the right of each row shows the DAC level calculated by the plugin. Its colour
matches the selected mode. **Off** hides the meter.

Open **Settings** to choose a **MIDI output** and a **SysEx update** mode. **Fixed size** is the
default for consistent update timing. Choose **Efficient** to send shorter messages when possible.
The bridge paces updates for standard MIDI. During fast automation it keeps the latest DAC values
and buffers up to four pending gate changes. Faster bursts can lose intermediate gate transitions.
Use v1.1.0 or later of both the plugin and firmware for 19-byte full updates.
Select **SysEx** on the module (fourth menu position).

To draw a CV envelope in Ableton Live, set **DAC Mode** to **Automation**. Click the percentage
under **Control** to select the corresponding parameter, **DAC 1** through **DAC 8**. Drag up
or down to set the level, or hold Shift while dragging for fine adjustments. If Live doesn't select
the parameter, enable **Configure** on the device and move the control. The gate still follows
notes. The other DAC modes ignore the automation lane.

To route MPE voices, enable **MPE Mode** on the plugin in Ableton Live. With Live's lower zone,
set **DAC Mode** to **Pitch**, **DAC Ch** to **1** and **Control** to **Voice 1**. The gate and
pitch output follow MIDI channel 2. Voice 2 follows channel 3, and so on. Set the number of
member channels in Live to cover the highest voice you use. Choose **Mono** for last-note priority.

### Install

Download `tram8-bridge-macos.zip` from the [latest release](../../releases/latest), unzip, and copy
`tram8-bridge.vst3` to `~/Library/Audio/Plug-Ins/VST3/`. Then remove the quarantine flag:

```sh
xattr -cr ~/Library/Audio/Plug-Ins/VST3/tram8-bridge.vst3
```

## Building

### Firmware

Requires `avr-gcc` toolchain. See `firmware/Makefile`.

### VST3 Plugin (macOS)

Requires rustup, Xcode, and its Metal toolchain. Rustup selects the compiler,
rustfmt, and Clippy versions from `rust-toolchain.toml`. If Command Line Tools are selected,
prefix the commands with `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`.

```sh
make -C vst
make -C vst test lint
make -C vst preview
```

The signed bundle is at `vst/build/tram8-bridge.vst3`. The preview opens the
same editor in a standalone window for layout and control checks.
The build checks the GPUI and macOS backend archives against `vst/gpui.sha256` and applies
`vst/gpui-appkit.patch`. VST3 attaches the editor synchronously to a DAW-owned NSView.
The host keeps its own application delegate and event loop.

## Project Structure

```
firmware/       AVR firmware (C)
protocol/       Shared SysEx message definitions
vst/
  src/          VST3 plugin, MIDI engine and GPUI editor (Rust)
```
