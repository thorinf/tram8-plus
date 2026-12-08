use std::ffi::{c_char, c_void, CStr};
use std::ptr;

type CfString = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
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
extern "C" {
    static kMIDIPropertyName: CfString;
    fn MIDIGetNumberOfDestinations() -> usize;
    fn MIDIGetDestination(index: usize) -> u32;
    fn MIDIObjectGetStringProperty(endpoint: u32, key: CfString, name: *mut CfString) -> i32;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    extern "C" {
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
            let bytes = [0xf0, 0x7d, 0x27, 0xf7];
            let sent = output.send(endpoint, &bytes);
            let received = rx.recv_timeout(Duration::from_secs(2));
            MIDIEndpointDispose(endpoint);
            assert!(sent);
            assert_eq!(received.unwrap(), bytes);
        }
    }
}

const UTF8: u32 = 0x08000100;

pub fn first_destination() -> u32 {
    unsafe { MIDIGetDestination(0) }
}

pub fn destinations() -> Vec<(u32, String)> {
    unsafe {
        (0..MIDIGetNumberOfDestinations())
            .filter_map(|index| {
                let endpoint = MIDIGetDestination(index);
                if endpoint == 0 {
                    return None;
                }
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
                        return Some((
                            endpoint,
                            CStr::from_ptr(buffer.as_ptr())
                                .to_string_lossy()
                                .into_owned(),
                        ));
                    }
                }
                Some((endpoint, format!("Port {}", index + 1)))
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
