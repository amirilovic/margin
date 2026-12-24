//! One guest instance on a worker thread of its own, and the rule for answering the core.
//!
//! The core applies every edit to its text first, then calls [`Worker::send`] with the change and
//! the text version the change produces. `send` never waits. The worker thread takes the changes
//! that are waiting, tells the guest about all of them and answers once, for the newest version.
//! The answer names that version, and the core applies it only while it is still the current one
//! ([`Update::applies_to`]). A guest slower than typing therefore falls behind while the person
//! types and catches up when typing pauses, and the window never waits for it.
//!
//! Failures stay inside the tab:
//! - A trap stops the instance at once.
//! - A call that runs past its deadline is interrupted. The first time, the worker opens a new
//!   instance from its copy of the text and answers with that. A second miss in a row stops the
//!   instance.
//! - After a stop the worker thread ends and the core shows the text component with a banner.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use wasmtime::Store;

use super::runtime::{Ctx, EDIT_DEADLINE, GuestError, OPEN_DEADLINE, Runtime, ticks};

/// A guest of one world, as the worker drives it. The adapter for a world implements this.
pub trait Guest: Send + Sized + 'static {
    /// What the core tells the guest: a text change, a command.
    type Change: Send + 'static;
    /// What the guest answers: the blocks that changed, decorations, a layout.
    type Answer: Send + 'static;
    /// What every instance of this guest is made from, such as the compiled component.
    type Env: Clone + Send + 'static;

    /// Opens an instance on `text` and returns it with its answer for the whole text. The
    /// worker sets the store's deadline to [`Deadlines::open`] first.
    fn open(
        runtime: &Runtime,
        env: &Self::Env,
        store: &mut Store<Ctx>,
        text: &str,
    ) -> Result<(Self, Self::Answer), GuestError>;

    /// Tells the guest about `changes`, oldest first, and returns its answer for the text after
    /// the last one. The worker sets the deadline first.
    fn apply(
        &mut self,
        store: &mut Store<Ctx>,
        changes: &[Self::Change],
    ) -> Result<Self::Answer, GuestError>;

    /// How `change` moves the text. The worker keeps a copy of the text with it, to open a new
    /// instance after a missed deadline. A guest without text leaves this alone.
    fn mirror(_text: &mut String, _change: &Self::Change) {}
}

#[derive(Clone, Copy, Debug)]
pub struct Deadlines {
    pub edit: Duration,
    pub open: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            edit: EDIT_DEADLINE,
            open: OPEN_DEADLINE,
        }
    }
}

/// What a worker tells the core.
#[derive(Debug)]
pub enum Update<A> {
    /// The guest's answer for the text at `version`.
    Answer { version: u64, answer: A },
    /// The instance is gone. The text is safe in the core.
    Stopped(GuestError),
}

impl<A> Update<A> {
    /// Whether the core may apply this answer: it is for the version the core's text is at now.
    /// An answer for an older version refers to bytes that no longer exist.
    pub fn applies_to(&self, current: u64) -> bool {
        matches!(self, Update::Answer { version, .. } if *version == current)
    }
}

struct Message<C> {
    version: u64,
    change: C,
}

/// The core's end of a worker. Dropping it ends the thread.
pub struct Worker<G: Guest> {
    changes: Option<Sender<Message<G::Change>>>,
}

impl<G: Guest> Worker<G> {
    /// Starts a worker thread that opens an instance on `text` (the text at `version`) and
    /// answers on `updates`. `memory_mb` is the manifest's memory limit.
    pub fn spawn(
        runtime: Arc<Runtime>,
        env: G::Env,
        text: String,
        version: u64,
        memory_mb: Option<u32>,
        deadlines: Deadlines,
        updates: UnboundedSender<Update<G::Answer>>,
    ) -> Self {
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("component".into()).spawn({
            let updates = updates.clone();
            move || {
                run::<G>(
                    runtime, env, text, version, memory_mb, deadlines, rx, updates,
                )
            }
        });
        if let Err(err) = spawned {
            let _ = updates.unbounded_send(Update::Stopped(GuestError::Failed(format!(
                "starting the worker: {err}"
            ))));
        }
        Self { changes: Some(tx) }
    }

