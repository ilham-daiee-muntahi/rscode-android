//! Thread pool, timer scheduler, and main-thread dispatcher for Android.

use crate::host;
use gpui::{
    PlatformDispatcher, Priority, PriorityQueueReceiver, PriorityQueueSender, RunnableVariant,
    profiler,
};
use parking_lot::{Condvar, Mutex};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::thread;
use std::time::{Duration, Instant};

struct TimerEntry {
    fire_at: Instant,
    seq: u64,
    runnable: RunnableVariant,
}

impl PartialEq for TimerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.fire_at == other.fire_at && self.seq == other.seq
    }
}

impl Eq for TimerEntry {}

impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.fire_at
            .cmp(&other.fire_at)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

struct TimerState {
    heap: BinaryHeap<Reverse<TimerEntry>>,
    next_seq: u64,
    closed: bool,
}

pub(crate) struct AndroidDispatcher {
    main_sender: PriorityQueueSender<RunnableVariant>,
    background_sender: PriorityQueueSender<RunnableVariant>,
    timer_state: std::sync::Arc<(Mutex<TimerState>, Condvar)>,
    _worker_threads: Vec<thread::JoinHandle<()>>,
    main_thread_id: thread::ThreadId,
}

const MIN_WORKER_THREADS: usize = 2;
const WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;

impl AndroidDispatcher {
    pub fn new(main_sender: PriorityQueueSender<RunnableVariant>) -> Self {
        let (background_sender, background_receiver) = PriorityQueueReceiver::new();
        let thread_count = std::thread::available_parallelism()
            .map_or(MIN_WORKER_THREADS, |n| n.get().max(MIN_WORKER_THREADS));

        let mut worker_threads = Vec::with_capacity(thread_count + 1);
        for index in 0..thread_count {
            let receiver: PriorityQueueReceiver<RunnableVariant> = background_receiver.clone();
            let handle = thread::Builder::new()
                .name(format!("gpui-worker-{index}"))
                .stack_size(WORKER_STACK_SIZE)
                .spawn(move || {
                    for runnable in receiver.iter() {
                        let location = runnable.metadata().location;
                        let spawned = runnable.metadata().spawned;
                        profiler::update_running_task(spawned, location);
                        runnable.run();
                        profiler::save_task_timing();
                    }
                })
                .expect("spawn android gpui worker thread");
            worker_threads.push(handle);
        }

        let timer_state = std::sync::Arc::new((
            Mutex::new(TimerState {
                heap: BinaryHeap::new(),
                next_seq: 0,
                closed: false,
            }),
            Condvar::new(),
        ));

        let timer_shared = std::sync::Arc::clone(&timer_state);
        let timer_thread = thread::Builder::new()
            .name("gpui-timer".to_owned())
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let (lock, cvar) = &*timer_shared;
                let mut state = lock.lock();
                loop {
                    if state.closed {
                        break;
                    }
                    let now = Instant::now();
                    if let Some(Reverse(top)) = state.heap.peek() {
                        if top.fire_at <= now {
                            let Reverse(entry) = state.heap.pop().expect("peeked item exists");
                            drop(state);
                            let location = entry.runnable.metadata().location;
                            let spawned = entry.runnable.metadata().spawned;
                            profiler::update_running_task(spawned, location);
                            entry.runnable.run();
                            profiler::save_task_timing();
                            state = lock.lock();
                            continue;
                        }
                        let wait_duration = top.fire_at.saturating_duration_since(now);
                        cvar.wait_for(&mut state, wait_duration);
                    } else {
                        cvar.wait(&mut state);
                    }
                }
            })
            .expect("spawn android gpui timer thread");
        worker_threads.push(timer_thread);

        Self {
            main_sender,
            background_sender,
            timer_state,
            _worker_threads: worker_threads,
            main_thread_id: thread::current().id(),
        }
    }
}

impl Drop for AndroidDispatcher {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.timer_state;
        lock.lock().closed = true;
        cvar.notify_all();
    }
}

impl PlatformDispatcher for AndroidDispatcher {
    fn is_main_thread(&self) -> bool {
        thread::current().id() == self.main_thread_id
    }

    fn dispatch(&self, runnable: RunnableVariant, priority: Priority) {
        self.background_sender
            .send(priority, runnable)
            .unwrap_or_else(|_| panic!("background worker queue closed"));
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, priority: Priority) {
        match self.main_sender.send(priority, runnable) {
            Ok(()) => host::notify_main_loop(),
            Err(error) => {
                // Runnable may contain a !Send future that must not drop off the main thread.
                std::mem::forget(error);
            }
        }
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let (lock, cvar) = &*self.timer_state;
        let mut state = lock.lock();
        if state.closed {
            std::mem::forget(runnable);
            return;
        }
        let seq = state.next_seq;
        state.next_seq = state.next_seq.wrapping_add(1);
        state.heap.push(Reverse(TimerEntry {
            fire_at: Instant::now() + duration,
            seq,
            runnable,
        }));
        cvar.notify_one();
    }

    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        let _ = thread::Builder::new()
            .name("gpui-realtime".to_owned())
            .stack_size(WORKER_STACK_SIZE)
            .spawn(f);
    }
}
