//! Private job worker events on retail 1.0.2.1. Never intercept a shared import.
//!
//! The four pools at +0x71bfd00 own arrays of 0x40-byte worker records.
//! +0x1ad0d60 creates one CreateEventA(NULL, FALSE, FALSE, NULL) per record
//! at +0x18 before launching +0x221c1f0 with that record. Only this worker
//! waits on it (infinite, non-alertable), after clearing +0x10 and checking
//! the queue again. Producers converge at +0x4da4240, including the linked
//! pool. Shutdown (+0x221c3f0) clears pool +0x20, signals every +0x18, joins
//! and closes every thread (+0, via +0x5b32780), then closes the events.
//! No reset, timeout, multi-wait, fence or I/O use. In particular +0x569f0
//! waits on counting semaphores and must stay on the kernel path.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{
    CreateEventA, INFINITE, SetEvent, WaitForSingleObject, WaitOnAddress, WakeByAddressSingle,
};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

// One consumer per event. A Set that releases an already registered waiter
// belongs to that wait. A second Set before it runs must survive for the next
// wait. Further Sets coalesce, just as they do for an unclaimed signal.
const IDLE: u32 = 0;
const PENDING: u32 = 1;
const WAITING: u32 = 2;
const GRANTED: u32 = 3;
const GRANTED_PENDING: u32 = GRANTED + PENDING;

struct Event(AtomicU32);

impl Event {
    fn signal(&self) {
        let mut old = self.0.load(SeqCst);
        loop {
            let new = match old {
                WAITING => GRANTED,
                GRANTED | GRANTED_PENDING => GRANTED_PENDING,
                _ => PENDING,
            };
            // Even a coalesced Set publishes its producer's preceding writes.
            match self.0.compare_exchange_weak(old, new, SeqCst, SeqCst) {
                Ok(_) => break,
                Err(now) => old = now,
            }
        }
        if old == WAITING {
            // SAFETY: the live slot has exactly one waiter.
            unsafe { WakeByAddressSingle(self.0.as_ptr().cast()) };
        }
    }

    fn wait(&self) {
        // A racing Set either defeats registration or sees WAITING.
        if self
            .0
            .compare_exchange(IDLE, WAITING, SeqCst, SeqCst)
            .is_err()
        {
            // Only the worker consumes PENDING. Concurrent producers can
            // only leave it unchanged. The swap acquires all their writes.
            self.0.swap(IDLE, SeqCst);
            return;
        }
        self.finish_wait();
    }

    fn finish_wait(&self) {
        let waiting = WAITING;
        while self.0.load(SeqCst) == WAITING {
            // SAFETY: aligned live u32s. WaitOnAddress compares again during
            // parking. A wake before entry, early return or timeout cannot
            // consume a signal. Only a grant lets the worker leave this loop.
            unsafe {
                WaitOnAddress(self.0.as_ptr().cast(), (&raw const waiting).cast(), 4, 1000);
            }
        }
        // GRANTED -> IDLE or GRANTED_PENDING -> PENDING, atomically with Set.
        self.0.fetch_sub(GRANTED, SeqCst);
    }
}

// Keep real handles. A collision stays native for its whole lifetime, even
// after the incumbent exits. No probing, eviction or allocation on the hot
// path. Only the constructor can claim a slot, before publishing the handle.
#[repr(align(64))]
struct Slot {
    owner: AtomicUsize,
    event: Event,
}

impl Slot {
    const fn new() -> Self {
        Self {
            owner: AtomicUsize::new(0),
            event: Event(AtomicU32::new(IDLE)),
        }
    }

    fn register(&self, handle: usize) {
        if handle != 0 {
            let _ = self.owner.compare_exchange(0, handle, SeqCst, SeqCst);
        }
    }

    fn lookup(&self, handle: usize) -> Option<&Event> {
        (handle != 0 && self.owner.load(SeqCst) == handle).then_some(&self.event)
    }

    fn unregister(&self, handle: usize) {
        if let Some(event) = self.lookup(handle) {
            // All workers have joined. Clear any final shutdown signal
            // before releasing the slot and before Windows can reuse the ID.
            event.0.store(IDLE, SeqCst);
            self.owner.store(0, SeqCst);
        }
    }
}

fn slot(handle: HANDLE) -> &'static Slot {
    static SLOTS: [Slot; 256] = [const { Slot::new() }; 256];
    &SLOTS[(handle as usize >> 2) % SLOTS.len()]
}

extern "system" fn create() -> HANDLE {
    // SAFETY: same unnamed auto-reset event as the title's +0x19ecd00.
    let handle = unsafe { CreateEventA(std::ptr::null(), 0, 0, std::ptr::null()) };
    slot(handle).register(handle as usize);
    handle
}

