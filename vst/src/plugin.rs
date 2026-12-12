#![allow(non_snake_case)]

use crate::engine::*;
use crate::midi::{self, MidiOutput};
use crate::sender::Sender;
use atomic_refcell::AtomicRefCell;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex};
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface, Steinberg::Vst::*, Steinberg::*, uid};

const PROCESSOR: TUID = uid(0x1A2B3C4D, 0x5E6F7A8B, 0x9C0D1E2F, 0x3A4B5C6D);
const CONTROLLER: TUID = uid(0x7E8F9A0B, 0x1C2D3E4F, 0x5A6B7C8D, 0x9E0F1A2B);
const VERSION: &str = include_str!("../../VERSION");
const EVENT: MediaType = MediaTypes_::kEvent as MediaType;
const AUDIO: MediaType = MediaTypes_::kAudio as MediaType;
const INPUT: BusDirection = BusDirections_::kInput as BusDirection;
const OUTPUT: BusDirection = BusDirections_::kOutput as BusDirection;

fn cstring(src: &str, dst: &mut [c_char]) {
    dst.fill(0);
    let len = dst.len().saturating_sub(1);
    for (out, byte) in dst[..len].iter_mut().zip(src.bytes()) {
        *out = byte as c_char;
    }
}

fn wstring(src: &str, dst: &mut String128) {
    dst.fill(0);
    for (out, unit) in dst[..127].iter_mut().zip(src.encode_utf16()) {
        *out = unit as TChar;
    }
}

unsafe fn matches(id: FIDString, value: &CStr) -> bool {
    unsafe { !id.is_null() && CStr::from_ptr(id) == value }
}

unsafe fn read_state(state: *mut IBStream) -> Option<ProjectState> {
    unsafe {
        let stream = ComRef::from_raw(state)?;
        let mut size = 0;
        let mut start = 0;
        let len =
            if stream.tell(&mut start) == kResultOk && stream.seek(0, 2, &mut size) == kResultOk {
                if stream.seek(start, 0, ptr::null_mut()) != kResultOk {
                    return None;
                }
                usize::try_from(size.checked_sub(start)?).ok()?
            } else {
                // Size-less streams still support the versioned and five-word formats.
                0
            };
        let mut bytes = [0; STATE_BYTES];
        let mut got = 0;
        if len == 0 {
            if stream.read(bytes.as_mut_ptr().cast(), 4, &mut got) != kResultOk || got != 4 {
                return None;
            }
            let (start, end) = if bytes[..4] == STATE_MAGIC.to_le_bytes() {
                if stream.read(bytes[4..8].as_mut_ptr().cast(), 4, &mut got) != kResultOk
                    || got != 4
                {
                    return None;
                }
                let version = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
                (8, versioned_state_len(version)?)
            } else {
                (4, GATES * 20)
            };
            for word in bytes[start..end].as_chunks_mut::<4>().0 {
                if stream.read(word.as_mut_ptr().cast(), 4, &mut got) != kResultOk || got != 4 {
                    return None;
                }
            }
            return decode(&bytes[..end]);
        }
        let (words, []) = bytes.get_mut(..len)?.as_chunks_mut::<4>() else {
            return None;
        };
        for word in words {
            if stream.read(word.as_mut_ptr().cast(), 4, &mut got) != kResultOk || got != 4 {
                return None;
            }
        }
        decode(&bytes[..len])
    }
}

unsafe fn write_state(state: *mut IBStream, project: ProjectState) -> tresult {
    unsafe {
        let Some(stream) = ComRef::from_raw(state) else {
            return kInvalidArgument;
        };
        let (mut bytes, len) = encode(project);
        for word in bytes[..len].as_chunks_mut::<4>().0 {
            let mut written = 0;
            if stream.write(word.as_mut_ptr().cast(), 4, &mut written) != kResultOk || written != 4
            {
                return kResultFalse;
            }
        }
        kResultOk
    }
}

#[derive(Default)]
struct Connection {
    host: Mutex<Option<ComPtr<IHostApplication>>>,
    peer: Mutex<Option<ComPtr<IConnectionPoint>>>,
}

impl Connection {
    unsafe fn initialize(&self, host: *mut FUnknown) {
        unsafe {
            *self.host.lock().unwrap() = ComRef::from_raw(host).and_then(|host| host.cast());
        }
    }

    fn terminate(&self) {
        self.peer.lock().unwrap().take();
        self.host.lock().unwrap().take();
    }

    unsafe fn connect(&self, peer: *mut IConnectionPoint) -> tresult {
        unsafe {
            let Some(peer) = ComRef::from_raw(peer) else {
                return kInvalidArgument;
            };
            *self.peer.lock().unwrap() = Some(peer.to_com_ptr());
            kResultOk
        }
    }

    unsafe fn disconnect(&self, peer: *mut IConnectionPoint) -> tresult {
        let mut current = self.peer.lock().unwrap();
        if current.as_ref().is_some_and(|p| p.as_ptr() == peer) {
            current.take();
            kResultOk
        } else {
            kResultFalse
        }
    }

