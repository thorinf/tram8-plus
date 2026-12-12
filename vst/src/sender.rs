use crate::engine::{FRAME_BYTES, Output};
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const BYTE_TIME: Duration = Duration::from_micros(320);
const MAX_PENDING: usize = 4;

// Publish the last four gate transitions as one snapshot. Each revision supersedes
// automation on the same gate mask, even while CoreMIDI is busy with an older frame.
#[derive(Default, Clone, Copy)]
struct Pending {
    route: u64,
    revision: u64,
    len: usize,
    entries: [(u64, Output); MAX_PENDING],
}

impl Pending {
    fn push(&mut self, out: Output) -> bool {
        if self.route as u32 == 0 {
            return false;
        }
        if let Some((_, last)) = self.entries[..self.len].last() {
            if *last == out {
                return false;
            }
            if last.mask == out.mask {
                self.len -= 1;
            }
        }
        if self.len == MAX_PENDING {
            self.entries.rotate_left(1);
            self.len -= 1;
        }
        self.revision += 1;
        self.entries[self.len] = (self.revision, out);
        self.len += 1;
        true
    }

    fn next(&self, consumed: u64, sent_mask: u8) -> Option<(u64, Output)> {
        let mut unread = self.entries[..self.len]
            .iter()
            .copied()
            .filter(|(id, _)| *id > consumed);
        let first = unread.next()?;
        // Don't delay a gate edge to send an intermediate automation value.
        if first.1.mask == sent_mask {
            unread.next().or(Some(first))
        } else {
            Some(first)
        }
    }
}

#[derive(Default)]
struct Shared {
    route: AtomicU64,
    activity: AtomicBool,
    stop: AtomicBool,
}

#[derive(Clone)]
pub struct Port {
    shared: Arc<Shared>,
    worker: thread::Thread,
}

impl Port {
    // A new generation cancels queued frames even if the port hasn't changed.
    pub fn reset(&self, endpoint: u32) -> u64 {
        let generation = (self.shared.route.load(Relaxed) >> 32).wrapping_add(1);
        let route = (generation << 32) | u64::from(endpoint);
        self.shared.route.store(route, Release);
        self.shared.activity.store(false, Relaxed);
        self.worker.unpark();
        route
    }
}

pub struct Sender {
    pub port: Port,
    pending: Pending,
    publish: triple_buffer::Input<Pending>,
    worker: Option<JoinHandle<()>>,
}

impl Sender {
    pub fn start(send: impl Fn(u32, &[u8]) -> bool + Send + 'static) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        let pending = Pending::default();
        let (publish, updates) = triple_buffer::triple_buffer(&pending);
        let worker = thread::Builder::new()
            .name("tram8-midi".into())
            .spawn(move || run(&state, updates, send))
            .ok()?;
        let port = Port {
            shared,
            worker: worker.thread().clone(),
        };
        Some(Self {
            port,
            pending,
            publish,
            worker: Some(worker),
        })
    }

