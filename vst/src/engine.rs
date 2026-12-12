pub const GATES: usize = 8;
pub const FRAME_BYTES: usize = 19;
pub const STATE_MAGIC: i32 = 0x54523853;
const LEGACY_STATE_BYTES: usize = GATES * 20;
const V1_STATE_BYTES: usize = 8 + LEGACY_STATE_BYTES;
const V2_STATE_BYTES: usize = V1_STATE_BYTES + 4;
const V3_STATE_BYTES: usize = V2_STATE_BYTES + 4;
const V4_STATE_BYTES: usize = V3_STATE_BYTES + (1 + GATES) * 4;
pub const STATE_BYTES: usize = V4_STATE_BYTES + GATES * 4;
pub const AUTOMATION: i32 = 4;
pub const DAC_BASE: u32 = 2800;
pub const DAC_MAX: u16 = 4095;
pub const PITCH_VOICE_FIELD: usize = 5;
pub const CC_BASE: u32 = 600;
pub const CC_COUNT: u32 = 16 * 128;
pub const RANGES: [std::ops::RangeInclusive<i32>; 6] =
    [-1..=15, -1..=127, 0..=AUTOMATION, -1..=15, 0..=127, 0..=15];
pub const MODES: [&str; 5] = ["Velocity", "Pitch", "CC", "Off", "Automation"];
pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SysExMode {
    Efficient,
    #[default]
    FixedSize,
}

impl SysExMode {
    pub const CHOICES: [Self; 2] = [Self::Efficient, Self::FixedSize];

