use std::ffi::{CStr, c_char, c_void};
use std::ptr;

type CfString = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> CfString;
    fn CFStringGetCString(value: CfString, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(value: *const c_void);
}

#[repr(C, align(8))]
struct PacketList([u8; 512]);

#[link(name = "CoreMIDI", kind = "framework")]
unsafe extern "C" {
    static kMIDIPropertyName: CfString;
    static kMIDIPropertyOffline: CfString;
    static kMIDIPropertyUniqueID: CfString;
    fn MIDIGetNumberOfDestinations() -> usize;
    fn MIDIGetDestination(index: usize) -> u32;
    fn MIDIObjectGetStringProperty(endpoint: u32, key: CfString, name: *mut CfString) -> i32;
    fn MIDIObjectGetIntegerProperty(endpoint: u32, key: CfString, value: *mut i32) -> i32;
    fn MIDIClientCreate(
        name: CfString,
        callback: *const c_void,
        context: *mut c_void,
        out: *mut u32,
    ) -> i32;
    fn MIDIOutputPortCreate(client: u32, name: CfString, out: *mut u32) -> i32;
    fn MIDIClientDispose(client: u32) -> i32;
    fn MIDIPortDispose(port: u32) -> i32;
    fn MIDIPacketListInit(list: *mut PacketList) -> *mut c_void;
    fn MIDIPacketListAdd(
        list: *mut PacketList,
        size: usize,
        packet: *mut c_void,
        time: u64,
        length: usize,
        data: *const u8,
    ) -> *mut c_void;
    fn MIDISend(port: u32, destination: u32, list: *const PacketList) -> i32;
}

const UTF8: u32 = 0x08000100;

pub fn destination_id(endpoint: u32) -> Option<i32> {
    if endpoint == 0 {
        return Some(0);
    }
    let mut id = 0;
    let status = unsafe { MIDIObjectGetIntegerProperty(endpoint, kMIDIPropertyUniqueID, &mut id) };
    (status == 0 && id != 0).then_some(id)
}

fn online_destinations() -> impl Iterator<Item = u32> {
    (0..unsafe { MIDIGetNumberOfDestinations() }).filter_map(|index| unsafe {
        let endpoint = MIDIGetDestination(index);
        let mut offline = 0;
        if endpoint == 0 {
            return None;
        }
        let status = MIDIObjectGetIntegerProperty(endpoint, kMIDIPropertyOffline, &mut offline);
        (status != 0 || offline == 0).then_some(endpoint)
    })
}

pub fn resolve_destination(preferred: Option<i32>) -> u32 {
    resolve_output(preferred, online_destinations(), destination_id)
}

fn resolve_output(
    preferred: Option<i32>,
    mut endpoints: impl Iterator<Item = u32>,
    id_for: impl Fn(u32) -> Option<i32>,
) -> u32 {
    if preferred == Some(0) {
        return 0;
    }
    let Some(first) = endpoints.next() else {
        return 0;
    };
    match preferred {
        Some(id) if id_for(first) != Some(id) => endpoints
            .find(|&endpoint| id_for(endpoint) == Some(id))
            .unwrap_or(first),
        _ => first,
    }
}