    fn send(&self, id: &CStr, name: &CStr, value: i64) {
        self.send_attrs(id, &[(name, value)]);
    }

    fn send_attrs(&self, id: &CStr, values: &[(&CStr, i64)]) {
        let Some(peer) = self.peer.lock().unwrap().clone() else {
            return;
        };
        let Some(host) = self.host.lock().unwrap().clone() else {
            return;
        };
        unsafe {
            let mut obj = ptr::null_mut();
            let mut cid = IMessage::IID.map(|byte| byte as c_char);
            let mut iid = cid;
            if host.createInstance(&mut cid, &mut iid, &mut obj) != kResultOk {
                return;
            }
            if let Some(msg) = ComPtr::<IMessage>::from_raw(obj.cast()) {
                msg.setMessageID(id.as_ptr());
                if let Some(attrs) = ComRef::from_raw(msg.getAttributes()) {
                    for &(name, value) in values {
                        if attrs.setInt(name.as_ptr(), value) != kResultOk {
                            return;
                        }
                    }
                    peer.notify(msg.as_ptr());
                }
            }
        }
    }
}

unsafe fn attribute(message: &ComRef<IMessage>, name: &CStr) -> Option<i64> {
    unsafe {
        let attributes = ComRef::from_raw(message.getAttributes())?;
        let mut value = 0;
        (attributes.getInt(name.as_ptr(), &mut value) == kResultOk).then_some(value)
    }
}

#[derive(Clone, Copy)]
struct Settings {
    project: ProjectState,
    route: u64,
    restore: u64,
}

// Only host/UI calls lock this state. Audio reads its own copy at block boundaries.
struct Control {
    settings: Settings,
    port: Option<crate::sender::Port>,
    publish: triple_buffer::Input<Settings>,
    automation: triple_buffer::Output<(u64, [u16; GATES])>,
}

impl Control {
    fn publish(&mut self) {
        self.publish.write(self.settings);
    }

    fn resync(&mut self, endpoint: u32) {
        self.settings.route = self
            .port
            .as_ref()
            .map_or(u64::from(endpoint), |p| p.reset(endpoint));
        self.publish();
    }

    fn project(&mut self) -> ProjectState {
        let mut project = self.settings.project;
        let (restore, automation) = *self.automation.read();
        if restore == self.settings.restore {
            project.automation = automation;
        }
        project
    }
}

#[derive(Default)]
struct Meters {
    levels: AtomicU64,
    velocity: [AtomicU8; GATES],
    activity: AtomicU8,
}

impl Meters {
    fn publish(&self, engine: &Engine, out: Output, activity: u8) {
        let levels = out.dac.map(|code| (code >> 4) as u8);
        for (i, level) in levels.into_iter().enumerate() {
            if engine.gates[i].0[2] != 0 {
                self.velocity[i].store(0, Relaxed);
            } else if level != 0 {
                self.velocity[i].store(level, Relaxed);
            }
        }
        self.levels.store(u64::from_le_bytes(levels), Release);
        if activity != 0 {
            self.activity.fetch_or(activity, Relaxed);
        }
    }

    fn take(&self) -> (u8, i64) {
        let mut levels = self.levels.load(Acquire).to_le_bytes();
        for (level, hit) in levels.iter_mut().zip(&self.velocity) {
            let hit = hit.swap(0, Relaxed);
            if *level == 0 {
                *level = hit;
            }
        }
        (self.activity.swap(0, Relaxed), i64::from_le_bytes(levels))
    }
}

struct Processing {
    engine: Engine,
    sender: Option<Sender>,
    settings: triple_buffer::Output<Settings>,
    automation: triple_buffer::Input<(u64, [u16; GATES])>,
    restore: u64,
}

impl Processing {
    fn apply_settings(&mut self, meters: &Meters) {
        if !self.settings.update() {
            return;
        }
        let settings = *self.settings.output_buffer();
        let project = settings.project;
        self.engine.sysex_mode = project.mode;
        if settings.restore != self.restore {
            self.restore = settings.restore;
            self.engine.gates = project.gates;
            self.engine.automation = project.automation;
            self.engine.reset_runtime();
            meters.take();
        } else {
            for (index, gate) in project.gates.into_iter().enumerate() {
                if self.engine.gates[index] != gate {
                    for (field, value) in gate.0.into_iter().enumerate() {
                        self.engine.configure(index, field, value);
                    }
                }
            }
        }
    }

    fn send(&mut self, input: bool, meters: &Meters) {
        let out = self.engine.output();
        let route = self.settings.output_buffer().route;
        let sent = self
            .sender
            .as_mut()
            .is_some_and(|sender| sender.submit(route, out));
        meters.publish(&self.engine, out, u8::from(input) | (u8::from(sent) << 1));
    }
}

struct Processor {
    // Only process and the mutually exclusive VST lifecycle calls borrow the engine.
    processing: AtomicRefCell<Processing>,
    control: Mutex<Control>,
    meters: Meters,
    connection: Connection,
}