    pub fn label(self) -> &'static str {
        match self {
            Self::Efficient => "Efficient",
            Self::FixedSize => "Fixed size",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate(pub [i32; 6]);

impl Gate {
    pub fn mpe_manager(self) -> i32 {
        if self.0[3] == 15 {
            15
        } else {
            0
        }
    }

    pub fn mpe_channel(self) -> Option<i32> {
        let voice = self.0[PITCH_VOICE_FIELD];
        if self.0[2] != 1 || voice == 0 {
            return None;
        }
        Some(if self.mpe_manager() == 15 {
            15 - voice
        } else {
            voice
        })
    }
}

pub fn defaults() -> [Gate; GATES] {
    std::array::from_fn(|i| Gate([-1, 60 + i as i32, 0, -1, 1, 0]))
}

pub fn dac_index(id: u32) -> Option<usize> {
    let index = id.checked_sub(DAC_BASE)? as usize;
    (index < GATES).then_some(index)
}

pub fn dac_code(value: f64) -> u16 {
    (value.clamp(0., 1.) * f64::from(DAC_MAX)).round() as u16
}

pub fn dac_normalized(code: u16) -> f64 {
    f64::from(code) / f64::from(DAC_MAX)
}

pub fn pitch_name(note: i32) -> String {
    format!(
        "{}{} ({note})",
        NOTE_NAMES[note as usize % 12],
        note / 12 - 2
    )
}

pub fn label(field: usize, value: i32) -> String {
    match (field, value) {
        (0 | 1 | 3, -1) => "Any".into(),
        (0 | 3, _) => (value + 1).to_string(),
        (1, _) => pitch_name(value),
        (2, _) => MODES[value as usize].into(),
        (PITCH_VOICE_FIELD, 0) => "Mono".into(),
        (PITCH_VOICE_FIELD, voice) => format!("Voice {voice}"),
        _ => value.to_string(),
    }
}

pub fn versioned_state_len(version: i32) -> Option<usize> {
    match version {
        1 => Some(V1_STATE_BYTES),
        2 => Some(V2_STATE_BYTES),
        3 => Some(V3_STATE_BYTES),
        4 => Some(V4_STATE_BYTES),
        5 => Some(STATE_BYTES),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectState {
    pub gates: [Gate; GATES],
    pub automation: [u16; GATES],
    pub mode: SysExMode,
    // None follows the default destination. Zero is an explicit no-output choice.
    pub midi_output: Option<i32>,
}

pub fn encode(state: ProjectState) -> ([u8; STATE_BYTES], usize) {
    let voices = state.gates.map(|g| g.0[PITCH_VOICE_FIELD]);
    let version = match (voices != [0; GATES], state.midi_output, state.mode) {
        _ if state.automation != [0; GATES] || state.gates.iter().any(|g| g.0[2] == AUTOMATION) => {
            5
        }
        (true, _, _) => 4,
        (false, Some(_), _) => 3,
        (false, None, SysExMode::Efficient) => 2,
        (false, None, SysExMode::FixedSize) => 1,
    };
    let mut bytes = [0; STATE_BYTES];
    for (out, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
        [STATE_MAGIC, version]
            .into_iter()
            .chain(
                state
                    .gates
                    .into_iter()
                    .flat_map(|Gate([ch, key, mode, dac_ch, cc, _])| [ch, key, mode, dac_ch, cc]),
            )
            .chain([i32::from(state.mode == SysExMode::FixedSize)])
            .chain([
                state.midi_output.unwrap_or_default(),
                i32::from(state.midi_output.is_some()),
            ])
            .chain(voices)
            .chain(state.automation.map(i32::from)),
    ) {
        *out = word.to_le_bytes();
    }
    (bytes, versioned_state_len(version).unwrap())
}

pub fn decode(bytes: &[u8]) -> Option<ProjectState> {
    let (gate_bytes, stride, mode, midi_output) = if bytes.starts_with(&STATE_MAGIC.to_le_bytes()) {
        let version = i32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
        if versioned_state_len(version)? != bytes.len() {
            return None;
        }
        let mode = match &bytes[V1_STATE_BYTES..bytes.len().min(V2_STATE_BYTES)] {
            [] | [1, 0, 0, 0] => SysExMode::FixedSize,
            [0, 0, 0, 0] => SysExMode::Efficient,
            _ => return None,
        };
        let has_output = if version >= 4 {
            match bytes[V3_STATE_BYTES..V3_STATE_BYTES + 4] {
                [0, 0, 0, 0] => false,
                [1, 0, 0, 0] => true,
                _ => return None,
            }
        } else {
            version == 3
        };
        let midi_output = if has_output {
            Some(i32::from_le_bytes(
                bytes[V2_STATE_BYTES..V3_STATE_BYTES].try_into().ok()?,
            ))
        } else {
            None
        };
        (&bytes[8..V1_STATE_BYTES], 20, mode, midi_output)
    } else {
        match bytes.len() {
            LEGACY_STATE_BYTES => (bytes, 20, SysExMode::FixedSize, None),
            96 => (bytes, 12, SysExMode::FixedSize, None),
            _ => return None,
        }
    };
    let mut gates = defaults();
    for (gate, words) in gates.iter_mut().zip(gate_bytes.chunks_exact(stride)) {
        for (field, &word) in words.as_chunks::<4>().0.iter().enumerate() {
            let value = i32::from_le_bytes(word);
            gate.0[field] = match field {
                0 | 3 => value.clamp(-1, 15),
                1 => value.clamp(-1, 127),
                2 if value == AUTOMATION && bytes.len() == STATE_BYTES => AUTOMATION,
                2 if !(0..AUTOMATION).contains(&value) => 0,
                4 => value.clamp(0, 127),
                _ => value,
            };
        }
    }
    if let Some(voices) = bytes.get(V3_STATE_BYTES + 4..V4_STATE_BYTES) {
        for (gate, &voice) in gates.iter_mut().zip(voices.as_chunks::<4>().0) {
            gate.0[PITCH_VOICE_FIELD] = i32::from_le_bytes(voice).clamp(0, 15);
        }
    }
    let mut automation = [0; GATES];
    if let Some(values) = bytes.get(V4_STATE_BYTES..) {
        for (dac, &word) in automation.iter_mut().zip(values.as_chunks::<4>().0) {
            *dac = i32::from_le_bytes(word).clamp(0, i32::from(DAC_MAX)) as u16;
        }
    }
    Some(ProjectState {
        gates,
        automation,
        mode,
        midi_output,
    })
}

#[derive(Clone, Copy, Default)]
struct Note {
    channel: u8,
    pitch: u8,
    velocity: u8,
}

#[derive(Default)]
struct Held {
    notes: [Note; 16],
    len: usize,
}

impl Held {
    fn remove(&mut self, channel: u8, pitch: u8) {
        if let Some(index) = self.notes[..self.len]
            .iter()
            .position(|n| n.channel == channel && n.pitch == pitch)
        {
            self.notes.copy_within(index + 1..self.len, index);
            self.len -= 1;
        }
    }

    fn push(&mut self, note: Note) {
        self.remove(note.channel, note.pitch);
        if self.len < self.notes.len() {
            self.notes[self.len] = note;
            self.len += 1;
        }
    }

    fn top(&self) -> Option<Note> {
        self.notes[..self.len].last().copied()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Output {
    pub mask: u8,
    pub dac: [u16; GATES],
    mode: SysExMode,
    full_mask: u8,
}

pub struct Engine {
    pub gates: [Gate; GATES],
    pub automation: [u16; GATES],
    pub sysex_mode: SysExMode,
    held: [Held; GATES],
    pitch_held: [Held; GATES],
    current: Output,
    pulse: Output,
    pulse_velocity: u8,
    cc: [[u8; 128]; 16],
    any_cc: [u8; 128],
    cc_offsets: [i32; 128],
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            gates: defaults(),
            automation: [0; GATES],
            sysex_mode: SysExMode::default(),
            held: Default::default(),
            pitch_held: Default::default(),
            current: Output::default(),
            pulse: Output::default(),
            pulse_velocity: 0,
            cc: [[0; 128]; 16],
            any_cc: [0; 128],
            cc_offsets: [-1; 128],
        }
    }
}

const PITCH: [u16; 61] = [
    0x0000, 0x0440, 0x0880, 0x0CD0, 0x1110, 0x1550, 0x19A0, 0x1DE0, 0x2220, 0x2660, 0x2AA0, 0x2EF0,
    0x3330, 0x3770, 0x3BC0, 0x4000, 0x4440, 0x4880, 0x4CC0, 0x5110, 0x5550, 0x5990, 0x5DE0, 0x6220,
    0x6660, 0x6AA0, 0x6EE0, 0x7330, 0x7770, 0x7BB0, 0x8000, 0x8440, 0x8880, 0x8CC0, 0x9100, 0x9550,
    0x9990, 0x9DD0, 0xA220, 0xA660, 0xAAA0, 0xAEE0, 0xB320, 0xB770, 0xBBB0, 0xBFF0, 0xC440, 0xC880,
    0xCC80, 0xD100, 0xD550, 0xD990, 0xDDD0, 0xE210, 0xE660, 0xEAA0, 0xEEE0, 0xF320, 0xF760, 0xFBB0,
    0xFFF0,
];

impl Engine {
    pub fn begin_block(&mut self) {
        self.pulse.mask = 0;
        self.pulse_velocity = 0;
        self.cc_offsets.fill(-1);
    }

    pub fn reset_runtime(&mut self) {
        *self = Self {
            gates: self.gates,
            automation: self.automation,
            sysex_mode: self.sysex_mode,
            ..Self::default()
        };
    }

    fn cc_value(&self, gate: usize) -> u16 {
        let [_, _, _, channel, cc, _] = self.gates[gate].0;
        let values = if channel < 0 {
            &self.any_cc
        } else {
            &self.cc[channel as usize]
        };
        u16::from(values[cc as usize]) << 5
    }

    pub fn configure(&mut self, gate: usize, field: usize, value: i32) {
        if gate >= GATES
            || !RANGES
                .get(field)
                .is_some_and(|range| range.contains(&value))
        {
            return;
        }
        if self.gates[gate].0[field] == value {
            return;
        }
        let old_member = self.gates[gate].mpe_channel();
        self.gates[gate].0[field] = value;
        let member = self.gates[gate].mpe_channel();
        let mode = self.gates[gate].0[2];
        let bit = 1 << gate;
        if old_member != member || member.is_none() && matches!(field, 0 | 1) {
            self.held[gate].len = 0;
            self.current.mask &= !bit;
            self.pulse.mask &= !bit;
            self.pulse_velocity &= !bit;
            if mode == 0 {
                self.current.dac[gate] = 0;
            }
        }
        if field == 2 {
            self.pulse_velocity &= !bit;
        }
        if old_member != member || field == 2 || field == 3 && mode == 1 && member.is_none() {
            self.pitch_held[gate].len = 0;
            self.current.dac[gate] = match mode {
                0 => u16::from(self.held[gate].top().map_or(0, |n| n.velocity)) << 5,
                2 => self.cc_value(gate),
                _ => 0,
            };
        } else if matches!(field, 3 | 4) && mode == 2 {
            self.current.dac[gate] = self.cc_value(gate);
        }
    }

    pub fn param(&mut self, id: u32, value: f64, offset: i32) {
        if !value.is_finite() {
            return;
        }
        if let Some(gate) = dac_index(id) {
            self.automation[gate] = dac_code(value);
        } else if let Some(index) = id.checked_sub(CC_BASE).filter(|i| *i < CC_COUNT) {
            let channel = (index / 128) as usize;
            let cc = (index % 128) as usize;
            let value = (value.clamp(0., 1.) * 127.).round() as u8;
            self.cc[channel][cc] = value;
            let newest = offset >= self.cc_offsets[cc];
            if newest {
                self.any_cc[cc] = value;
                self.cc_offsets[cc] = offset;
            }
            for (gate, Gate([_, _, mode, dac_channel, cc_num, _])) in
                self.gates.into_iter().enumerate()
            {
                if mode == 2
                    && cc_num == cc as i32
                    && (dac_channel == channel as i32 || dac_channel == -1 && newest)
                {
                    self.current.dac[gate] = u16::from(value) << 5;
                }
            }
        }
    }

    pub fn note(&mut self, channel: i16, pitch: i16, velocity: f32) {
        if !(0..16).contains(&channel) || !(0..128).contains(&pitch) || !velocity.is_finite() {
            return;
        }
        let on = velocity > 0.0;
        let note = Note {
            channel: channel as u8,
            pitch: pitch as u8,
            velocity: (velocity.clamp(0.0, 1.0) * 127.0).round() as u8,
        };
        let channel = i32::from(channel);
        for (gate, config) in self.gates.into_iter().enumerate() {
            let [ch, key, mode, dac_ch, _, _] = config.0;
            let member = config.mpe_channel();
            let bit = 1 << gate;
            if member.map_or(
                (ch == -1 || ch == channel) && (key == -1 || key == i32::from(pitch)),
                |member| member == channel,
            ) {
                if on {
                    self.held[gate].push(note);
                    if self.current.mask & bit == 0 {
                        self.pulse.mask |= bit;
                    }
                    self.current.mask |= bit;
                    if mode == 0 {
                        self.current.dac[gate] = u16::from(note.velocity) << 5;
                    }
                } else {
                    self.held[gate].remove(note.channel, note.pitch);
                    let top = self.held[gate].top();
                    if top.is_none() {
                        if mode == 0 && self.current.mask & self.pulse.mask & bit != 0 {
                            self.pulse_velocity |= bit;
                            self.pulse.dac[gate] = self.current.dac[gate];
                        }
                        self.current.mask &= !bit;
                    }
                    if mode == 0 {
                        self.current.dac[gate] = u16::from(top.map_or(0, |n| n.velocity)) << 5;
                    }
                }
            }
            if mode == 1 && member.map_or(dac_ch == -1 || dac_ch == channel, |m| m == channel) {
                if on {
                    self.pitch_held[gate].push(note);
                } else {
                    self.pitch_held[gate].remove(note.channel, note.pitch);
                }
                let top = if on {
                    Some(note)
                } else {
                    self.pitch_held[gate].top()
                };
                if let Some(pitch) = top {
                    self.current.dac[gate] = PITCH[usize::from(pitch.pitch.min(60))] >> 4;
                }
            }
        }
    }

    pub fn output(&self) -> Output {
        let mut out = self.current;
        out.mask |= self.pulse.mask;
        out.mode = self.sysex_mode;
        for (gate, dac) in out.dac.iter_mut().enumerate() {
            let mode = self.gates[gate].0[2];
            if mode == AUTOMATION {
                *dac = self.automation[gate];
            }
            if matches!(mode, 1 | AUTOMATION) {
                out.full_mask |= 1 << gate;
            }
            if self.pulse_velocity & !self.current.mask & (1 << gate) != 0 {
                *dac = self.pulse.dac[gate];
            }
        }
        out
    }
}

impl Output {
    pub fn release(self) -> Option<[u8; 6]> {
        (self.mask != 0).then_some([0xf0, 0x7d, 0x10, 0, 0, 0xf7])
    }

    pub fn frame(self, prev: Option<Self>, buf: &mut [u8; FRAME_BYTES]) -> Option<usize> {
        let out = self;
        let prev = prev.filter(|p| p.mode == out.mode);
        if prev.is_some_and(|p| p.mask == out.mask && p.dac == out.dac) {
            return None;
        }
        let mut dac_changed = true;
        buf[..3].copy_from_slice(&[0xf0, 0x7d, 0x10]);
        let fixed = out.mode == SysExMode::FixedSize;
        if let Some(prev) = prev.filter(|_| !fixed) {
            let gates = out.mask ^ prev.mask;
            let mut dacs = out
                .dac
                .iter()
                .zip(prev.dac)
                .enumerate()
                .filter(|(_, (a, b))| **a != *b);
            let first = dacs.next();
            dac_changed = first.is_some();
            match (gates, first) {
                (g, None) if g.is_power_of_two() => {
                    buf[2] =
                        (if out.mask & g != 0 { 0x20 } else { 0x30 }) | g.trailing_zeros() as u8;
                    buf[3] = 0xf7;
                    return Some(4);
                }
                (0, Some((gate, (&dac, _)))) if dacs.next().is_none() => {
                    let full = out.full_mask & (1 << gate) != 0;
                    buf[2] = (if full { 0x50 } else { 0x40 }) | gate as u8;
                    buf[3] = (dac >> 5) as u8;
                    buf[4] = (dac & 31) as u8;
                    let end = if full { 5 } else { 4 };
                    buf[end] = 0xf7;
                    return Some(end + 1);
                }
                _ => {}
            }
        }
        buf[3] = out.mask & 127;
        if fixed || (dac_changed && out.full_mask != 0) {
            buf[2] = 0x11;
            for (&dac, byte) in out.dac.iter().zip(&mut buf[4..12]) {
                *byte = (dac >> 5) as u8;
            }
            let low = out.dac.iter().enumerate().fold(0u64, |bits, (i, dac)| {
                bits | (u64::from(dac & 31) << (5 * i))
            });
            for (i, byte) in buf[12..18].iter_mut().enumerate() {
                *byte = ((low >> (7 * i)) & 127) as u8;
            }
            buf[17] |= (out.mask & 0x80) >> 2;
            buf[18] = 0xf7;
            return Some(FRAME_BYTES);
        }
        buf[4] = out.mask >> 7;
        let mut end = 5;
        if dac_changed {
            for (&dac, byte) in out.dac.iter().zip(&mut buf[5..13]) {
                *byte = (dac >> 5) as u8;
            }
            end = 13;
        }
        buf[end] = 0xf7;
        Some(end + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(engine: &Engine, last: &mut Option<Output>) -> Vec<u8> {
        let mut bytes = [0; FRAME_BYTES];
        let output = engine.output();
        let len = output.frame(*last, &mut bytes).unwrap();
        *last = Some(output);
        bytes[..len].to_vec()
    }

    #[test]
    fn overlapping_velocity_and_short_pulses() {
        let mut last = None;
        let mut e = Engine {
            sysex_mode: SysExMode::Efficient,
            ..Engine::default()
        };
        e.configure(0, 1, -1);
        e.note(0, 60, 1.0);
        e.note(0, 72, 0.5);
        assert_eq!(
            send(&e, &mut last),
            [0xf0, 0x7d, 0x10, 1, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0xf7]
        );
        e.begin_block();
        e.note(0, 72, 0.0);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x40, 127, 0xf7]);
        e.note(0, 60, 0.0);
        send(&e, &mut last);
        e.begin_block();
        e.note(0, 72, 0.5);
        e.note(0, 72, 0.0);
        assert_eq!(send(&e, &mut last)[3..6], [1, 0, 64]);
        e.begin_block();
        assert_eq!(send(&e, &mut last)[3..6], [0, 0, 0]);
        assert!(e.output().frame(last, &mut [0; FRAME_BYTES]).is_none());
    }

    #[test]
    fn disconnect_releases_sent_gates_and_resends_held_notes() {
        for mode in SysExMode::CHOICES {
            let mut last = None;
            let mut e = Engine {
                sysex_mode: mode,
                ..Engine::default()
            };
            send(&e, &mut last);
            assert_eq!(last.take().and_then(Output::release), None);
            e.note(0, 67, 1.0);
            let held = send(&e, &mut last);
            assert_eq!(
                last.take().and_then(Output::release),
                Some([0xf0, 0x7d, 0x10, 0, 0, 0xf7])
            );
            e.begin_block();
            assert_eq!(send(&e, &mut last), held);
        }
    }

    #[test]
    fn velocity_follows_held_note_across_dac_edits() {
        let mut e = Engine::default();
        e.note(0, 60, 1.0);
        e.configure(0, 3, 4);
        assert_eq!(e.current.dac[0], 127 << 5);
        e.configure(0, 2, 2);
        assert_eq!(e.current.dac[0], 0);
        e.configure(0, 2, 0);
        assert_eq!(e.current.dac[0], 127 << 5);
    }

    #[test]
    fn pitch_and_cc_frames_preserve_routing_and_precision() {
        let mut last = None;
        let mut e = Engine {
            sysex_mode: SysExMode::Efficient,
            ..Engine::default()
        };
        e.configure(0, 2, 1);
        e.configure(1, 2, 2);
        e.configure(1, 3, 2);
        assert_eq!(send(&e, &mut last).len(), FRAME_BYTES);
        e.note(0, 40, 1.0);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x50, 85, 10, 0xf7]);
        e.param(CC_BASE + 1, 1.0, 50);
        assert!(e.output().frame(last, &mut [0; FRAME_BYTES]).is_none());
        e.param(CC_BASE + 2 * 128 + 1, 0.5, 0);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x41, 64, 0xf7]);
        e.configure(1, 3, -1);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x41, 127, 0xf7]);
    }

    #[test]
    fn automation_is_independent_of_notes_and_cc_and_uses_all_twelve_bits() {
        let mut e = Engine {
            sysex_mode: SysExMode::Efficient,
            ..Engine::default()
        };
        e.configure(0, 2, 2);
        e.param(CC_BASE + 1, 0.5, 0);
        e.param(DAC_BASE, dac_normalized(0xabc), 0);
        assert_eq!(e.output().dac[0], 64 << 5);
        let mut last = Some(e.output());
        e.configure(0, 2, AUTOMATION);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x50, 85, 28, 0xf7]);
        e.note(0, 60, 1.);
        e.param(CC_BASE + 1, 1., 1);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x20, 0xf7]);
        e.begin_block();
        e.note(0, 60, 0.);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x30, 0xf7]);
        assert_eq!(e.output().dac[0], 0xabc);
        e.configure(0, 2, 2);
        assert_eq!(e.output().dac[0], 127 << 5);
        e.configure(0, 2, AUTOMATION);
        e.configure(7, 2, AUTOMATION);
        e.param(DAC_BASE, 0., 0);
        e.param(DAC_BASE + 7, 1., 0);
        assert_eq!(send(&e, &mut last).len(), FRAME_BYTES);
        assert_eq!(e.output().dac, [0, 0, 0, 0, 0, 0, 0, DAC_MAX]);
    }

    #[test]
    fn saves_automation_alongside_routing_and_output() {
        let mut project = ProjectState {
            gates: defaults(),
            automation: [0; GATES],
            mode: SysExMode::FixedSize,
            midi_output: Some(42),
        };
        project.gates[0] = Gate([1, 64, AUTOMATION, 2, 7, 3]);
        for code in [0, 1, 2048, DAC_MAX] {
            project.automation[0] = code;
            let (bytes, len) = encode(project);
            assert_eq!(len, STATE_BYTES);
            assert_eq!(decode(&bytes), Some(project));
            assert!(decode(&bytes[..len - 4]).is_none());
        }
    }

    #[test]
    fn pitch_voices_pair_the_gate_with_their_member_channel() {
        let mut e = Engine::default();
        e.configure(0, 2, 1);
        e.configure(1, 2, 1);
        e.configure(1, 3, 15);
        e.configure(0, PITCH_VOICE_FIELD, 1);
        e.configure(1, PITCH_VOICE_FIELD, 1);

        e.note(0, 60, 1.0);
        e.note(2, 61, 1.0);
        assert_eq!(e.current.mask, 0);
        assert_eq!(e.current.dac, [0; GATES]);
        e.note(1, 36, 1.0);
        e.note(14, 48, 1.0);
        assert_eq!(e.current.mask, 0b11);
        assert_eq!(e.current.dac[..2], [PITCH[36] >> 4, PITCH[48] >> 4]);
        e.note(1, 36, 0.0);
        assert_eq!(e.current.mask, 0b10);
        assert_eq!(e.current.dac[0], PITCH[36] >> 4);

        e.configure(1, PITCH_VOICE_FIELD, 2);
        assert_eq!(e.current.mask, 0);
        assert_eq!(e.pulse.mask, 0b01);
        e.note(14, 48, 1.0);
        assert_eq!(e.current.mask, 0);
        e.note(13, 49, 1.0);
        assert_eq!(e.current.mask, 0b10);
        e.configure(1, PITCH_VOICE_FIELD, 0);
        assert_eq!(e.current.mask, 0);

        e.note(15, 48, 1.0);
        e.note(15, 49, 1.0);
        e.note(15, 49, 0.0);
        assert_eq!(e.current.mask, 0);
        assert_eq!(e.current.dac[1], PITCH[48] >> 4);
    }

    #[test]
    fn full_frame_matches_firmware_wire_format() {
        let mut last = None;
        let e = Engine {
            current: Output {
                mask: 0xa5,
                dac: [0, 0xfff, 0x123, 0x456, 0x789, 0xabc, 1, 0x800],
                ..Output::default()
            },
            ..Engine::default()
        };
        assert_eq!(
            send(&e, &mut last),
            [
                0xf0, 0x7d, 0x11, 0x25, 0, 0x7f, 9, 0x22, 0x3c, 0x55, 0, 0x40, 0x60, 0x1f, 0x6c,
                0x44, 7, 0x20, 0xf7,
            ]
        );
    }

    #[test]
    fn fixed_size_sends_full_frames_for_gate_and_dac_changes() {
        let mut last = None;
        let mut e = Engine::default();
        e.configure(0, 2, 2);
        assert_eq!(send(&e, &mut last).len(), FRAME_BYTES);
        assert!(e.output().frame(last, &mut [0; FRAME_BYTES]).is_none());
        e.note(0, 60, 1.0);
        let gate = send(&e, &mut last);
        assert_eq!(gate.len(), FRAME_BYTES);
        assert_eq!(gate[3..5], [1, 0]);
        e.param(CC_BASE + 1, 0.5, 0);
        let dac = send(&e, &mut last);
        assert_eq!(dac.len(), FRAME_BYTES);
        assert_eq!(dac[3..5], [1, 64]);

        e.sysex_mode = SysExMode::Efficient;
        assert_eq!(send(&e, &mut last).len(), 14);
        e.begin_block();
        e.note(0, 60, 0.0);
        assert_eq!(send(&e, &mut last), [0xf0, 0x7d, 0x30, 0xf7]);
        e.reset_runtime();
        assert_eq!(e.sysex_mode, SysExMode::Efficient);
        e.sysex_mode = SysExMode::FixedSize;
        assert_eq!(send(&e, &mut last).len(), FRAME_BYTES);
    }

    #[test]
    fn previous_sessions_decode_without_changing_the_format() {
        let mut gates = defaults();
        gates[0] = Gate([15, -1, 2, 3, 66, 0]);
        let mut project = ProjectState {
            gates,
            automation: [0; GATES],
            mode: SysExMode::FixedSize,
            midi_output: None,
        };
        let (versioned, len) = encode(project);
        let versioned = &versioned[..len];
        assert_eq!(&versioned[..8], b"S8RT\x01\x00\x00\x00");
        assert_eq!(decode(versioned).as_ref(), Some(&project));
        assert_eq!(decode(&versioned[8..]).as_ref(), Some(&project));
        let legacy = versioned[8..]
            .as_chunks::<20>()
            .0
            .iter()
            .flat_map(|gate| &gate[..12])
            .copied()
            .collect::<Vec<_>>();
        project.gates[0].0[3..].copy_from_slice(&[-1, 1, 0]);
        assert_eq!(decode(&legacy), Some(project));
        assert!(decode(&versioned[..len - 1]).is_none());
    }

    #[test]
    fn efficient_state_matches_v2_and_rejects_invalid_mode_words() {
        let mut project = ProjectState {
            gates: defaults(),
            automation: [0; GATES],
            mode: SysExMode::Efficient,
            midi_output: None,
        };
        let (mut bytes, len) = encode(project);
        assert_eq!(len, V2_STATE_BYTES);
        assert_eq!(&bytes[..8], b"S8RT\x02\x00\x00\x00");
        assert_eq!(&bytes[V1_STATE_BYTES..len], &[0; 4]);
        assert_eq!(decode(&bytes[..len]).as_ref(), Some(&project));
        assert!(decode(&bytes[..V1_STATE_BYTES]).is_none());
        bytes[V1_STATE_BYTES] = 1;
        project.mode = SysExMode::FixedSize;
        assert_eq!(decode(&bytes[..len]), Some(project));
        bytes[V1_STATE_BYTES] = 2;
        assert!(decode(&bytes[..len]).is_none());
    }

    #[test]
    fn saves_midi_output_with_either_sysex_mode() {
        for mode in SysExMode::CHOICES {
            for midi_output in [Some(-1234), Some(0)] {
                let project = ProjectState {
                    gates: defaults(),
                    automation: [0; GATES],
                    mode,
                    midi_output,
                };
                let (bytes, len) = encode(project);
                assert_eq!(len, V3_STATE_BYTES);
                assert_eq!(&bytes[..8], b"S8RT\x03\x00\x00\x00");
                assert_eq!(decode(&bytes[..len]), Some(project));
                assert!(decode(&bytes[..len - 4]).is_none());
            }
        }
    }

    #[test]
    fn saves_pitch_voice_separately_from_cc_number_and_midi_output() {
        for midi_output in [None, Some(0), Some(i32::MIN)] {
            let mut project = ProjectState {
                gates: defaults(),
                automation: [0; GATES],
                mode: SysExMode::Efficient,
                midi_output,
            };
            project.gates[0] = Gate([-1, 60, 1, 15, 66, 15]);
            let (bytes, len) = encode(project);
            assert_eq!(len, V4_STATE_BYTES);
            assert_eq!(&bytes[..8], b"S8RT\x04\x00\x00\x00");
            assert_eq!(decode(&bytes[..len]), Some(project));
            assert!(decode(&bytes[..len - 4]).is_none());
        }
    }
}
