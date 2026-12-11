use crate::engine::{Output, FRAME_BYTES};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// Ten serial bits per MIDI byte at 31,250 baud.
const BYTE_TIME: Duration = Duration::from_micros(320);
const MAX_PENDING: usize = 4;

struct Pending {
    endpoint: u32,
    queue: VecDeque<Output>,
    submitted: Option<Output>,
    resync: bool,
    activity: bool,
    stop: bool,
}

impl Pending {
    fn new() -> Self {
        Self {
            endpoint: 0,
            queue: VecDeque::with_capacity(MAX_PENDING),
            submitted: None,
            resync: true,
            activity: false,
            stop: false,
        }
    }

    fn reset(&mut self, endpoint: u32) {
        self.endpoint = endpoint;
        self.queue.clear();
        self.submitted = None;
        self.resync = true;
        self.activity = false;
    }

    fn push(&mut self, out: Output) -> bool {
        if self.endpoint == 0 || self.queue.back().copied().or(self.submitted) == Some(out) {
            return false;
        }
        if let Some(last) = self.queue.back() {
            // Replace automation even if the new snapshot also introduces a gate edge.
            let automation =
                self.queue.len() == 1 && self.submitted.map_or(0, |s| s.mask) == last.mask;
            if last.mask == out.mask || automation {
                self.queue.pop_back();
            }
        }
        // A sustained excess of gate edges cannot fit on the wire. Bound the backlog.
        if self.queue.len() == MAX_PENDING {
            self.queue.pop_front();
        }
        self.queue.push_back(out);
        true
    }
}

type Shared = (Mutex<Pending>, Condvar);