    pub fn submit(&mut self, route: u64, out: Output) -> bool {
        if self.pending.route != route {
            self.pending = Pending {
                route,
                ..Default::default()
            };
        }
        if self.pending.push(out) {
            self.publish.write(self.pending);
            self.port.worker.unpark();
        }
        self.port.shared.activity.swap(false, Relaxed)
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.port.shared.stop.store(true, Release);
        self.port.worker.unpark();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    shared: &Shared,
    mut updates: triple_buffer::Output<Pending>,
    send: impl Fn(u32, &[u8]) -> bool,
) {
    let mut route = 0u64;
    let mut sent: Option<Output> = None;
    let mut consumed = 0;
    let mut resync = true;
    let mut ready = Instant::now();
    loop {
        let stop = shared.stop.load(Acquire);
        let current = shared.route.load(Acquire);
        if stop || current != route {
            if stop || current as u32 != route as u32 {
                if let Some(release) = sent.take().and_then(Output::release) {
                    send(route as u32, &release);
                }
                ready = Instant::now();
            }
            if stop {
                return;
            }
            consumed = 0;
            resync = true;
            route = current;
        }

        let pending = updates.read();
        if pending.route != route || pending.revision <= consumed {
            thread::park();
            continue;
        }
        if let Some(delay) = ready.checked_duration_since(Instant::now()) {
            thread::park_timeout(delay);
            continue;
        }
        let Some((revision, out)) = pending.next(consumed, sent.map_or(0, |s| s.mask)) else {
            continue;
        };
        let mut bytes = [0; FRAME_BYTES];
        let len = out.frame(if resync { None } else { sent }, &mut bytes);
        if let Some(n) = len {
            if !send(route as u32, &bytes[..n]) {
                resync = true;
                ready = Instant::now() + Duration::from_millis(50);
                continue;
            }
            ready = Instant::now() + BYTE_TIME * n as u32;
            shared.activity.store(true, Relaxed);
        }
        sent = Some(out);
        consumed = revision;
        resync = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{CC_BASE, Engine, SysExMode};
    use std::sync::mpsc;

    #[test]
    fn automation_keeps_only_the_latest_value_and_preserves_short_notes() {
        let mut queue = Pending::default();
        let mut engine = Engine::default();
        engine.configure(1, 2, 2);
        queue.route = 1;
        let initial = engine.output();
        queue.push(initial);
        for value in 1..=127 {
            engine.begin_block();
            engine.param(CC_BASE + 1, value as f64 / 127.0, 0);
            assert!(queue.push(engine.output()));
        }
        assert_eq!(queue.len, 1);
        assert!(queue.next(0, 0).unwrap().1 == engine.output());

        engine.begin_block();
        engine.note(0, 60, 0.5);
        engine.note(0, 60, 0.0);
        queue.push(engine.output());
        engine.begin_block();
        queue.push(engine.output());
        assert_eq!(queue.len, 3);
        let mut bytes = [0; FRAME_BYTES];
        let (revision, on) = queue.next(1, 0).unwrap();
        assert_eq!(on.frame(Some(initial), &mut bytes), Some(19));
        assert_eq!(bytes[3..6], [1, 64, 127]);
        let (_, off) = queue.next(revision, on.mask).unwrap();
        assert_eq!(off.frame(Some(on), &mut bytes), Some(19));
        assert_eq!(bytes[3..6], [0, 0, 127]);
    }

    #[test]
    fn overload_keeps_the_final_release() {
        let mut queue = Pending::default();
        let mut out = Output::default();
        assert!(!queue.push(out));
        queue.route = 1;
        for _ in 0..100 {
            out.mask ^= 1;
            assert!(queue.push(out));
            assert!(queue.len <= MAX_PENDING);
        }
        assert_eq!(queue.next(99, 1).unwrap().1.mask, 0);
        assert!(queue.next(100, 0).is_none());
    }

    #[test]
    fn stalled_worker_keeps_four_edges_and_the_last_release() {
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let mut sender = Sender::start(move |_, frame| {
            tx.send(frame[3]).unwrap();
            if frame[3] == 0 {
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            true
        })
        .unwrap();
        let route = sender.port.reset(1);
        let mut out = Output::default();
        sender.submit(route, out);
        let receive = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(receive(), 0);
        for mask in [1, 2, 4, 8, 16, 0] {
            out.mask = mask;
            for code in 0..=4095 {
                out.dac[0] = code;
                sender.submit(route, out);
            }
        }
        resume.send(()).unwrap();
        assert_eq!([receive(), receive(), receive(), receive()], [4, 8, 16, 0]);
        resume.send(()).unwrap();
    }

    #[test]
    fn port_reset_invalidates_in_flight_blocks_even_on_the_same_port() {
        let (tx, rx) = mpsc::channel();
        let mut sender = Sender::start(move |_, frame| {
            tx.send(frame.to_vec()).unwrap();
            true
        })
        .unwrap();
        let old = sender.port.reset(1);
        let current = sender.port.reset(1);
        let mut out = Output::default();
        out.mask = 1;
        sender.submit(old, out);
        assert!(rx.recv_timeout(Duration::from_millis(20)).is_err());
        out.mask = 0;
        sender.submit(current, out);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap()[3], 0);
    }

    #[test]
    fn sends_latest_value_after_wire_time_without_another_callback() {
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let mut sender = Sender::start(move |port, bytes| {
            tx.send((port, bytes.to_vec(), Instant::now())).unwrap();
            if bytes.len() == 14 {
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            true
        })
        .unwrap();
        let receive = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut engine = Engine::default();
        engine.sysex_mode = SysExMode::Efficient;
        engine.configure(0, 2, 2);
        let route = sender.port.reset(1);
        sender.submit(route, engine.output());
        let (port, initial, _) = receive();
        assert_eq!((port, initial.len()), (1, 14));
        for value in [0.1, 0.5, 1.0] {
            engine.param(CC_BASE + 1, value, 0);
            sender.submit(route, engine.output());
        }
        let start = Instant::now();
        resume.send(()).unwrap();
        let (_, last, sent_at) = receive();
        assert!(sent_at.duration_since(start) >= BYTE_TIME * 14);
        assert_eq!(last, [0xf0, 0x7d, 0x40, 127, 0xf7]);
        sender.submit(route, engine.output());
        engine.note(0, 60, 1.0);
        sender.submit(route, engine.output());
        let (_, gate, gate_at) = receive();
        assert!(gate_at.duration_since(sent_at) >= BYTE_TIME * 5);
        assert_eq!(gate, [0xf0, 0x7d, 0x20, 0xf7]);
    }

    #[test]
    fn changing_port_during_send_releases_the_old_port_and_resyncs() {
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let mut sender = Sender::start(move |port, bytes| {
            tx.send((port, bytes.to_vec())).unwrap();
            if port == 1 && bytes.len() == 19 {
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            true
        })
        .unwrap();
        let receive = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut engine = Engine::default();
        engine.note(0, 60, 1.0);
        let route = sender.port.reset(1);
        sender.submit(route, engine.output());
        let (port, held) = receive();
        assert_eq!(port, 1);
        engine.note(0, 61, 1.0);
        sender.submit(route, engine.output());
        let route = sender.port.reset(2);
        sender.submit(route, engine.output());
        resume.send(()).unwrap();
        let release = vec![0xf0, 0x7d, 0x10, 0, 0, 0xf7];
        assert_eq!(receive(), (1, release.clone()));
        let (port, latest) = receive();
        assert_eq!((port, latest.len(), latest[3]), (2, held.len(), 3));
        drop(sender);
        assert_eq!(receive(), (2, release));
    }

    #[test]
    fn retries_failed_send_without_marking_the_frame_sent() {
        let (tx, rx) = mpsc::channel();
        let first = std::sync::atomic::AtomicBool::new(true);
        let mut sender = Sender::start(move |_, bytes| {
            tx.send(bytes.to_vec()).unwrap();
            !first.swap(false, std::sync::atomic::Ordering::Relaxed)
        })
        .unwrap();
        let route = sender.port.reset(1);
        sender.submit(route, Output::default());
        let receive = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(receive(), receive());
    }
}