extern "system" fn signal(handle: HANDLE) -> i32 {
    if let Some(event) = slot(handle).lookup(handle as usize) {
        event.signal();
        return 1;
    }
    // SAFETY: original event argument to +0x5930.
    unsafe { SetEvent(handle) }
}

extern "system" fn wait(handle: HANDLE) -> u32 {
    if let Some(event) = slot(handle).lookup(handle as usize) {
        event.wait();
        return 0;
    }
    // SAFETY: original single-object wait at +0x1784d0.
    unsafe { WaitForSingleObject(handle, INFINITE) }
}

extern "system" fn close(handle: HANDLE) -> i32 {
    slot(handle).unregister(handle as usize);
    // SAFETY: original teardown closes each worker's event exactly once.
    unsafe { CloseHandle(handle) }
}

// Constructor MUST be last. If any call cannot be placed, all installed
// detours see unregistered native handles and pass straight through.
fn sites() -> [(usize, [u8; 5], usize); 5] {
    [
        (
            0x4da42b1,
            [0xe8, 0x7a, 0x16, 0x26, 0xfb],
            signal as *const () as usize,
        ),
        (
            0x221c3bd,
            [0xe8, 0x0e, 0xc1, 0xf5, 0xfd],
            wait as *const () as usize,
        ),
        (
            0x221c417,
            [0xe8, 0x14, 0x95, 0xde, 0xfd],
            signal as *const () as usize,
        ),
        (
            0x221c446,
            [0xe8, 0xc5, 0x82, 0x31, 0xff],
            close as *const () as usize,
        ),
        (
            0x1ad0e0a,
            [0xe8, 0xf1, 0xbe, 0xf1, 0xff],
            create as *const () as usize,
        ),
    ]
}

fn enabled(hash: &str, setting: Option<&str>) -> bool {
    BUILD.eq_ignore_ascii_case(hash)
        && !setting.is_some_and(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "no" | "false"
            )
        })
}

fn mismatch(mut read: impl FnMut(usize) -> [u8; 5]) -> Option<usize> {
    sites()
        .into_iter()
        .find_map(|(rva, bytes, _)| (read(rva) != bytes).then_some(rva))
}