pub struct Sender {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Sender {
    pub fn start(send: impl Fn(u32, &[u8]) -> bool + Send + 'static) -> Option<Self> {
        let shared = Arc::new((Mutex::new(Pending::new()), Condvar::new()));
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("tram8-midi".into())
            .spawn(move || run(&state, send))
            .ok()?;
        Some(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn reset(&self, endpoint: u32) {
        self.shared.0.lock().unwrap().reset(endpoint);
        self.shared.1.notify_one();
    }

    // Report completed sends to the host on the next audio callback.
    pub fn submit(&self, out: Output) -> bool {
        let mut pending = self.shared.0.lock().unwrap();
        let idle = pending.queue.is_empty();
        let changed = pending.push(out);
        let activity = std::mem::take(&mut pending.activity);
        drop(pending);
        if idle && changed {
            self.shared.1.notify_one();
        }
        activity
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().stop = true;
        self.shared.1.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run((lock, wake): &Shared, send: impl Fn(u32, &[u8]) -> bool) {
    let mut endpoint = 0;
    let mut sent: Option<Output> = None;
    let mut ready = Instant::now();
    let mut pending = lock.lock().unwrap();
    loop {
        if pending.stop || pending.endpoint != endpoint {
            let old = endpoint;
            endpoint = pending.endpoint;
            let stop = pending.stop;
            drop(pending);
            if let Some(release) = sent.take().and_then(Output::release) {
                send(old, &release);
            }
            if stop {
                return;
            }
            ready = Instant::now();
            pending = lock.lock().unwrap();
            continue;
        }
        if pending.queue.is_empty() {
            pending = wake.wait(pending).unwrap();
            continue;
        }
        if let Some(delay) = ready.checked_duration_since(Instant::now()) {
            pending = wake.wait_timeout(pending, delay).unwrap().0;
            continue;
        }
        let out = pending.queue.pop_front().unwrap();
        pending.submitted = Some(out);
        let prev = if pending.resync { None } else { sent };
        pending.resync = false;
        drop(pending);

        let mut bytes = [0; FRAME_BYTES];
        let len = out.frame(prev, &mut bytes);
        let ok = len.is_none_or(|n| send(endpoint, &bytes[..n]));
        if let Some(n) = len {
            let delay = if ok {
                BYTE_TIME * n as u32
            } else {
                Duration::from_millis(50)
            };
            ready = Instant::now() + delay;
        }
        pending = lock.lock().unwrap();
        if ok {
            sent = Some(out);
            pending.activity |= len.is_some() && !pending.resync;
        } else if !pending.resync {
            pending.submitted = sent;
            pending.resync = true;
            if pending.queue.is_empty() {
                pending.queue.push_back(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, SysExMode, CC_BASE};
    use std::sync::mpsc;

    #[test]
    fn automation_keeps_only_the_latest_value_and_preserves_short_notes() {
        let mut queue = Pending::new();
        let mut engine = Engine::default();
        engine.param(301, 2.0 / 3.0, 0);
        queue.reset(1);
        let initial = engine.output();
        queue.submitted = Some(initial);
        for value in 1..=127 {
            engine.begin_block();
            engine.param(CC_BASE + 1, value as f64 / 127.0, 0);
            assert!(queue.push(engine.output()));
        }
        assert_eq!(queue.queue.len(), 1);
        assert!(queue.queue.back() == Some(&engine.output()));

        engine.begin_block();
        engine.note(0, 60, 0.5);
        engine.note(0, 60, 0.0);
        queue.push(engine.output());
        engine.begin_block();
        queue.push(engine.output());
        assert_eq!(queue.queue.len(), 2);
        let mut bytes = [0; FRAME_BYTES];
        let on = queue.queue.pop_front().unwrap();
        assert_eq!(on.frame(Some(initial), &mut bytes), Some(19));
        assert_eq!(bytes[3..6], [1, 64, 127]);
        let off = queue.queue.pop_front().unwrap();
        assert_eq!(off.frame(Some(on), &mut bytes), Some(19));
        assert_eq!(bytes[3..6], [0, 0, 127]);
    }

    #[test]
    fn overload_keeps_the_final_release_and_reset_drops_old_edges() {
        let mut queue = Pending::new();
        let mut out = Output::default();
        assert!(!queue.push(out));
        queue.reset(1);
        for _ in 0..100 {
            out.mask ^= 1;
            assert!(queue.push(out));
            assert!(queue.queue.len() <= MAX_PENDING);
        }
        assert_eq!(queue.queue.back().unwrap().mask, 0);
        queue.reset(2);
        assert!(queue.queue.is_empty());
        assert!(queue.push(out));
    }

    #[test]
    fn sends_latest_value_after_wire_time_without_another_callback() {
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let sender = Sender::start(move |port, bytes| {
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
        engine.param(300, 2.0 / 3.0, 0);
        sender.reset(1);
        sender.submit(engine.output());
        let (port, initial, _) = receive();
        assert_eq!((port, initial.len()), (1, 14));
        for value in [0.1, 0.5, 1.0] {
            engine.param(CC_BASE + 1, value, 0);
            sender.submit(engine.output());
        }
        let start = Instant::now();
        resume.send(()).unwrap();
        let (_, last, sent_at) = receive();
        assert!(sent_at.duration_since(start) >= BYTE_TIME * 14);
        assert_eq!(last, [0xf0, 0x7d, 0x40, 127, 0xf7]);
        sender.submit(engine.output());
        engine.note(0, 60, 1.0);
        sender.submit(engine.output());
        let (_, gate, gate_at) = receive();
        assert!(gate_at.duration_since(sent_at) >= BYTE_TIME * 5);
        assert_eq!(gate, [0xf0, 0x7d, 0x20, 0xf7]);
    }

    #[test]
    fn changing_port_during_send_releases_the_old_port_and_resyncs() {
        let (tx, rx) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let sender = Sender::start(move |port, bytes| {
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
        sender.reset(1);
        sender.submit(engine.output());
        let (port, held) = receive();
        assert_eq!(port, 1);
        engine.note(0, 61, 1.0);
        sender.submit(engine.output());
        sender.reset(2);
        sender.submit(engine.output());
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
        let sender = Sender::start(move |_, bytes| {
            tx.send(bytes.to_vec()).unwrap();
            !first.swap(false, std::sync::atomic::Ordering::Relaxed)
        })
        .unwrap();
        sender.reset(1);
        sender.submit(Output::default());
        let receive = || rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(receive(), receive());
    }
}
