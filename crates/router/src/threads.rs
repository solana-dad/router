//! **The router's threads.**
//!
//! | Threads | Count | Runs |
//! |---|---|---|
//! | feed | one a feed followed | the feed's own `run`: it pushes into the queue to the writer |
//! | writer | 1 | the writer's loop ([`dad_ingest::run`]): the store, the index, the modules' taps |
//! | background | [`WORKERS`], and a timer | the router's tasks, as futures: readiness, repairs, reads |
//! | blocking | [`BLOCKING`] at most, made as work comes | work that blocks: writing a file, hashing |
//! | crew | `route.helpers` | run ahead of an ask of many pools ([`dad_index::Helper`]) |
//! | crew load | 1 in `auto` when there are helpers | samples host CPU use |
//! | repairs | 1 | waits for the writer's next repair and hands it to the background |
//!
//! The background workers run futures with no async runtime: a task is
//! polled where it was woken, its wakes put it back in the workers' queue,
//! and [`Timer::sleep`] is a timer of the timer's thread. A reader whose
//! futures need a runtime of their own (a network source) is wrapped by
//! the caller, so that what the router awaits is woken by that runtime.
//! Work that blocks runs on the blocking threads ([`Threads::blocking`]),
//! a future of its result, never on a worker.
//!
//! A router that stops says stop to every thread and waits
//! [`STOP_WAIT`] at most, whatever a worker is doing: a thread that has
//! not ended then is left to end by itself, and named. The work of a task
//! a worker is polling is dropped once the poll returns.

use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dad_index::IndexFollower;
use dad_ingest::{
    AccountWrite, Evicted, Follower, Freed, Pushed, QueueSink, Role, Sink, Store, TxSeen, Writer,
};
use dad_source::{Event, FeedError, Stop};
use dad_store::Put;
use dad_token::pda::Atas;

use crate::ctx::Ctx;
use crate::module::Tapped;
use crate::ready::Warm;
use crate::Stopped;

/// The background workers.
pub const WORKERS: usize = 2;

/// **The workers the service answers on**, on a machine of `cores`: its
/// cores less two, one at least. Each that answers a quote or a build
/// keeps the wallets' addresses it derived, which the router charges for
/// each as it starts (the part `addresses.threads` of the ledger).
pub fn serve_workers(cores: usize) -> usize {
    cores.saturating_sub(2).max(1)
}

/// The most threads that run blocking work at once.
pub const BLOCKING: usize = 4;

/// The most a stop waits for the threads to end.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The threads that have not ended yet, and the wake of who waits for
/// them.
#[derive(Default)]
struct Alive {
    count: Mutex<usize>,
    wake: Condvar,
}

/// Held by a thread for its life: dropped as its work ends, even in a
/// panic, saying so to the thread's [`Joining`] and to the stop.
struct Living(Arc<Alive>, Arc<AtomicBool>);

impl Drop for Living {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Release);
        *lock(&self.0.count) -= 1;
        self.0.wake.notify_all();
    }
}

/// **A thread of the router**, named, and what it ends with.
pub struct Joining<T> {
    name: String,
    handle: JoinHandle<T>,
    /// Its work ended: what is left of the thread ends at once.
    done: Arc<AtomicBool>,
}

impl<T> Joining<T> {
    /// What it ended with, if it ended, and not in a panic; else its name.
    fn end(self) -> Result<T, String> {
        if !self.done.load(Ordering::Acquire) {
            return Err(self.name);
        }
        self.handle.join().map_err(|_| self.name)
    }
}

/// A task of the background workers.
type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

struct Task {
    job: Mutex<Option<Job>>,
    queue: Arc<Queue>,
}

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.queue.push(self.clone());
    }
}

/// The tasks woken and not polled yet.
#[derive(Default)]
struct Queue {
    tasks: Mutex<(VecDeque<Arc<Task>>, bool)>,
    wake: Condvar,
    /// Every task given, for the close to drop their work.
    all: Mutex<Vec<Weak<Task>>>,
    closed: AtomicBool,
}

impl Queue {
    fn push(&self, task: Arc<Task>) {
        let mut held = lock(&self.tasks);
        if !held.1 {
            held.0.push_back(task);
            self.wake.notify_one();
        }
    }