impl Default for Processor {
    fn default() -> Self {
        let engine = Engine::default();
        let settings = Settings {
            project: ProjectState {
                gates: engine.gates,
                automation: engine.automation,
                mode: engine.sysex_mode,
                midi_output: None,
            },
            route: 0,
            restore: 0,
        };
        let (publish, updates) = triple_buffer::triple_buffer(&settings);
        let (automation, saved) = triple_buffer::triple_buffer(&(0, engine.automation));
        Self {
            processing: AtomicRefCell::new(Processing {
                engine,
                sender: None,
                settings: updates,
                automation,
                restore: 0,
            }),
            control: Mutex::new(Control {
                settings,
                publish,
                automation: saved,
                port: None,
            }),
            meters: Meters::default(),
            connection: Connection::default(),
        }
    }
}

impl Class for Processor {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IConnectionPoint,
        IProcessContextRequirements,
    );
}

impl IProcessContextRequirementsTrait for Processor {
    unsafe fn getProcessContextRequirements(&self) -> u32 {
        0
    }
}

impl IPluginBaseTrait for Processor {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        unsafe {
            self.connection.initialize(host);
            let Ok(mut processing) = self.processing.try_borrow_mut() else {
                return kResultFalse;
            };
            let mut control = self.control.lock().unwrap();
            processing.sender = MidiOutput::open()
                .and_then(|midi| Sender::start(move |endpoint, bytes| midi.send(endpoint, bytes)));
            control.port = processing.sender.as_ref().map(|s| s.port.clone());
            let endpoint = midi::resolve_destination(control.settings.project.midi_output);
            control.resync(endpoint);
            kResultOk
        }
    }
    unsafe fn terminate(&self) -> tresult {
        self.connection.terminate();
        let Ok(mut processing) = self.processing.try_borrow_mut() else {
            return kResultFalse;
        };
        self.control.lock().unwrap().port = None;
        let sender = processing.sender.take();
        drop(sender);
        kResultOk
    }
}

impl IConnectionPointTrait for Processor {
    unsafe fn connect(&self, peer: *mut IConnectionPoint) -> tresult {
        unsafe { self.connection.connect(peer) }
    }
    unsafe fn disconnect(&self, peer: *mut IConnectionPoint) -> tresult {
        unsafe { self.connection.disconnect(peer) }
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        unsafe {
            let Some(msg) = ComRef::from_raw(message) else {
                return kInvalidArgument;
            };
            let id = msg.getMessageID();
            if matches(id, c"GetMeters") {
                let (bits, levels) = self.meters.take();
                self.connection.send_attrs(
                    c"Meters",
                    &[(c"bits", i64::from(bits)), (c"levels", levels)],
                );
                return kResultOk;
            }
            if matches(id, c"SetRouting") {
                let (Some(gate), Some(field), Some(value)) = (
                    attribute(&msg, c"gate").and_then(|n| usize::try_from(n).ok()),
                    attribute(&msg, c"field").and_then(|n| usize::try_from(n).ok()),
                    attribute(&msg, c"value").and_then(|n| i32::try_from(n).ok()),
                ) else {
                    return kInvalidArgument;
                };
                if gate >= GATES
                    || !RANGES
                        .get(field)
                        .is_some_and(|range| range.contains(&value))
                {
                    return kInvalidArgument;
                }
                let mut control = self.control.lock().unwrap();
                control.settings.project.gates[gate].0[field] = value;
                control.publish();
                return kResultOk;
            }
            if matches(id, c"SetSysEx") {
                let mode = match attribute(&msg, c"fixed") {
                    Some(0) => SysExMode::Efficient,
                    Some(1) => SysExMode::FixedSize,
                    _ => return kInvalidArgument,
                };
                let mut control = self.control.lock().unwrap();
                control.settings.project.mode = mode;
                control.publish();
                return kResultOk;
            }
            if matches(id, c"SetMIDIPort") {
                if let Some(ep) = attribute(&msg, c"endpoint").and_then(|ep| u32::try_from(ep).ok())
                    && let Some(id) = midi::destination_id(ep)
                {
                    let mut control = self.control.lock().unwrap();
                    control.settings.project.midi_output = Some(id);
                    if control.settings.route as u32 != ep {
                        control.resync(ep);
                    }
                }
            } else if matches(id, c"EditorOpened") {
                // Discard activity from before the editor was attached.
                self.meters.take();
            } else {
                return kResultFalse;
            }
            let endpoint = self.control.lock().unwrap().settings.route as u32;
            self.connection
                .send(c"MIDIPort", c"endpoint", i64::from(endpoint));
            kResultOk
        }
    }
}

