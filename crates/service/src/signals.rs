//! **What stops the service**: `SIGTERM` or `SIGINT`, once; and what has
//! it save its snapshot: `SIGUSR1`, each time ([`on_snapshot`]).
//!
//! The first of them halts the service ([`Halt`]): the listeners stop
//! taking connections, the router stops (its last work first, then its
//! threads, five seconds at most), the log writes what it holds, and the
//! process ends with status 0. A signal is logged by its name; nothing
//! else of it is.

use std::future::{poll_fn, Future};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use dad_source::Stop;
use tokio::runtime::Runtime;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::watch;

use crate::log::{Level, Log, Record};

/// **The service's halt**: told once, seen by every clone, by a thread
/// that sleeps on it and by a future that awaits it.
#[derive(Clone)]
pub struct Halt {
    stop: Stop,
    told: Arc<watch::Sender<bool>>,
}

impl Default for Halt {
    fn default() -> Halt {
        Halt::new()
    }
}

impl Halt {
    pub fn new() -> Halt {
        Halt {
            stop: Stop::new(),
            told: Arc::new(watch::Sender::new(false)),
        }
    }

    /// Halts: whoever sleeps or awaits on it is woken.
    pub fn halt(&self) {
        self.stop.stop();
        self.told.send_replace(true);
    }

    pub fn is_halted(&self) -> bool {
        self.stop.is_stopped()
    }

    /// Sleeps `d`, or less if halted meanwhile; whether it was.
    pub fn sleep(&self, d: Duration) -> bool {
        self.stop.sleep(d)
    }

    /// Sleeps until halted.
    pub fn wait(&self) {
        self.stop.sleep(Duration::MAX);
    }

    /// What `f` ends with, or `None` where halted first.
    pub async fn unless<F: Future>(&self, f: F) -> Option<F::Output> {
        let mut f = pin!(f);
        let mut halted = pin!(self.halted());
        poll_fn(|cx| {
            if let Poll::Ready(v) = f.as_mut().poll(cx) {
                return Poll::Ready(Some(v));
            }
            if halted.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    }

    /// A future that ends once halted.
    pub async fn halted(&self) {
        let mut told = self.told.subscribe();
        while !*told.borrow_and_update() {
            if told.changed().await.is_err() {
                return;
            }
        }
    }
}

/// **Halts on the first `SIGTERM` or `SIGINT`**, logged by its name: its
/// handlers are installed on `rt` before this returns, and from then on
/// neither signal ends the process by itself.
pub fn listen(rt: &Runtime, halt: &Halt, log: &Log) -> std::io::Result<()> {
    let _inside = rt.enter();
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let (halt, log) = (halt.clone(), log.clone());
    rt.spawn(async move {
        let name = poll_fn(|cx| {
            if term.poll_recv(cx).is_ready() {
                return Poll::Ready("SIGTERM");
            }
            if int.poll_recv(cx).is_ready() {
                return Poll::Ready("SIGINT");
            }
            Poll::Pending
        })
        .await;
        // The halt first: a log that waits for room does not delay it.
        halt.halt();
        log.event_async(Record::new(Level::Info, "signal").word("signal", name))
            .await;
    });
    Ok(())
}

/// **Calls `save` at each `SIGUSR1`**, and logs the signal with the word
/// `save` gives of what came of it. Signals that come together are one.
/// Its handler is installed on `rt` before this returns: without it the
/// signal ends the process.
pub fn on_snapshot(
    rt: &Runtime,
    log: &Log,
    save: impl Fn() -> &'static str + Send + 'static,
) -> std::io::Result<()> {
    let _inside = rt.enter();
    let mut asked = signal(SignalKind::user_defined1())?;
    let log = log.clone();
    rt.spawn(async move {
        while asked.recv().await.is_some() {
            let said = Record::new(Level::Info, "signal").word("signal", "SIGUSR1");
            log.event_async(said.word("snapshot", save())).await;
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use crate::log::tests::Gate;

    fn runtime() -> Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime")
    }

    /// **`SIGTERM` halts at once, whatever the log**: with the log's output
    /// stuck and its ring full, reserve included, the halt comes before the
    /// signal's line waits for room. The signal is sent to this test's own
    /// process, which nothing else here listens for, once its handler is
    /// installed.
    #[test]
    fn a_signal_halts_at_once_with_the_logs_ring_full() {
        let gate = Gate::closed();
        let block = Record::new(Level::Info, "filler").bytes();
        let log = Log::with(
            &dad_router::Settings::default(),
            Box::new(gate.clone()),
            4 * block,
            crate::log::WAIT,
        )
        .expect("the log");
        log.event(Record::new(Level::Info, "filler"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !gate.waiting.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..3 {
            log.event(Record::new(Level::Info, "filler"));
        }
        let rt = runtime();
        let halt = Halt::new();
        listen(&rt, &halt, &log).expect("the handlers");
        let asked = Instant::now();
        let pid = std::process::id().to_string();
        let sent = std::process::Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("kill runs");
        assert!(sent.success());
        while !halt.is_halted() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let took = asked.elapsed();
        assert!(halt.is_halted());
        assert!(took < Duration::from_millis(500), "{took:?}");
        // Once the output moves, the signal's line finds its room.
        gate.open();
        let said = |g: &Gate| {
            g.lines()
                .iter()
                .any(|l| l.contains("\"signal\":\"SIGTERM\""))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !said(&gate) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        log.stop();
        assert!(said(&gate), "{:?}", gate.lines());
    }

    /// **`SIGUSR1` has the snapshot saved and stops nothing**: each time it
    /// comes, `save` is called and the line says what it answered.
    #[test]
    fn sigusr1_asks_for_a_snapshot_each_time() {
        use std::sync::atomic::AtomicUsize;
        let gate = Gate::closed();
        gate.open();
        let log = Log::with(
            &dad_router::Settings::default(),
            Box::new(gate.clone()),
            1 << 16,
            crate::log::WAIT,
        )
        .expect("the log");
        let rt = runtime();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        on_snapshot(&rt, &log, move || {
            counted.fetch_add(1, Ordering::AcqRel);
            "asked"
        })
        .expect("the handler");
        let pid = std::process::id().to_string();
        for n in 1..=2 {
            let sent = std::process::Command::new("kill")
                .args(["-USR1", &pid])
                .status()
                .expect("kill runs");
            assert!(sent.success());
            let deadline = Instant::now() + Duration::from_secs(5);
            let said = |g: &Gate| {
                let asked = |l: &&String| l.contains("SIGUSR1") && l.contains("asked");
                g.lines().iter().filter(asked).count()
            };
            while said(&gate) < n && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!((said(&gate), calls.load(Ordering::Acquire)), (n, n));
        }
    }

    #[test]
    fn a_halt_wakes_a_thread_that_sleeps_and_a_future_that_awaits() {
        let halt = Halt::new();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let sleeper = {
            let halt = halt.clone();
            std::thread::spawn(move || halt.sleep(Duration::from_secs(30)))
        };
        let waiter = {
            let halt = halt.clone();
            std::thread::spawn(move || rt.block_on(halt.halted()))
        };
        std::thread::sleep(Duration::from_millis(20));
        assert!(!halt.is_halted());
        halt.halt();
        assert!(sleeper.join().expect("the sleeper"));
        waiter.join().expect("the waiter");
        // Halted already: it ends at once.
        assert!(halt.sleep(Duration::from_secs(30)));
    }
}