    /// The next task to poll, waiting for one; `None` once closed.
    fn pop(&self) -> Option<Arc<Task>> {
        let mut held = lock(&self.tasks);
        loop {
            if held.1 {
                return None;
            }
            if let Some(task) = held.0.pop_front() {
                return Some(task);
            }
            held = self.wake.wait(held).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Closes the queue: the tasks in it, and those woken later, are
    /// dropped, and so is the work of every task not done, with what it
    /// holds (a task that waits holds itself through its wakers). It never
    /// waits: the work of a task a worker is polling is dropped by the
    /// worker once its poll returns.
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut held = lock(&self.tasks);
        held.1 = true;
        held.0.clear();
        self.wake.notify_all();
        drop(held);
        for task in lock(&self.all).drain(..) {
            if let Some(task) = task.upgrade() {
                match task.job.try_lock() {
                    Ok(mut job) => *job = None,
                    Err(TryLockError::Poisoned(e)) => *e.into_inner() = None,
                    Err(TryLockError::WouldBlock) => {}
                }
            }
        }
    }
}

/// Polls the tasks of `queue` until it closes. A task that panics is
/// dropped, and the worker goes on.
fn work(queue: &Queue, panics: &AtomicU64) {
    while let Some(task) = queue.pop() {
        let waker = Waker::from(task.clone());
        let mut cx = Context::from_waker(&waker);
        let mut job = lock(&task.job);
        let Some(future) = job.as_mut() else {
            continue;
        };
        match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(&mut cx))) {
            Ok(Poll::Pending) => {}
            Ok(Poll::Ready(())) => *job = None,
            Err(_) => {
                panics.fetch_add(1, Ordering::Relaxed);
                *job = None;
            }
        }
        // Closed while it was polled: the close left its work to us.
        if queue.closed.load(Ordering::Acquire) {
            *job = None;
        }
    }
}

/// Work for a blocking thread.
type Work = Box<dyn FnOnce() + Send>;

/// The work waiting for a blocking thread, and the threads.
#[derive(Default)]
struct Blocks {
    held: Mutex<BlocksHeld>,
    wake: Condvar,
}

#[derive(Default)]
struct BlocksHeld {
    work: VecDeque<Work>,
    idle: usize,
    threads: usize,
    closed: bool,
}