/// # Safety
/// The mapped image at base has the supplied BLAKE3. Install once before
/// starting any title thread, with exclusive access to the code.
pub unsafe fn install(hash: &str, base: usize) {
    if !enabled(
        hash,
        std::env::var("LARP_FAST_TITLE_EVENTS").ok().as_deref(),
    ) {
        tracing::info!("hook: job worker events disabled");
        return;
    }
    if let Some(rva) = mismatch(|rva| {
        // SAFETY: all five instruction spans are inside this exact image.
        unsafe { std::ptr::read_unaligned((base + rva) as *const [u8; 5]) }
    }) {
        tracing::warn!(rva, "hook: job worker call mismatch, using native events");
        return;
    }
    for (rva, bytes, hook) in sites() {
        // SAFETY: verified direct calls with the original system ABIs.
        if let Err(error) = unsafe { larp_loader::call_site(base + rva, &bytes, hook) } {
            tracing::warn!(%error, rva, "hook: using native job worker events");
            return;
        }
    }
    tracing::info!("hook: job worker auto-reset events enabled (WaitOnAddress)");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::{Duration, Instant};

    #[test]
    fn refuse_unknown_build_disabled_switch_or_any_changed_call() {
        assert!(enabled(BUILD, None));
        assert!(!enabled(&BUILD[..16], Some("1")));
        for off in ["0", " False ", "OFF", "no"] {
            assert!(!enabled(BUILD, Some(off)));
        }
        let read = |at| sites().into_iter().find(|s| s.0 == at).unwrap().1;
        assert_eq!(mismatch(read), None);
        for (rva, _, _) in sites() {
            let changed = mismatch(|at| {
                let mut bytes = read(at);
                if at == rva {
                    bytes[4] ^= 1;
                }
                bytes
            });
            assert_eq!(changed, Some(rva));
        }
    }

    #[test]
    fn retail_targets_and_constructor_last() {
        let sites = sites();
        for ((rva, bytes, _), target) in sites
            .into_iter()
            .zip([0x5930, 0x1784d0, 0x5930, 0x1534710, 0x19ecd00])
        {
            assert_eq!(bytes[0], 0xe8);
            let disp = i32::from_le_bytes(bytes[1..].try_into().unwrap());
            assert_eq!(rva as i32 + 5 + disp, target);
        }
        assert_eq!(sites[0].2, sites[2].2);
        assert_eq!(sites.last().unwrap().2, create as *const () as usize);
    }

    #[test]
    fn collision_close_and_reuse() {
        let s = Slot::new();
        s.register(0);
        assert!(s.lookup(0).is_none());
        s.register(4);
        s.register(1028);
        assert!(s.lookup(1028).is_none());
        s.unregister(1028);
        s.lookup(4).unwrap().signal();
        s.unregister(4);
        assert!(s.lookup(1028).is_none());
        s.register(4);
        assert_eq!(s.lookup(4).unwrap().0.load(SeqCst), IDLE);
    }

    #[test]
    fn unregistered_handles_pass_through_and_registered_events_auto_reset() {
        // SAFETY: fresh unnamed event owned by this test.
        let native = unsafe { CreateEventA(std::ptr::null(), 0, 0, std::ptr::null()) };
        assert!(!native.is_null());
        assert_eq!(signal(native), 1);
        // SAFETY: polling our own live native handle.
        assert_eq!(unsafe { WaitForSingleObject(native, 0) }, 0);
        assert_eq!(signal(native), 1);
        assert_eq!(wait(native), 0);
        assert_eq!(close(native), 1);

        let h = create();
        assert!(!h.is_null());
        assert_eq!(signal(h), 1);
        assert_eq!(signal(h), 1);
        // SAFETY: the private event never signals the kernel handle.
        assert_eq!(
            unsafe { WaitForSingleObject(h, 0) },
            windows_sys::Win32::Foundation::WAIT_TIMEOUT
        );
        assert_eq!(wait(h), 0);
        assert_eq!(slot(h).lookup(h as usize).unwrap().0.load(SeqCst), IDLE);
        assert_eq!(close(h), 1);
        assert!(slot(h).lookup(h as usize).is_none());
    }

    #[test]
    fn racing_producers_leave_one_signal_after_a_grant() {
        // Suspend the worker between registration and parking. Each iteration
        // grants one wait and coalesces the other two signals into one.
        let event = Event(AtomicU32::new(IDLE));
        let barrier = Barrier::new(3);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..10_000 {
                        barrier.wait();
                        event.signal();
                        barrier.wait();
                    }
                });
            }
            for _ in 0..10_000 {
                event.0.store(WAITING, SeqCst);
                barrier.wait();
                event.signal();
                barrier.wait();
                assert_eq!(event.0.load(SeqCst), GRANTED_PENDING);
                event.finish_wait();
                assert_eq!(event.0.load(SeqCst), PENDING);
                event.wait();
                assert_eq!(event.0.load(SeqCst), IDLE);
            }
        });
    }

    #[test]
    fn timeout_and_spurious_wake_do_not_complete_wait() {
        let event = Arc::new(Event(AtomicU32::new(IDLE)));
        let worker = event.clone();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            worker.wait();
            tx.send(()).unwrap();
        });
        let start = Instant::now();
        while event.0.load(SeqCst) != WAITING {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
        // SAFETY: the slot is live and still WAITING.
        unsafe { WakeByAddressSingle(event.0.as_ptr().cast()) };
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(1100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        event.signal();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn concurrent_worker_handoffs_publish_payload_and_auto_reset() {
        // Four independent worker pairs, each with exactly one waiter in
        // each direction. Keep timeouts outside the worker to bound failures.
        struct Pair {
            work: Event,
            ack: Event,
            payload: AtomicU32,
        }
        let (done, results) = mpsc::channel();
        let mut threads = Vec::new();
        for _ in 0..4 {
            let pair = Arc::new(Pair {
                work: Event(AtomicU32::new(IDLE)),
                ack: Event(AtomicU32::new(IDLE)),
                payload: AtomicU32::new(0),
            });
            let worker = pair.clone();
            let sent = done.clone();
            threads.push(std::thread::spawn(move || {
                for i in 1..=25_000 {
                    worker.work.wait();
                    assert_eq!(worker.payload.load(std::sync::atomic::Ordering::Relaxed), i);
                    worker.ack.signal();
                }
                sent.send(()).unwrap();
            }));
            let sent = done.clone();
            threads.push(std::thread::spawn(move || {
                for i in 1..=25_000 {
                    pair.payload.store(i, std::sync::atomic::Ordering::Relaxed);
                    pair.work.signal();
                    pair.ack.wait();
                }
                assert_eq!(pair.work.0.load(SeqCst), IDLE);
                assert_eq!(pair.ack.0.load(SeqCst), IDLE);
                sent.send(()).unwrap();
            }));
        }
        drop(done);
        for _ in &threads {
            results.recv_timeout(Duration::from_secs(30)).unwrap();
        }
        for t in threads {
            t.join().unwrap();
        }
    }
}