impl IComponentTrait for Processor {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        unsafe {
            let Some(id) = id.as_mut() else {
                return kInvalidArgument;
            };
            *id = CONTROLLER;
            kResultOk
        }
    }
    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kResultOk
    }
    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> i32 {
        i32::from(matches!(
            (media, direction),
            (EVENT, INPUT) | (AUDIO, OUTPUT)
        ))
    }
    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: i32,
        info: *mut BusInfo,
    ) -> tresult {
        unsafe {
            let Some(info) = info.as_mut() else {
                return kInvalidArgument;
            };
            if index != 0 || self.getBusCount(media, direction) == 0 {
                return kInvalidArgument;
            }
            info.mediaType = media;
            info.direction = direction;
            info.channelCount = if media == EVENT { 16 } else { 2 };
            info.busType = BusTypes_::kMain as BusType;
            info.flags = BusInfo_::BusFlags_::kDefaultActive;
            wstring(
                if media == EVENT {
                    "MIDI In"
                } else {
                    "Audio Out"
                },
                &mut info.name,
            );
            kResultOk
        }
    }
    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }
    unsafe fn activateBus(
        &self,
        media: MediaType,
        dir: BusDirection,
        index: i32,
        _: TBool,
    ) -> tresult {
        unsafe {
            if index == 0 && self.getBusCount(media, dir) == 1 {
                kResultOk
            } else {
                kInvalidArgument
            }
        }
    }
    unsafe fn setActive(&self, active: TBool) -> tresult {
        let Ok(mut processing) = self.processing.try_borrow_mut() else {
            return kResultFalse;
        };
        let mut control = self.control.lock().unwrap();
        let endpoint = control.settings.route as u32;
        control.resync(endpoint);
        processing.apply_settings(&self.meters);
        if active == 0 {
            processing.engine.reset_runtime();
            self.meters.take();
        }
        processing.send(false, &self.meters);
        kResultOk
    }
    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        unsafe {
            let Some(project) = read_state(stream) else {
                return kResultFalse;
            };
            let endpoint = midi::resolve_destination(project.midi_output);
            let mut control = self.control.lock().unwrap();
            control.settings.project = project;
            control.settings.restore += 1;
            control.resync(endpoint);
            kResultOk
        }
    }
    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        unsafe {
            let project = self.control.lock().unwrap().project();
            write_state(stream, project)
        }
    }
}

impl IAudioProcessorTrait for Processor {
    unsafe fn setBusArrangements(
        &self,
        _: *mut SpeakerArrangement,
        inputs: i32,
        outputs: *mut SpeakerArrangement,
        count: i32,
    ) -> tresult {
        unsafe {
            if inputs == 0 && count == 1 && outputs.as_ref() == Some(&SpeakerArr::kStereo) {
                kResultOk
            } else {
                kResultFalse
            }
        }
    }
    unsafe fn getBusArrangement(
        &self,
        dir: BusDirection,
        index: i32,
        out: *mut SpeakerArrangement,
    ) -> tresult {
        unsafe {
            let Some(out) = out.as_mut() else {
                return kInvalidArgument;
            };
            if dir != OUTPUT || index != 0 {
                return kInvalidArgument;
            }
            *out = SpeakerArr::kStereo;
            kResultOk
        }
    }
    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as i32 {
            kResultOk
        } else {
            kResultFalse
        }
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        0
    }
    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        unsafe {
            let Some(data) = data.as_mut() else {
                return kInvalidArgument;
            };
            if data.symbolicSampleSize != SymbolicSampleSizes_::kSample32 as i32 {
                return kResultFalse;
            }
            if data.numOutputs > 0
                && data.numSamples > 0
                && let Some(bus) = data.outputs.as_mut()
            {
                let channels = bus.__field0.channelBuffers32;
                if !channels.is_null() {
                    for channel in 0..bus.numChannels {
                        let buffer = *channels.add(channel as usize);
                        if !buffer.is_null() {
                            buffer.write_bytes(0, data.numSamples as usize);
                        }
                    }
                    bus.silenceFlags = (1u64 << bus.numChannels.clamp(0, 63)) - 1;
                }
            }
            let Ok(mut processing) = self.processing.try_borrow_mut() else {
                return kResultFalse;
            };
            processing.apply_settings(&self.meters);
            processing.engine.begin_block();
            let previous = processing.engine.automation;
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for index in 0..changes.getParameterCount() {
                    let Some(queue) = ComRef::from_raw(changes.getParameterData(index)) else {
                        continue;
                    };
                    let count = queue.getPointCount();
                    let mut value = 0.0;
                    let mut offset = 0;
                    if count > 0 && queue.getPoint(count - 1, &mut offset, &mut value) == kResultOk
                    {
                        processing
                            .engine
                            .param(queue.getParameterId(), value, offset);
                    }
                }
            }
            let mut input = false;
            if let Some(events) = ComRef::from_raw(data.inputEvents) {
                for index in 0..events.getEventCount() {
                    let mut event: Event = std::mem::zeroed();
                    if events.getEvent(index, &mut event) != kResultOk {
                        continue;
                    }
                    input = true;
                    match event.r#type as u32 {
                        Event_::EventTypes_::kNoteOnEvent => {
                            let n = event.__field0.noteOn;
                            processing.engine.note(n.channel, n.pitch, n.velocity);
                        }
                        Event_::EventTypes_::kNoteOffEvent => {
                            let n = event.__field0.noteOff;
                            processing.engine.note(n.channel, n.pitch, 0.0);
                        }
                        _ => {}
                    }
                }
            }
            if processing.engine.automation != previous {
                let snapshot = (processing.restore, processing.engine.automation);
                processing.automation.write(snapshot);
            }
            processing.send(input, &self.meters);
            kResultOk
        }
    }
}