impl Blocks {
    /// Runs the work given, one at a time, until closed. Work that panics
    /// is counted, and the thread goes on.
    fn run(&self, panics: &AtomicU64) {
        loop {
            let mut held = lock(&self.held);
            let work = loop {
                if held.closed {
                    return;
                }
                if let Some(work) = held.work.pop_front() {
                    break work;
                }
                held.idle += 1;
                held = self.wake.wait(held).unwrap_or_else(PoisonError::into_inner);
                held.idle -= 1;
            };
            drop(held);
            if catch_unwind(AssertUnwindSafe(work)).is_err() {
                panics.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Closes: the work not begun is dropped, and its futures end with
    /// nothing.
    fn close(&self) {
        let mut held = lock(&self.held);
        held.closed = true;
        let work = std::mem::take(&mut held.work);
        drop(held);
        self.wake.notify_all();
        drop(work);
    }
}

/// The result of blocking work, and whom to wake with it.
struct Outcome<T> {
    held: Mutex<(Option<T>, Option<Waker>, bool)>,
}

/// Held by blocking work until it ends, whatever way: then its future
/// is woken, with what it gave or with nothing.
struct Giving<T>(Arc<Outcome<T>>);

impl<T> Drop for Giving<T> {
    fn drop(&mut self) {
        let mut held = lock(&self.0.held);
        held.2 = true;
        if let Some(waker) = held.1.take() {
            waker.wake();
        }
    }
}

/// **The future of blocking work** ([`Threads::blocking`]): what it gave,
/// or `None` where it panicked or the router stopped before it ran.
pub struct Blocking<T> {
    outcome: Arc<Outcome<T>>,
}

impl<T> Future for Blocking<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut held = lock(&self.outcome.held);
        if let Some(value) = held.0.take() {
            return Poll::Ready(Some(value));
        }
        if held.2 {
            return Poll::Ready(None);
        }
        held.1 = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// The timers of [`Timer::sleep`]: when each ends, and whom it wakes.
#[derive(Default)]
struct Timers {
    held: Mutex<(Vec<(Instant, Waker)>, bool)>,
    wake: Condvar,
}

impl Timers {
    fn add(&self, until: Instant, waker: Waker) {
        let mut held = lock(&self.held);
        held.0.push((until, waker));
        self.wake.notify_one();
    }

    /// Wakes each timer as it ends, until closed.
    fn run(&self) {
        let mut held = lock(&self.held);
        loop {
            if held.1 {
                return;
            }
            let now = Instant::now();
            let mut i = 0;
            while i < held.0.len() {
                if held.0[i].0 <= now {
                    held.0.swap_remove(i).1.wake();
                } else {
                    i += 1;
                }
            }
            let next = held.0.iter().map(|(until, _)| *until).min();
            let wait = next.map_or(Duration::from_secs(3600), |until| until - now);
            held = self
                .wake
                .wait_timeout(held, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn close(&self) {
        let mut held = lock(&self.held);
        held.1 = true;
        held.0.clear();
        self.wake.notify_all();
    }
}

/// **The background workers' timer**, which any task may hold.
#[derive(Clone)]
pub struct Timer(Arc<Timers>);

impl Timer {
    /// **A future that ends after `d`.**
    pub fn sleep(&self, d: Duration) -> Sleep {
        Sleep {
            until: Instant::now() + d,
            timers: self.0.clone(),
            waker: None,
        }
    }
}

/// **A future that ends after a while**, on the background workers'
/// timer ([`Timer::sleep`]).
pub struct Sleep {
    until: Instant,
    timers: Arc<Timers>,
    waker: Option<Waker>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Instant::now() >= self.until {
            return Poll::Ready(());
        }
        if !self.waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            self.waker = Some(cx.waker().clone());
            self.timers.add(self.until, cx.waker().clone());
        }
        Poll::Pending
    }
}

/// **A signal**: a number that grows each time it is given, and a future
/// that ends when it grew past the number a task saw.
#[derive(Default)]
pub struct Signal {
    held: Mutex<(u64, Vec<Waker>)>,
}

impl Signal {
    /// Gives the signal: whoever waits on it is woken.
    pub fn give(&self) {
        let mut held = lock(&self.held);
        held.0 += 1;
        for waker in held.1.drain(..) {
            waker.wake();
        }
    }

    /// The number it is at.
    pub fn seen(&self) -> u64 {
        lock(&self.held).0
    }

    /// A future that ends once the signal is past `seen`.
    pub fn after(&self, seen: u64) -> After<'_> {
        After { signal: self, seen }
    }
}

/// The future of [`Signal::after`].
pub struct After<'a> {
    signal: &'a Signal,
    seen: u64,
}

impl Future for After<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut held = lock(&self.signal.held);
        if held.0 != self.seen {
            return Poll::Ready(());
        }
        if !held.1.iter().any(|w| w.will_wake(cx.waker())) {
            held.1.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

/// **The first of two futures to end.**
pub struct Either<A, B>(pub A, pub B);

impl<A: Future + Unpin, B: Future + Unpin> Future for Either<A, B> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Pin::new(&mut self.0).poll(cx).is_ready() || Pin::new(&mut self.1).poll(cx).is_ready() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// **The router's threads**: those it spawned, the background workers and
/// their timer, the blocking threads. A clone is a handle to the same
/// threads, which a task keeps (`Ctx::threads`): it
/// gives them work from a future or from the writer's thread as long as
/// the router runs, and nothing once it stopped.
#[derive(Clone)]
pub struct Threads {
    alive: Arc<Alive>,
    others: Arc<Mutex<Vec<Joining<()>>>>,
    queue: Arc<Queue>,
    timers: Arc<Timers>,
    blocks: Arc<Blocks>,
    panics: Arc<AtomicU64>,
}

impl Threads {
    /// The background workers and their timer, running; a task or
    /// blocking work that panics is counted in `panics`.
    pub(crate) fn new(panics: Arc<AtomicU64>) -> std::io::Result<Threads> {
        let threads = Threads {
            alive: Arc::new(Alive::default()),
            others: Arc::new(Mutex::new(Vec::new())),
            queue: Arc::new(Queue::default()),
            timers: Arc::new(Timers::default()),
            blocks: Arc::new(Blocks::default()),
            panics,
        };
        for i in 0..WORKERS {
            let (queue, panics) = (threads.queue.clone(), threads.panics.clone());
            let worker = threads.spawn(&format!("dad-background-{i}"), move || {
                work(&queue, &panics);
            });
            match worker {
                Ok(worker) => lock(&threads.others).push(worker),
                Err(e) => return Err(threads.close(e)),
            }
        }
        let timers = threads.timers.clone();
        match threads.spawn("dad-timer", move || timers.run()) {
            Ok(timer) => lock(&threads.others).push(timer),
            Err(e) => return Err(threads.close(e)),
        }
        Ok(threads)
    }

    /// Ends the workers, the timer and the blocking threads that started,
    /// and gives back why. It never waits.
    fn close<E>(&self, e: E) -> E {
        self.queue.close();
        self.timers.close();
        self.blocks.close();
        e
    }

    /// **A thread named `name`** running `f`, counted among those a stop
    /// waits for.
    pub fn spawn<T, F>(&self, name: &str, f: F) -> std::io::Result<Joining<T>>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        *lock(&self.alive.count) += 1;
        let done = Arc::new(AtomicBool::new(false));
        let living = Living(self.alive.clone(), done.clone());
        let handle = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let _living = living;
                f()
            });
        match handle {
            Ok(handle) => Ok(Joining {
                name: name.to_string(),
                handle,
                done,
            }),
            // The closure, and the count it held, were dropped.
            Err(e) => Err(e),
        }
    }