    /// Passes a change to the worker. `version` is the text version the change produces. Never
    /// waits. After the instance stopped, the change is dropped.
    pub fn send(&self, version: u64, change: G::Change) {
        if let Some(tx) = &self.changes {
            let _ = tx.send(Message { version, change });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run<G: Guest>(
    runtime: Arc<Runtime>,
    env: G::Env,
    text: String,
    mut version: u64,
    memory_mb: Option<u32>,
    deadlines: Deadlines,
    changes: Receiver<Message<G::Change>>,
    updates: UnboundedSender<Update<G::Answer>>,
) {
    let mut mirror = text;
    let open = |mirror: &str| -> Result<(G, Store<Ctx>, G::Answer), GuestError> {
        let mut store = runtime.store(memory_mb);
        store.set_epoch_deadline(ticks(deadlines.open));
        let (guest, answer) = G::open(&runtime, &env, &mut store, mirror)
            .map_err(|e| reclassify(e, deadlines.open))?;
        Ok((guest, store, answer))
    };
    let (mut guest, mut store) = match open(&mirror) {
        Ok((guest, store, answer)) => {
            let _ = updates.unbounded_send(Update::Answer { version, answer });
            (guest, store)
        }
        Err(err) => {
            let _ = updates.unbounded_send(Update::Stopped(err));
            return;
        }
    };
    let mut misses = 0;
    while let Ok(first) = changes.recv() {
        // Everything that is waiting goes to the guest in one call, and its answer is for the
        // newest of them.
        let mut batch = vec![first];
        while let Ok(more) = changes.try_recv() {
            batch.push(more);
        }
        for message in &batch {
            G::mirror(&mut mirror, &message.change);
        }
        version = batch.last().map_or(version, |m| m.version);
        let batch: Vec<G::Change> = batch.into_iter().map(|m| m.change).collect();
        store.set_epoch_deadline(ticks(deadlines.edit));
        match guest.apply(&mut store, &batch) {
            Ok(answer) => {
                misses = 0;
                let _ = updates.unbounded_send(Update::Answer { version, answer });
            }
            Err(err) => match reclassify(err, deadlines.edit) {
                GuestError::TimedOut(after) => {
                    misses += 1;
                    if misses >= 2 {
                        let _ =
                            updates.unbounded_send(Update::Stopped(GuestError::TimedOut(after)));
                        return;
                    }
                    log::warn!("a guest missed its {after:?} deadline; opening a new instance");
                    match open(&mirror) {
                        Ok((g, s, answer)) => {
                            guest = g;
                            store = s;
                            let _ = updates.unbounded_send(Update::Answer { version, answer });
                        }
                        Err(err) => {
                            let _ = updates.unbounded_send(Update::Stopped(err));
                            return;
                        }
                    }
                }
                other => {
                    let _ = updates.unbounded_send(Update::Stopped(other));
                    return;
                }
            },
        }
    }
}

/// A guest adapter may hand back a wasmtime interrupt as a trap message; keep the class.
fn reclassify(err: GuestError, deadline: Duration) -> GuestError {
    match err {
        GuestError::Trapped(why) if why.contains("interrupt") => GuestError::TimedOut(deadline),
        other => other,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::time::Instant;

    use futures::channel::mpsc::{UnboundedReceiver, unbounded};
    use wasmtime::component::{Component, Instance, TypedFunc};

    use super::*;

    /// How long a test waits for something that must happen. A slow runner can take seconds for
    /// what takes milliseconds here, so this is far above any honest delay. It only matters when
    /// the test is about to fail.
    const LONG: Duration = Duration::from_secs(120);

    /// The next update, or `None` after `wait`. Waits with `LONG` for an update that must come,
    /// and with a short time to check that none does.
    fn next<A>(rx: &mut UnboundedReceiver<Update<A>>, wait: Duration) -> Option<Update<A>> {
        let end = Instant::now() + wait;
        while Instant::now() < end {
            if let Ok(update) = rx.try_recv() {
                return Some(update);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }

    /// Holds a [`Slow`] guest's `apply` until the test lets it go, so the test decides when the
    /// guest is busy instead of racing a timer.
    struct Gate {
        open: std::sync::Mutex<bool>,
        opened: std::sync::Condvar,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Gate {
                open: std::sync::Mutex::new(false),
                opened: std::sync::Condvar::new(),
            })
        }

        fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }

        fn wait(&self) {
            let open = self.open.lock().unwrap();
            let _ = self
                .opened
                .wait_timeout_while(open, LONG, |open| !*open)
                .unwrap();
        }
    }

    /// A guest in plain Rust, for the rules that do not need WebAssembly: it is busy until its
    /// gate opens, and it counts what it was told.
    struct Slow(Arc<Gate>);

    impl Guest for Slow {
        type Change = (usize, usize, String);
        type Answer = usize;
        type Env = Arc<Gate>;

        fn open(
            _: &Runtime,
            gate: &Arc<Gate>,
            _: &mut Store<Ctx>,
            text: &str,
        ) -> Result<(Self, usize), GuestError> {
            Ok((Slow(gate.clone()), text.len()))
        }

        fn apply(
            &mut self,
            _: &mut Store<Ctx>,
            changes: &[Self::Change],
        ) -> Result<usize, GuestError> {
            self.0.wait();
            Ok(changes.len())
        }

        fn mirror(text: &mut String, (start, end, with): &Self::Change) {
            text.replace_range(*start..*end, with);
        }
    }

    /// A guest compiled from WAT. Its one function takes a mode: 0 returns, 1 traps, 2 never
    /// returns.
    const WAT: &str = r#"
    (component
      (core module $m
        (func (export "run") (param i32)
          (if (i32.eq (local.get 0) (i32.const 1)) (then unreachable))
          (if (i32.eq (local.get 0) (i32.const 2)) (then (loop $l (br $l))))))
      (core instance $i (instantiate $m))
      (func (export "run") (param "mode" u32) (canon lift (core func $i "run"))))
    "#;

    struct Wat {
        run: TypedFunc<(u32,), ()>,
        /// The text the instance was opened with, to see what a new instance starts from.
        opened_with: String,
    }

    impl Guest for Wat {
        type Change = u32;
        type Answer = String;
        type Env = Component;

        fn open(
            runtime: &Runtime,
            component: &Component,
            store: &mut Store<Ctx>,
            text: &str,
        ) -> Result<(Self, String), GuestError> {
            let linker = runtime
                .linker()
                .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
            let instance: Instance = linker
                .instantiate(&mut *store, component)
                .map_err(|e| GuestError::classify(e, OPEN_DEADLINE))?;
            let run = instance
                .get_typed_func::<(u32,), ()>(&mut *store, "run")
                .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
            Ok((
                Wat {
                    run,
                    opened_with: text.to_string(),
                },
                format!("open {text}"),
            ))
        }

        fn apply(&mut self, store: &mut Store<Ctx>, changes: &[u32]) -> Result<String, GuestError> {
            for mode in changes {
                self.run
                    .call(&mut *store, (*mode,))
                    .map_err(|e| GuestError::classify(e, EDIT_DEADLINE))?;
            }
            Ok(format!("ok {}", self.opened_with))
        }

        fn mirror(text: &mut String, change: &u32) {
            text.push_str(&format!("[{change}]"));
        }
    }

    fn wat_worker(
        runtime: &Arc<Runtime>,
        text: &str,
    ) -> (Worker<Wat>, UnboundedReceiver<Update<String>>) {
        let component = runtime.compile(WAT.as_bytes()).unwrap();
        let (tx, mut rx) = unbounded();
        let worker = Worker::<Wat>::spawn(
            runtime.clone(),
            component,
            text.to_string(),
            0,
            None,
            Deadlines {
                edit: Duration::from_millis(100),
                open: LONG,
            },
            tx,
        );
        match next(&mut rx, LONG) {
            Some(Update::Answer { version: 0, answer }) => {
                assert_eq!(answer, format!("open {text}"))
            }
            other => panic!("the guest did not open: {other:?}"),
        }
        (worker, rx)
    }

    #[test]
    fn changes_that_wait_are_answered_once_for_the_newest_version() {
        let runtime = Arc::new(Runtime::new(None).unwrap());
        let (tx, mut rx) = unbounded();
        let gate = Gate::new();
        let worker = Worker::<Slow>::spawn(
            runtime,
            gate.clone(),
            "abc".into(),
            0,
            None,
            Deadlines::default(),
            tx,
        );
        assert!(matches!(
            next(&mut rx, LONG),
            Some(Update::Answer {
                version: 0,
                answer: 3
            })
        ));
        // Ten keystrokes arrive while the guest is busy with the first: it stays busy until the
        // gate opens.
        for version in 1..=10u64 {
            worker.send(version, (0, 0, "x".into()));
        }
        gate.open();
        let mut told = 0;
        let mut newest = 0;
        let mut answers = 0;
        while told < 10 {
            match next(&mut rx, LONG) {
                Some(Update::Answer { version, answer }) => {
                    told += answer;
                    newest = version;
                    answers += 1;
                }
                other => {
                    panic!("waiting for the guest to hear of 10 changes, told {told}: {other:?}")
                }
            }
        }
        assert_eq!(told, 10, "the guest heard of every change once");
        assert_eq!(newest, 10, "the last answer is for the newest version");
        assert!(
            answers < 10,
            "{answers} answers for 10 changes: the guest caught up in batches"
        );
        // Nothing more comes: no change is told twice.
        assert!(next(&mut rx, Duration::from_millis(300)).is_none());
    }

    #[test]
    fn an_answer_for_an_older_version_is_never_applied() {
        let old: Update<()> = Update::Answer {
            version: 5,
            answer: (),
        };
        // The core's text moved from 5 to 6 while the guest worked.
        assert!(old.applies_to(5));
        assert!(!old.applies_to(6));
        assert!(!Update::<()>::Stopped(GuestError::Dead).applies_to(5));
    }

    #[test]
    fn a_trap_stops_that_instance_and_not_the_next_one() {
        let runtime = Arc::new(Runtime::new(None).unwrap());
        let (worker, mut rx) = wat_worker(&runtime, "doc");
        worker.send(1, 0);
        assert!(matches!(
            next(&mut rx, LONG),
            Some(Update::Answer { version: 1, .. })
        ));
        worker.send(2, 1);
        match next(&mut rx, LONG) {
            Some(Update::Stopped(GuestError::Trapped(_))) => {}
            other => panic!("expected a trap, got {other:?}"),
        }
        // The window's text is the core's: another tab on the same engine works.
        let (other, mut other_rx) = wat_worker(&runtime, "other");
        other.send(1, 0);
        assert!(matches!(
            next(&mut other_rx, LONG),
            Some(Update::Answer { version: 1, .. })
        ));
    }

    #[test]
    fn a_hang_is_stopped_at_the_deadline_and_the_second_miss_in_a_row_ends_the_instance() {
        let runtime = Arc::new(Runtime::new(None).unwrap());
        let (worker, mut rx) = wat_worker(&runtime, "doc");
        // First miss: stopped at about 100 ms, then a new instance from the worker's copy of
        // the text answers.
        let started = Instant::now();
        worker.send(1, 2);
        match next(&mut rx, LONG) {
            Some(Update::Answer { version: 1, answer }) => {
                assert_eq!(
                    answer, "open doc[2]",
                    "a new instance opened on the text as it is"
                );
            }
            other => panic!("expected a new instance, got {other:?}"),
        }
        let waited = started.elapsed();
        assert!(
            // A timer may fire a few milliseconds early on a busy runner.
            waited >= Duration::from_millis(90),
            "stopped early: {waited:?}"
        );
        assert!(
            waited < Duration::from_millis(1500),
            "stopped late: {waited:?}"
        );
        // The new instance works, which clears the miss.
        worker.send(2, 0);
        assert!(matches!(
            next(&mut rx, LONG),
            Some(Update::Answer { version: 2, .. })
        ));
        worker.send(3, 2);
        assert!(matches!(
            next(&mut rx, LONG),
            Some(Update::Answer { version: 3, .. })
        ));
        // Two misses in a row end it.
        worker.send(4, 2);
        match next(&mut rx, LONG) {
            Some(Update::Stopped(GuestError::TimedOut(after))) => {
                assert_eq!(after, Duration::from_millis(100))
            }
            other => panic!("expected the instance to stop, got {other:?}"),
        }
    }

    #[test]
    fn compiled_modules_are_cached_and_a_newer_module_is_compiled_again() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let runtime = Runtime::new(Some(cache.clone())).unwrap();
        let module = dir.path().join("guest.wasm");
        std::fs::write(&module, WAT).unwrap();
        runtime.load("ext", "1.0.0", &module).unwrap();
        let compiled = runtime.cache_path("ext", "1.0.0", &module).unwrap();
        assert!(
            compiled.starts_with(cache.join("ext/1.0.0")),
            "{compiled:?}"
        );
        assert!(compiled.is_file());
        let first = compiled.metadata().unwrap().modified().unwrap();
        // A second load reads the copy and leaves it alone.
        runtime.load("ext", "1.0.0", &module).unwrap();
        assert_eq!(compiled.metadata().unwrap().modified().unwrap(), first);
        // A module written after the copy is compiled again.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&module, WAT).unwrap();
        runtime.load("ext", "1.0.0", &module).unwrap();
        assert!(compiled.metadata().unwrap().modified().unwrap() > first);
        // A damaged copy is replaced, not trusted.
        std::fs::write(&compiled, b"not a module").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&module, WAT).unwrap();
        runtime.load("ext", "1.0.0", &module).unwrap();
        assert!(std::fs::read(&compiled).unwrap().len() > 100);
    }
}
