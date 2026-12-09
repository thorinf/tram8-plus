pub const GATES: usize = 8;
pub const FRAME_BYTES: usize = 19;
pub const STATE_BYTES: usize = 168;
pub const PARAM_BASES: [u32; 5] = [100, 200, 300, 400, 500];
pub const CC_BASE: u32 = 600;
pub const CC_COUNT: u32 = 16 * 128;
pub const STEPS: [i32; 5] = [16, 128, 3, 16, 127];
pub const MODES: [&str; 4] = ["Velocity", "Pitch", "CC", "Off"];
pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const STATE_HEADER: [i32; 2] = [0x54523853, 1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate(pub [i32; 5]);

pub fn defaults() -> [Gate; GATES] {
    std::array::from_fn(|i| Gate([-1, 60 + i as i32, 0, -1, 1]))
}

pub fn field(id: u32) -> Option<(usize, usize)> {
    PARAM_BASES.iter().enumerate().find_map(|(field, &base)| {
        let gate = id.wrapping_sub(base) as usize;
        (gate < GATES).then_some((gate, field))
    })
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
        _ => value.to_string(),
    }
}

pub fn normalize(field: usize, value: i32) -> f64 {
    f64::from(value + i32::from(matches!(field, 0 | 1 | 3))) / f64::from(STEPS[field])
}

pub fn denormalize(field: usize, value: f64) -> i32 {
    (value.clamp(0.0, 1.0) * f64::from(STEPS[field])).round() as i32
        - i32::from(matches!(field, 0 | 1 | 3))
}