    /// **Keeps `thread`** with the router's own: a stop names it where it
    /// did not end.
    pub fn keep(&self, thread: Joining<()>) {
        lock(&self.others).push(thread);
    }

    /// **A task of the background workers.**
    pub fn task(&self, future: impl Future<Output = ()> + Send + 'static) {
        let task = Arc::new(Task {
            job: Mutex::new(Some(Box::pin(future))),
            queue: self.queue.clone(),
        });
        let mut all = lock(&self.queue.all);
        all.retain(|t| t.strong_count() > 0);
        all.push(Arc::downgrade(&task));
        drop(all);
        self.queue.push(task);
    }

    /// **The timer** of the background workers.
    pub fn timer(&self) -> Timer {
        Timer(self.timers.clone())
    }

    /// **Work that blocks**, on one of [`BLOCKING`] threads at most, made
    /// as work comes and kept until the stop; a future of what it gives.
    /// Work waits its turn while every one of them is busy.
    pub fn blocking<T, F>(&self, f: F) -> Blocking<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let outcome = Arc::new(Outcome {
            held: Mutex::new((None, None, false)),
        });
        let giving = Giving(outcome.clone());
        let work: Work = Box::new(move || {
            let value = f();
            lock(&giving.0.held).0 = Some(value);
            drop(giving);
        });
        let mut held = lock(&self.blocks.held);
        if held.closed {
            return Blocking { outcome };
        }
        held.work.push_back(work);
        let more = held.idle == 0 && held.threads < BLOCKING;
        if more {
            held.threads += 1;
        }
        let n = held.threads;
        drop(held);
        self.blocks.wake.notify_one();
        if more {
            let (blocks, panics) = (self.blocks.clone(), self.panics.clone());
            match self.spawn(&format!("dad-blocking-{n}"), move || blocks.run(&panics)) {
                Ok(thread) => lock(&self.others).push(thread),
                // The work waits for a thread that ends another; with
                // none at all, it ends with nothing at the stop.
                Err(_) => lock(&self.blocks.held).threads -= 1,
            }
        }
        Blocking { outcome }
    }

    /// Ends the workers and the timer, and waits until every thread ended
    /// or `until`.
    fn end(&self, until: Instant) {
        self.close(());
        let mut count = lock(&self.alive.count);
        while *count > 0 {
            let now = Instant::now();
            if now >= until {
                break;
            }
            count = self
                .alive
                .wake
                .wait_timeout(count, until - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// **What a router runs**: its threads, the writer and the feeds. Dropped
/// without [`Running::stop`] (a start that unwinds, a router dropped), it
/// says stop to every thread and waits for none.
pub(crate) struct Running {
    pub threads: Threads,
    pub stop: Stop,
    pub writer: Option<Joining<dad_ingest::Stopped>>,
    pub feeds: Vec<Joining<Result<(), FeedError>>>,
}

impl Running {
    /// Says stop, waits [`STOP_WAIT`] at most, and says how each ended.
    pub fn stop(mut self) -> Stopped {
        self.stop.stop();
        self.threads.end(Instant::now() + STOP_WAIT);
        let mut stopped = Stopped::default();
        let mut left = Vec::new();
        stopped.writer = self
            .writer
            .take()
            .and_then(|w| w.end().map_err(|n| left.push(n)).ok());
        for feed in std::mem::take(&mut self.feeds) {
            stopped
                .feeds
                .push(feed.end().map_err(|n| left.push(n)).ok());
        }
        let others = std::mem::take(&mut *lock(&self.threads.others));
        for other in others {
            let _ = other.end().map_err(|n| left.push(n));
        }
        stopped.left = left;
        stopped
    }

    /// Stops what started of a start that failed, and gives back why.
    pub fn fail<E>(self, e: E) -> E {
        self.stop();
        e
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.stop();
        self.threads.close(());
    }
}

/// **The feed's side of the queue**, which tells readiness of the
/// accounts the feed pushes until one of them is applied, and each task
/// of each event pushed, once.
pub(crate) struct FeedSink {
    pub queue: Arc<Mutex<QueueSink>>,
    pub warm: Arc<Warm>,
    pub ctx: Arc<Ctx>,
    /// The queue refused the last event: what the feed pushes next is
    /// that event again, noted already, or the end of the session it
    /// cut for it, which no task reads.
    pub refused: bool,
}

impl Sink for FeedSink {
    fn push(&mut self, e: Event) -> Pushed {
        self.give(e, false)
    }

    fn push_startup(&mut self, e: Event) -> Pushed {
        self.give(e, true)
    }
}

impl FeedSink {
    fn give(&mut self, e: Event, startup: bool) -> Pushed {
        // Noted before the queue has it, which the writer may apply
        // before the push returns.
        if !self.refused {
            if let Event::Account(w) = &e {
                if !self.warm.is_warm() {
                    self.warm.take(w.key, w.slot);
                }
            }
            for task in self.ctx.tasks.each() {
                task.pushed(&e);
            }
        }
        // Only a feed pushes, one at a time: this lock is always free.
        let mut queue = lock(&self.queue);
        let pushed = if startup {
            queue.push_startup(e)
        } else {
            queue.push(e)
        };
        drop(queue);
        self.refused = matches!(pushed, Pushed::Full(_));
        pushed
    }
}

/// **What follows the writer's loop**: the index, the modules' taps,
/// readiness, told of the feed's writes until one is applied, then each
/// task's writer-side work ([`Task`](crate::ctx::Task)), after the index.
pub(crate) struct Following {
    pub index: IndexFollower,
    pub taps: Vec<(&'static dyn dad_venue::Venue, Arc<Tapped>)>,
    pub ctx: Arc<Ctx>,
    /// The addresses the modules derived as the writer asked them what an
    /// account names or opened a pool ([`crate::addresses`]): asked again
    /// at every write of it, each is derived once.
    pub atas: Atas,
}

impl Follower for Following {
    fn role(&self, write: &AccountWrite) -> Option<Role> {
        self.index.role(write)
    }

    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        if self.ctx.warm.written(write) {
            self.ctx.ready.signal.give();
        }
        for (venue, tapped) in &self.taps {
            if venue.info().role(&write.owner, &write.data).is_some() {
                tapped.tap.account(write);
            }
        }
        self.atas.lent(|| self.index.written(w, put, write));
        for task in self.ctx.tasks.each() {
            task.written(w, put, write);
        }
    }

    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
        for (venue, tapped) in &self.taps {
            if tx.keys.contains(&venue.info().program) {
                tapped.tap.transaction(tx);
            }
        }
        self.index.transaction(w, tx);
        for task in self.ctx.tasks.each() {
            task.transaction(w, tx);
        }
    }

    fn boundary(&mut self, w: &mut Writer<'_>) {
        self.atas.lent(|| self.index.boundary(w));
        for task in self.ctx.tasks.each() {
            task.boundary(w);
        }
    }

    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
        self.index.forget(store, victim)
    }
}