pub(crate) struct EditorState {
    pub gates: Mutex<[Gate; GATES]>,
    pub automation: Mutex<[u16; GATES]>,
    fixed_sysex: AtomicBool,
    pub endpoint: AtomicU32,
    pub activity: AtomicU8,
    levels: AtomicU64,
    handler: Mutex<Option<ComPtr<IComponentHandler>>>,
    connection: Connection,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            gates: Mutex::new(defaults()),
            automation: Mutex::default(),
            fixed_sysex: AtomicBool::new(true),
            endpoint: AtomicU32::new(0),
            activity: AtomicU8::new(0),
            levels: AtomicU64::new(0),
            handler: Mutex::default(),
            connection: Connection::default(),
        }
    }
}

impl EditorState {
    pub fn sysex_mode(&self) -> SysExMode {
        if self.fixed_sysex.load(Relaxed) {
            SysExMode::FixedSize
        } else {
            SysExMode::Efficient
        }
    }

    fn set_sysex_mode(&self, mode: SysExMode) {
        self.fixed_sysex
            .store(mode == SysExMode::FixedSize, Relaxed);
    }

    #[cfg(feature = "editor")]
    pub fn edit(&self, gate: usize, field: usize, value: i32) {
        self.gates.lock().unwrap()[gate].0[field] = value;
        self.connection.send_attrs(
            c"SetRouting",
            &[
                (c"gate", gate as i64),
                (c"field", field as i64),
                (c"value", i64::from(value)),
            ],
        );
        self.mark_dirty();
    }

    #[cfg(feature = "editor")]
    pub fn edit_sysex_mode(&self, mode: SysExMode) {
        self.set_sysex_mode(mode);
        self.connection.send(
            c"SetSysEx",
            c"fixed",
            i64::from(mode == SysExMode::FixedSize),
        );
        self.mark_dirty();
    }

    #[cfg(feature = "editor")]
    pub fn begin_dac(&self, gate: usize) -> u16 {
        let code = self.automation.lock().unwrap()[gate];
        let handler = self.handler.lock().unwrap().clone();
        if let Some(handler) = handler {
            let id = DAC_BASE + gate as u32;
            unsafe {
                handler.beginEdit(id);
                // A click without a drag should also identify the parameter to Live.
                handler.performEdit(id, dac_normalized(code));
            }
        }
        code
    }

    #[cfg(feature = "editor")]
    pub fn edit_dac(&self, gate: usize, code: u16) {
        self.automation.lock().unwrap()[gate] = code;
        let handler = self.handler.lock().unwrap().clone();
        if let Some(handler) = handler {
            unsafe { handler.performEdit(DAC_BASE + gate as u32, dac_normalized(code)) };
        }
    }

    #[cfg(feature = "editor")]
    pub fn end_dac(&self, gate: usize) {
        let handler = self.handler.lock().unwrap().clone();
        if let Some(handler) = handler {
            unsafe { handler.endEdit(DAC_BASE + gate as u32) };
        }
    }

    #[cfg(feature = "editor")]
    pub fn select(&self, endpoint: u32) {
        self.endpoint.store(endpoint, Relaxed);
        self.connection
            .send(c"SetMIDIPort", c"endpoint", i64::from(endpoint));
        self.mark_dirty();
    }
    #[cfg(feature = "editor")]
    fn mark_dirty(&self) {
        let handler = self.handler.lock().unwrap().clone();
        if let Some(handler) = handler.and_then(|host| host.cast::<IComponentHandler2>()) {
            unsafe { handler.setDirty(1) };
        }
    }
    #[cfg(feature = "editor")]
    pub fn editor_opened(&self) {
        self.connection.send_attrs(c"EditorOpened", &[]);
    }

    #[cfg(feature = "editor")]
    pub fn levels(&self) -> [u8; GATES] {
        self.connection.send_attrs(c"GetMeters", &[]);
        self.levels.load(Relaxed).to_le_bytes()
    }
}

#[derive(Default)]
struct Controller(Arc<EditorState>);

impl Class for Controller {
    type Interfaces = (IEditController, IMidiMapping, IConnectionPoint);
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        unsafe {
            self.0.connection.initialize(host);
            kResultOk
        }
    }
    unsafe fn terminate(&self) -> tresult {
        self.0.connection.terminate();
        self.0.handler.lock().unwrap().take();
        kResultOk
    }
}

impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, peer: *mut IConnectionPoint) -> tresult {
        unsafe { self.0.connection.connect(peer) }
    }
    unsafe fn disconnect(&self, peer: *mut IConnectionPoint) -> tresult {
        unsafe { self.0.connection.disconnect(peer) }
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        unsafe {
            let Some(msg) = ComRef::from_raw(message) else {
                return kInvalidArgument;
            };
            let id = msg.getMessageID();
            if matches(id, c"MIDIPort") {
                if let Some(endpoint) =
                    attribute(&msg, c"endpoint").and_then(|ep| u32::try_from(ep).ok())
                {
                    self.0.endpoint.store(endpoint, Relaxed);
                }
            } else if matches(id, c"Meters") {
                let (Some(bits), Some(levels)) =
                    (attribute(&msg, c"bits"), attribute(&msg, c"levels"))
                else {
                    return kInvalidArgument;
                };
                self.0.activity.fetch_or(bits as u8, Relaxed);
                self.0.levels.store(levels as u64, Relaxed);
            } else {
                return kResultFalse;
            }
            kResultOk
        }
    }
}

impl IMidiMappingTrait for Controller {
    unsafe fn getMidiControllerAssignment(
        &self,
        bus: i32,
        channel: i16,
        cc: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        unsafe {
            let Some(id) = id.as_mut() else {
                return kInvalidArgument;
            };
            if bus != 0 || !(0..16).contains(&channel) || !(0..128).contains(&cc) {
                return kResultFalse;
            }
            *id = CC_BASE + channel as u32 * 128 + cc as u32;
            kResultOk
        }
    }
}

fn hidden(id: ParamID) -> bool {
    (CC_BASE..CC_BASE + CC_COUNT).contains(&id)
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
        unsafe {
            let Some(project) = read_state(state) else {
                return kResultFalse;
            };
            *self.0.gates.lock().unwrap() = project.gates;
            *self.0.automation.lock().unwrap() = project.automation;
            self.0.set_sysex_mode(project.mode);
            self.0
                .endpoint
                .store(midi::resolve_destination(project.midi_output), Relaxed);
            kResultOk
        }
    }
    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
    unsafe fn getParameterCount(&self) -> i32 {
        GATES as i32 + CC_COUNT as i32
    }
    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        unsafe {
            let Some(info) = info.as_mut() else {
                return kInvalidArgument;
            };
            if !(0..self.getParameterCount()).contains(&index) {
                return kInvalidArgument;
            }
            let index = index as usize;
            *info = std::mem::zeroed();
            if index < GATES {
                info.id = DAC_BASE + index as u32;
                let title = format!("DAC {}", index + 1);
                wstring(&title, &mut info.title);
                wstring(&title, &mut info.shortTitle);
                wstring("%", &mut info.units);
                info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate;
            } else {
                let offset = index - GATES;
                info.id = CC_BASE + offset as u32;
                wstring(
                    &format!("Ch {} CC {} Value", offset / 128 + 1, offset % 128),
                    &mut info.title,
                );
                info.flags = ParameterInfo_::ParameterFlags_::kIsHidden;
            }
            kResultOk
        }
    }
    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        value: f64,
        out: *mut String128,
    ) -> tresult {
        unsafe {
            let Some(out) = out.as_mut() else {
                return kInvalidArgument;
            };
            if dac_index(id).is_some() && value.is_finite() {
                wstring(&format!("{:.2}", value.clamp(0., 1.) * 100.), out);
            } else if hidden(id) {
                wstring(&value.to_string(), out);
            } else {
                return kInvalidArgument;
            }
            kResultOk
        }
    }
    unsafe fn getParamValueByString(
        &self,
        id: ParamID,
        string: *mut TChar,
        value: *mut f64,
    ) -> tresult {
        unsafe {
            let Some(value) = value.as_mut() else {
                return kInvalidArgument;
            };
            if string.is_null() {
                return kInvalidArgument;
            }
            let len = (0..128).find(|&i| *string.add(i) == 0).unwrap_or(128);
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(string.cast(), len));
            let text = text.trim();
            let (text, scale) = if dac_index(id).is_some() {
                (text.strip_suffix('%').unwrap_or(text).trim(), 100.)
            } else if hidden(id) {
                (text, 1.)
            } else {
                return kInvalidArgument;
            };
            if let Ok(input) = text.parse::<f64>()
                && (0.0..=scale).contains(&input)
            {
                *value = input / scale;
                return kResultOk;
            }
            kResultFalse
        }
    }
    unsafe fn normalizedParamToPlain(&self, id: ParamID, value: f64) -> f64 {
        if dac_index(id).is_some() {
            value.clamp(0., 1.) * 100.
        } else {
            value
        }
    }
    unsafe fn plainParamToNormalized(&self, id: ParamID, value: f64) -> f64 {
        if dac_index(id).is_some() {
            (value / 100.).clamp(0., 1.)
        } else {
            value
        }
    }
    unsafe fn getParamNormalized(&self, id: ParamID) -> f64 {
        dac_index(id).map_or(0., |gate| {
            dac_normalized(self.0.automation.lock().unwrap()[gate])
        })
    }
    unsafe fn setParamNormalized(&self, id: ParamID, value: f64) -> tresult {
        if let Some(gate) = dac_index(id).filter(|_| value.is_finite()) {
            self.0.automation.lock().unwrap()[gate] = dac_code(value);
            kResultOk
        } else if hidden(id) {
            kResultOk
        } else {
            kInvalidArgument
        }
    }
    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        unsafe {
            *self.0.handler.lock().unwrap() = ComRef::from_raw(handler).map(|ptr| ptr.to_com_ptr());
            kResultOk
        }
    }
    unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
        unsafe {
            #[cfg(feature = "editor")]
            if matches(name, c"editor") {
                return crate::editor::create(self.0.clone());
            }
            let _ = name;
            ptr::null_mut()
        }
    }
}