pub fn encode(gates: [Gate; GATES]) -> [u8; STATE_BYTES] {
    let mut bytes = [0; STATE_BYTES];
    for (out, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(
        STATE_HEADER
            .into_iter()
            .chain(gates.into_iter().flat_map(|g| g.0)),
    ) {
        *out = word.to_le_bytes();
    }
    bytes
}

pub fn decode(bytes: &[u8]) -> Option<[Gate; GATES]> {
    let (bytes, stride) = match bytes.len() {
        STATE_BYTES
            if bytes[..8]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(STATE_HEADER)
                .all(|(&bytes, word)| bytes == word.to_le_bytes()) =>
        {
            (&bytes[8..], 20)
        }
        160 => (bytes, 20),
        96 => (bytes, 12),
        _ => return None,
    };
    let mut gates = defaults();
    for (gate, words) in gates.iter_mut().zip(bytes.chunks_exact(stride)) {
        for (field, &word) in words.as_chunks::<4>().0.iter().enumerate() {
            let value = i32::from_le_bytes(word);
            gate.0[field] = match field {
                0 | 3 => value.clamp(-1, 15),
                1 => value.clamp(-1, 127),
                2 if !(0..4).contains(&value) => 0,
                4 => value.clamp(0, 127),
                _ => value,
            };
        }
    }
    Some(gates)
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
    mask: u8,
    dac: [u16; GATES],
}

pub struct Engine {
    pub gates: [Gate; GATES],
    held: [Held; GATES],
    pitch_held: [Held; GATES],
    current: Output,
    pulse: Output,
    pulse_velocity: u8,
    cc: [[u8; 128]; 16],
    any_cc: [u8; 128],
    cc_offsets: [i32; 128],
    sent: Option<Output>,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            gates: defaults(),
            held: Default::default(),
            pitch_held: Default::default(),
            current: Output::default(),
            pulse: Output::default(),
            pulse_velocity: 0,
            cc: [[0; 128]; 16],
            any_cc: [0; 128],
            cc_offsets: [-1; 128],
            sent: None,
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
            ..Self::default()
        };
    }

    pub fn resync(&mut self) {
        self.sent = None;
    }

    fn cc_value(&self, gate: usize) -> u16 {
        let [_, _, _, channel, cc] = self.gates[gate].0;
        let values = if channel < 0 {
            &self.any_cc
        } else {
            &self.cc[channel as usize]
        };
        u16::from(values[cc as usize]) << 5
    }

    pub fn param(&mut self, id: u32, value: f64, offset: i32) {
        if !value.is_finite() {
            return;
        }
        if let Some((gate, field)) = field(id) {
            let value = denormalize(field, value);
            if self.gates[gate].0[field] == value {
                return;
            }
            self.gates[gate].0[field] = value;
            let mode = self.gates[gate].0[2];
            let bit = 1 << gate;
            match field {
                0 | 1 => {
                    self.held[gate].len = 0;
                    self.current.mask &= !bit;
                    self.pulse.mask &= !bit;
                    self.pulse_velocity &= !bit;
                    if mode == 0 {
                        self.current.dac[gate] = 0;
                    }
                }
                2 | 3 => {
                    self.pitch_held[gate].len = 0;
                    if field == 2 {
                        self.pulse_velocity &= !bit;
                    }
                    self.current.dac[gate] = if mode == 2 { self.cc_value(gate) } else { 0 };
                }
                4 if mode == 2 => self.current.dac[gate] = self.cc_value(gate),
                _ => {}
            }
        } else if let Some(index) = id.checked_sub(CC_BASE).filter(|i| *i < CC_COUNT) {
            let channel = (index / 128) as usize;
            let cc = (index % 128) as usize;
            let value = denormalize(4, value) as u8;
            self.cc[channel][cc] = value;
            let newest = offset >= self.cc_offsets[cc];
            if newest {
                self.any_cc[cc] = value;
                self.cc_offsets[cc] = offset;
            }
            for (gate, Gate([_, _, mode, dac_channel, cc_num])) in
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
        for (gate, Gate([ch, key, mode, dac_ch, _])) in self.gates.into_iter().enumerate() {
            let bit = 1 << gate;
            if (ch == -1 || ch == i32::from(channel)) && (key == -1 || key == i32::from(pitch)) {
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
            if mode == 1 && (dac_ch == -1 || dac_ch == i32::from(channel)) {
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

    pub fn frame(&self, buf: &mut [u8; FRAME_BYTES]) -> Option<(usize, Output)> {
        let mut out = self.current;
        out.mask |= self.pulse.mask;
        for (gate, dac) in out.dac.iter_mut().enumerate() {
            if self.pulse_velocity & !self.current.mask & (1 << gate) != 0 {
                *dac = self.pulse.dac[gate];
            }
        }
        let mut dac_changed = self.sent.is_none();
        buf[..3].copy_from_slice(&[0xf0, 0x7d, 0x10]);
        if let Some(prev) = self.sent {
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
                (0, None) => return None,
                (g, None) if g.is_power_of_two() => {
                    buf[2] =
                        (if out.mask & g != 0 { 0x20 } else { 0x30 }) | g.trailing_zeros() as u8;
                    buf[3] = 0xf7;
                    return Some((4, out));
                }
                (0, Some((gate, (&dac, _)))) if dacs.next().is_none() => {
                    let full = self.gates[gate].0[2] == 1;
                    buf[2] = (if full { 0x50 } else { 0x40 }) | gate as u8;
                    buf[3] = (dac >> 5) as u8;
                    buf[4] = (dac & 31) as u8;
                    let end = if full { 5 } else { 4 };
                    buf[end] = 0xf7;
                    return Some((end + 1, out));
                }
                _ => {}
            }
        }
        buf[3] = out.mask & 127;
        if dac_changed && self.gates.iter().any(|g| g.0[2] == 1) {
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
            return Some((FRAME_BYTES, out));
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
        Some((end + 1, out))
    }

    pub fn mark_sent(&mut self, out: Output) {
        self.sent = Some(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(engine: &mut Engine) -> Vec<u8> {
        let mut bytes = [0; FRAME_BYTES];
        let (len, output) = engine.frame(&mut bytes).unwrap();
        engine.mark_sent(output);
        bytes[..len].to_vec()
    }

    #[test]
    fn overlapping_velocity_and_short_pulses() {
        let mut e = Engine::default();
        e.param(200, 0.0, 0);
        e.note(0, 60, 1.0);
        e.note(0, 72, 0.5);
        assert_eq!(
            send(&mut e),
            [0xf0, 0x7d, 0x10, 1, 0, 64, 0, 0, 0, 0, 0, 0, 0, 0xf7]
        );
        e.begin_block();
        e.note(0, 72, 0.0);
        assert_eq!(send(&mut e), [0xf0, 0x7d, 0x40, 127, 0xf7]);
        e.note(0, 60, 0.0);
        send(&mut e);
        e.begin_block();
        e.note(0, 72, 0.5);
        e.note(0, 72, 0.0);
        assert_eq!(send(&mut e)[3..6], [1, 0, 64]);
        e.begin_block();
        assert_eq!(send(&mut e)[3..6], [0, 0, 0]);
        assert!(e.frame(&mut [0; FRAME_BYTES]).is_none());
    }

    #[test]
    fn pitch_and_cc_frames_preserve_routing_and_precision() {
        let mut e = Engine::default();
        e.param(300, 1.0 / 3.0, 0);
        e.param(301, 2.0 / 3.0, 0);
        e.param(401, 3.0 / 16.0, 0);
        assert_eq!(send(&mut e).len(), FRAME_BYTES);
        e.note(0, 40, 1.0);
        assert_eq!(send(&mut e), [0xf0, 0x7d, 0x50, 85, 10, 0xf7]);
        e.param(CC_BASE + 1, 1.0, 50);
        assert!(e.frame(&mut [0; FRAME_BYTES]).is_none());
        e.param(CC_BASE + 2 * 128 + 1, 0.5, 0);
        assert_eq!(send(&mut e), [0xf0, 0x7d, 0x41, 64, 0xf7]);
        e.param(401, 0.0, 0);
        assert_eq!(send(&mut e), [0xf0, 0x7d, 0x41, 127, 0xf7]);
    }

    #[test]
    fn full_frame_matches_firmware_wire_format() {
        let mut e = Engine::default();
        e.gates[0].0[2] = 1;
        e.current = Output {
            mask: 0xa5,
            dac: [0, 0xfff, 0x123, 0x456, 0x789, 0xabc, 1, 0x800],
        };
        assert_eq!(
            send(&mut e),
            [
                0xf0, 0x7d, 0x11, 0x25, 0, 0x7f, 9, 0x22, 0x3c, 0x55, 0, 0x40, 0x60, 0x1f, 0x6c,
                0x44, 7, 0x20, 0xf7,
            ]
        );
    }

    #[test]
    fn previous_sessions_decode_without_changing_the_format() {
        let mut gates = defaults();
        gates[0] = Gate([15, -1, 2, 3, 66]);
        let mut versioned = encode(gates);
        assert_eq!(&versioned[..8], b"S8RT\x01\x00\x00\x00");
        assert_eq!(decode(&versioned), Some(gates));
        assert_eq!(decode(&versioned[8..]), Some(gates));
        let legacy = versioned[8..]
            .as_chunks::<20>()
            .0
            .iter()
            .flat_map(|gate| &gate[..12])
            .copied()
            .collect::<Vec<_>>();
        gates[0].0[3..].copy_from_slice(&[-1, 1]);
        assert_eq!(decode(&legacy), Some(gates));
        assert!(decode(&versioned[..167]).is_none());
        versioned[4] = 2;
        assert!(decode(&versioned).is_none());
    }
}