pub fn destinations() -> Vec<(u32, String)> {
    unsafe {
        online_destinations()
            .enumerate()
            .map(|(index, endpoint)| {
                let mut name = ptr::null();
                let mut buffer = [0; 256];
                let ok = MIDIObjectGetStringProperty(endpoint, kMIDIPropertyName, &mut name) == 0
                    && !name.is_null();
                if ok {
                    let copied =
                        CFStringGetCString(name, buffer.as_mut_ptr(), buffer.len() as isize, UTF8)
                            != 0;
                    CFRelease(name);
                    if copied {
                        return (
                            endpoint,
                            CStr::from_ptr(buffer.as_ptr())
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                }
                (endpoint, format!("Port {}", index + 1))
            })
            .collect()
    }
}

pub struct MidiOutput {
    client: u32,
    port: u32,
}

impl MidiOutput {
    pub fn open() -> Option<Self> {
        unsafe {
            let name = CFStringCreateWithCString(ptr::null(), c"tram8+".as_ptr(), UTF8);
            if name.is_null() {
                return None;
            }
            let mut client = 0;
            let mut port = 0;
            let ok = MIDIClientCreate(name, ptr::null(), ptr::null_mut(), &mut client) == 0
                && MIDIOutputPortCreate(client, name, &mut port) == 0;
            CFRelease(name);
            if ok {
                Some(Self { client, port })
            } else {
                if client != 0 {
                    MIDIClientDispose(client);
                }
                None
            }
        }
    }

    pub fn send(&self, endpoint: u32, bytes: &[u8]) -> bool {
        let mut list = PacketList([0; 512]);
        unsafe {
            let packet = MIDIPacketListInit(&mut list);
            !MIDIPacketListAdd(&mut list, 512, packet, 0, bytes.len(), bytes.as_ptr()).is_null()
                && MIDISend(self.port, endpoint, &list) == 0
        }
    }
}

impl Drop for MidiOutput {
    fn drop(&mut self) {
        unsafe {
            MIDIPortDispose(self.port);
            MIDIClientDispose(self.client);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    #[test]
    fn resolves_remembered_output_or_falls_back() {
        let available = || [20, 10].into_iter();
        let id_for = |endpoint| match endpoint {
            10 => Some(-1234),
            20 => Some(5678),
            _ => None,
        };
        assert_eq!(resolve_output(Some(-1234), available(), id_for), 10);
        assert_eq!(resolve_output(Some(5678), available(), id_for), 20);
        assert_eq!(resolve_output(Some(9999), available(), id_for), 20);
        assert_eq!(resolve_output(None, available(), id_for), 20);
        assert_eq!(resolve_output(Some(0), available(), id_for), 0);
        assert_eq!(resolve_output(Some(9999), std::iter::empty(), id_for), 0);
    }

    unsafe extern "C" {
        fn MIDIDestinationCreate(
            client: u32,
            name: CfString,
            callback: extern "C" fn(*const PacketList, *mut c_void, *mut c_void),
            context: *mut c_void,
            destination: *mut u32,
        ) -> i32;
        fn MIDIEndpointDispose(endpoint: u32) -> i32;
    }

    #[repr(C, packed(4))]
    struct ReceivedPacket {
        packet_count: u32,
        timestamp: u64,
        length: u16,
        data: [u8; 256],
    }

    extern "C" fn receive(list: *const PacketList, context: *mut c_void, _: *mut c_void) {
        unsafe {
            let packet = &*list.cast::<ReceivedPacket>();
            if packet.packet_count != 0 && usize::from(packet.length) <= packet.data.len() {
                let tx = &*context.cast::<Sender<Vec<u8>>>();
                let _ = tx.send(packet.data[..usize::from(packet.length)].to_vec());
            }
        }
    }

    #[ignore = "requires a running CoreMIDI server"]
    #[test]
    fn sends_exact_sysex_to_a_virtual_port() {
        let output = MidiOutput::open().expect("create CoreMIDI output");
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let mut endpoint = 0;
        let mut tx = Box::new(tx);
        unsafe {
            let name =
                CFStringCreateWithCString(ptr::null(), c"tram8 loopback test".as_ptr(), UTF8);
            assert!(!name.is_null());
            let status = MIDIDestinationCreate(
                output.client,
                name,
                receive,
                (&mut *tx as *mut Sender<Vec<u8>>).cast(),
                &mut endpoint,
            );
            CFRelease(name);
            assert_eq!(status, 0);
            let id = destination_id(endpoint).expect("CoreMIDI destination ID");
            assert_eq!(resolve_destination(Some(id)), endpoint);
            let bytes = [0xf0, 0x7d, 0x27, 0xf7];
            let sent = output.send(endpoint, &bytes);
            let received = rx.recv_timeout(Duration::from_secs(2));
            let mut sender =
                crate::sender::Sender::start(move |port, frame| output.send(port, frame))
                    .expect("start MIDI sender");
            let route = sender.port.reset(endpoint);
            let mut engine = crate::engine::Engine::default();
            engine.configure(0, 2, 2);
            for value in 0..=127 {
                engine.param(crate::engine::CC_BASE + 1, value as f64 / 127.0, 0);
                sender.submit(route, engine.output());
            }
            let mut frames = 0;
            loop {
                let frame = rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("final CC value");
                assert_eq!(frame.len(), 19);
                frames += 1;
                if frame[4] == 127 {
                    break;
                }
            }
            engine.configure(0, 2, crate::engine::AUTOMATION);
            engine.param(crate::engine::DAC_BASE, 1., 0);
            sender.submit(route, engine.output());
            let frame = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("full-scale DAC");
            assert_eq!(frame.len(), 19);
            assert_eq!((frame[4], frame[12] & 31), (127, 31));
            MIDIEndpointDispose(endpoint);
            assert_eq!(resolve_destination(Some(id)), resolve_destination(None));
            assert!(sent);
            assert_eq!(received.unwrap(), bytes);
            assert!((1..128).contains(&frames));
        }
    }
}