struct Factory;
impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}
impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        unsafe {
            let Some(info) = info.as_mut() else {
                return kInvalidArgument;
            };
            *info = std::mem::zeroed();
            info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as i32;
            cstring("thorinf", &mut info.vendor);
            kResultOk
        }
    }
    unsafe fn countClasses(&self) -> i32 {
        2
    }
    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        unsafe {
            let Some(info) = info.as_mut() else {
                return kInvalidArgument;
            };
            let (cid, category, name) = match index {
                0 => (PROCESSOR, "Audio Module Class", "tram8+"),
                1 => (
                    CONTROLLER,
                    "Component Controller Class",
                    "tram8+ Controller",
                ),
                _ => return kInvalidArgument,
            };
            *info = std::mem::zeroed();
            info.cid = cid;
            info.cardinality = i32::MAX;
            cstring(category, &mut info.category);
            cstring(name, &mut info.name);
            kResultOk
        }
    }
    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        unsafe {
            if cid.is_null() || iid.is_null() || object.is_null() {
                return kInvalidArgument;
            }
            *object = ptr::null_mut();
            let instance = match cid.cast::<TUID>().read_unaligned() {
                PROCESSOR => ComWrapper::new(Processor::default()).to_com_ptr::<FUnknown>(),
                CONTROLLER => ComWrapper::new(Controller::default()).to_com_ptr::<FUnknown>(),
                _ => None,
            };
            let Some(instance) = instance else {
                return kInvalidArgument;
            };
            let ptr = instance.as_ptr();
            ((*(*ptr).vtbl).queryInterface)(ptr, &mut iid.cast::<TUID>().read_unaligned(), object)
        }
    }
}
impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: i32, info: *mut PClassInfo2) -> tresult {
        unsafe {
            let Some(info) = info.as_mut() else {
                return kInvalidArgument;
            };
            let mut base: PClassInfo = std::mem::zeroed();
            if self.getClassInfo(index, &mut base) != kResultOk {
                return kInvalidArgument;
            }
            *info = std::mem::zeroed();
            info.cid = base.cid;
            info.cardinality = base.cardinality;
            info.category = base.category;
            info.name = base.name;
            if index == 0 {
                info.classFlags = ComponentFlags_::kDistributable;
                cstring("Instrument", &mut info.subCategories);
            }
            cstring("thorinf", &mut info.vendor);
            cstring(VERSION.trim(), &mut info.version);
            cstring("VST 3.8.0", &mut info.sdkVersion);
            kResultOk
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .unwrap()
        .into_raw()
}

#[unsafe(no_mangle)]
pub extern "system" fn bundleEntry(_: *mut c_void) -> bool {
    // AppKit retains GPUI's registered classes for the life of the process.
    #[cfg(feature = "editor")]
    unsafe {
        #[repr(C)]
        struct DlInfo {
            file: *const c_char,
            base: *mut c_void,
            symbol: *const c_char,
            address: *mut c_void,
        }
        unsafe extern "C" {
            fn dladdr(address: *const c_void, info: *mut DlInfo) -> i32;
            fn dlopen(file: *const c_char, mode: i32) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> i32;
        }
        let mut info: DlInfo = std::mem::zeroed();
        if dladdr(bundleEntry as *const c_void, &mut info) == 0 {
            return false;
        }
        let handle = dlopen(info.file, 0x80 | 0x10 | 0x2); // NODELETE | NOLOAD | NOW
        if handle.is_null() {
            return false;
        }
        dlclose(handle);
    }
    true
}

#[unsafe(no_mangle)]
pub extern "system" fn bundleExit() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_reads_published_settings_while_control_is_busy() {
        let processor = Processor::default();
        let mut control = processor.control.lock().unwrap();
        control.settings.project.gates[0].0[2] = AUTOMATION;
        control.settings.project.automation[0] = 0xabc;
        control.settings.restore += 1;
        control.publish();
        control.settings.project.mode = SysExMode::Efficient;
        control.publish();

        let mut data: ProcessData = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { processor.process(&mut data) }, kResultOk);
        assert_eq!(processor.meters.take().1, 0xab);
        let mut audio = processor.processing.borrow_mut();
        assert_eq!(audio.engine.sysex_mode, SysExMode::Efficient);
        assert_eq!(audio.engine.automation[0], 0xabc);
        audio.automation.write((1, [42; GATES]));
        assert_eq!(control.project().automation, [42; GATES]);

        // A late block from the previous session must not overwrite the new project.
        control.settings.restore += 1;
        control.settings.project.automation = [203; GATES];
        control.publish();
        audio.automation.write((1, [1024; GATES]));
        assert_eq!(control.project().automation, [203; GATES]);
        drop(audio);
        assert_eq!(unsafe { processor.process(&mut data) }, kResultOk);
        assert_eq!(processor.meters.take().1, 12);
    }

    #[test]
    fn meter_refresh_keeps_short_velocity_hits_for_one_frame() {
        let processor = Processor::default();
        let mut p = processor.processing.borrow_mut();
        p.engine.note(0, 60, 0.5);
        p.engine.note(0, 60, 0.);
        p.send(true, &processor.meters);
        p.engine.begin_block();
        p.send(false, &processor.meters);
        assert_eq!(p.engine.output().dac[0], 0);
        assert_eq!(processor.meters.take(), (1, 128));
        assert_eq!(processor.meters.take(), (0, 0));
    }

    #[test]
    fn meters_follow_routing_and_keep_latest_levels_without_midi_output() {
        let processor = Processor::default();
        let mut p = processor.processing.borrow_mut();
        p.engine.note(0, 60, 1.);
        p.send(true, &processor.meters);
        p.engine.configure(0, 2, 2);
        p.engine.configure(1, 2, 1);
        p.engine.configure(7, 2, AUTOMATION);
        p.engine.param(CC_BASE + 1, 1., 0);
        p.engine.param(DAC_BASE + 7, 1., 0);
        p.engine.note(0, 30, 0.5);
        p.send(true, &processor.meters);
        p.engine.param(CC_BASE + 1, 0., 1);
        p.send(false, &processor.meters);
        for _ in 0..2 {
            assert_eq!(
                processor.meters.take().1.to_le_bytes(),
                [0, 128, 0, 0, 0, 0, 0, 255]
            );
        }
        p.engine.reset_runtime();
        p.send(false, &processor.meters);
        assert_eq!(
            processor.meters.take().1.to_le_bytes(),
            [0, 0, 0, 0, 0, 0, 0, 255]
        );
    }

    #[test]
    fn only_dac_levels_are_visible_and_automatable() {
        use ParameterInfo_::ParameterFlags_::{kCanAutomate, kIsHidden};
        let controller = Controller::default();
        unsafe {
            let mut info: ParameterInfo = std::mem::zeroed();
            assert_eq!(controller.getParameterCount(), 8 + CC_COUNT as i32);
            for i in 0..controller.getParameterCount() {
                assert_eq!(controller.getParameterInfo(i, &mut info), kResultOk);
                if i < 8 {
                    let mut title = [0; 128];
                    wstring(&format!("DAC {}", i + 1), &mut title);
                    assert_eq!(info.title, title);
                    assert_eq!(info.flags, kCanAutomate);
                    assert_eq!(info.id, DAC_BASE + i as u32);
                } else {
                    assert_eq!(info.flags, kIsHidden);
                    assert_eq!(info.id, CC_BASE + i as u32 - 8);
                }
            }
        }
    }

    #[cfg(feature = "editor")]
    #[test]
    fn only_touching_a_dac_sends_an_edit_gesture() {
        #[derive(Default)]
        struct Host(std::cell::RefCell<Vec<(ParamID, &'static str, f64)>>);
        impl Class for Host {
            type Interfaces = (IComponentHandler,);
        }
        impl IComponentHandlerTrait for Host {
            unsafe fn beginEdit(&self, id: ParamID) -> tresult {
                self.0.borrow_mut().push((id, "begin", 0.));
                kResultOk
            }
            unsafe fn performEdit(&self, id: ParamID, value: f64) -> tresult {
                self.0.borrow_mut().push((id, "edit", value));
                kResultOk
            }
            unsafe fn endEdit(&self, id: ParamID) -> tresult {
                self.0.borrow_mut().push((id, "end", 0.));
                kResultOk
            }
            unsafe fn restartComponent(&self, _: i32) -> tresult {
                kNotImplemented
            }
        }
        let host = ComWrapper::new(Host::default());
        let handler = host.to_com_ptr::<IComponentHandler>().unwrap();
        let controller = Controller::default();
        let id = DAC_BASE + 2;
        unsafe {
            controller.setComponentHandler(handler.as_ptr());
            controller.setParamNormalized(id, 1.);
        }
        let editor = &controller.0;
        editor.edit_sysex_mode(SysExMode::Efficient);
        editor.edit(2, 2, AUTOMATION);
        editor.begin_dac(2);
        editor.end_dac(2);
        assert_eq!(
            *host.0.borrow(),
            [(id, "begin", 0.), (id, "edit", 1.), (id, "end", 0.)]
        );
    }

    #[test]
    fn advertises_all_midi_channels_to_the_host() {
        let processor = Processor::default();
        unsafe {
            let mut info: BusInfo = std::mem::zeroed();
            assert_eq!(processor.getBusInfo(EVENT, INPUT, 0, &mut info), kResultOk);
            assert_eq!(info.channelCount, 16);
        }
    }
}
