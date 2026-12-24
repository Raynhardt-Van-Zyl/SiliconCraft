//! Repeats file operations that Windows denies for a moment.
//!
//! On Windows, a virus scanner, an indexer, a backup or a sync client that has a file open can make
//! renaming, replacing, removing or reading it fail. Moving a folder fails while anything inside it is
//! open. The denial passes when the other program closes the file, usually within milliseconds.
//!
//! [`Patience`] repeats such an operation after short, growing waits. Each storage call has its own,
//! and all the waits of that call together stay within [`LIMIT`]. After that every operation gets a
//! single try, and a denied one reports its first error. Any other error is reported at once, and so is
//! every error on other systems, where a permission error does not pass.
//!
//! An operation is repeated only where that is safe:
//!
//! - Reading, opening a folder listing, creating missing parent folders and writing a file that only
//!   this call uses have no effect that a second try could spoil.
//! - A rename, a hard link or the removal of a document may have taken effect although an error came
//!   back, and another program may have changed the target during the wait. [`Patience::repeat`]
//!   looks at the files before each further try, so nothing is published twice, a finished operation is
//!   not reported as failed, and a foreign change is not overwritten.
//! - Creating a new file or folder never takes over one that already exists, even if the denied try
//!   may have made it.
//!
//! [`Patience::each`] does one step for many files on a few threads. No thread waits: what was denied is
//! collected, the call waits once for all of it, and then tries it again. So the limit and the rules above
//! hold for a step with many files as they do for one file.
//!
//! These calls of the crate are not repeated, because no passing denial reaches them: locking
//! `project.toml` (it already waits for the other session), reading the manifest through the locked
//! handle, reading a file's identity from an open handle, and stepping through an opened listing.
//! Flushing a directory happens only on Unix, where a second flush can hide lost data.

use std::io;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// The most that one storage call waits in total.
pub(crate) const LIMIT: Duration = Duration::from_secs(2);
/// The wait after the first denial of an operation. Each further wait of the operation is twice as long.
const FIRST_WAIT: Duration = Duration::from_millis(2);
const LONGEST_WAIT: Duration = Duration::from_millis(250);
/// How many threads work on the files of one step. They mostly wait for the disk and for a virus scanner,
/// so this is not the number of processors.
const THREADS: usize = 8;

/// The Windows errors that another program's open file causes.
const ACCESS_DENIED: i32 = 5;
const SHARING_VIOLATION: i32 = 32;
const LOCK_VIOLATION: i32 = 33;
const DIR_NOT_EMPTY: i32 = 145;

/// The kind of file operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Read a file, a file's metadata or a path, or open a folder listing.
    Read,
    /// Create a folder and its parents where they are missing.
    CreateFolders,
    /// Create a file or folder that must not exist yet.
    Reserve,
    /// Write a file that only this call uses.
    Write,
    Rename,
    Link,
    /// Remove a document that is no longer in the design.
    Remove,
    /// Remove a file or folder that only this call uses.
    Discard,
}

/// How one try of an item went.
enum Outcome<R, E> {
    Done(R),
    /// It may pass after a wait.
    Denied(E),
    Failed(E),
}

/// What the files say before an operation runs again.
pub(crate) enum Look<T, E> {
    /// A denied try took effect after all: the result is already in place.
    Done(T),
    /// The operation may run.
    Ready,
    /// Another program has changed something, so the operation must not run.
    Refuse(E),
}

/// The waiting that one storage call may still do.
pub(crate) struct Patience {
    remaining: Duration,
    waits: u32,
    windows: bool,
    /// Whether the last operation failed because it was denied until no waiting was left.
    denied: bool,
    #[cfg(test)]
    pub(crate) threads: usize,
    #[cfg(test)]
    rehearsal: Option<Rehearsal>,
}

/// A hook called for every try and in place of every wait, so tests can deny operations.
#[cfg(test)]
pub(crate) type Rehearsal = Box<dyn FnMut(Event<'_>) -> Fault>;

#[cfg(test)]
pub(crate) enum Event<'a> {
    Try(Step, &'a Path),
    Wait(Duration),
}

/// What a test does to a try. The numbers are Windows error codes.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    None,
    /// Fail without doing anything.
    Denied(i32),
    /// Do the operation, then report an error.
    TookEffect(i32),
}

impl Patience {
    pub(crate) fn new() -> Self {
        Self {
            remaining: LIMIT,
            waits: 0,
            windows: cfg!(windows),
            denied: false,
            #[cfg(test)]
            threads: THREADS,
            #[cfg(test)]
            rehearsal: None,
        }
    }

    /// Patience for a single try of each operation.
    pub(crate) fn single_try() -> Self {
        Self { remaining: Duration::ZERO, ..Self::new() }
    }

    /// Follow the rules of Windows, or of other systems, and ask `rehearsal` about every step. The files
    /// of one step are then worked on in order and in the calling thread.
    #[cfg(test)]
    pub(crate) fn rehearsed(windows: bool, rehearsal: impl FnMut(Event<'_>) -> Fault + 'static) -> Self {
        Self { windows, rehearsal: Some(Box::new(rehearsal)), ..Self::new() }
    }

    /// How often this call has waited. Anything read before the latest wait may be out of date.
    pub(crate) fn waits(&self) -> u32 {
        self.waits
    }

    /// Run an operation that has the same outcome however often it runs.
    pub(crate) fn retry<T>(&mut self, step: Step, path: &Path, run: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        self.repeat(step, path, self.waits, run, || Ok(Look::Ready), |error| error)
    }

    /// Remove something that only this call uses. What cannot be removed is left behind. This uses at
    /// most half of the waiting that is left, so that the steps after it can still wait.
    pub(crate) fn discard(&mut self, path: &Path, run: impl FnMut() -> io::Result<()>) {
        let _ = self.sparing(|patience| patience.retry(Step::Discard, path, run));
    }

    /// Do something that a call can go on without, with at most half of the waiting that is left.
    pub(crate) fn sparing<R>(&mut self, work: impl FnOnce(&mut Self) -> R) -> R {
        let kept = self.remaining / 2;
        self.remaining -= kept;
        let result = work(self);
        self.remaining += kept;
        result
    }

    /// Remove files as [`Self::discard`] removes one. A file that is not there is as good as removed.
    pub(crate) fn discard_each(&mut self, paths: &[PathBuf], remove: impl Fn(&Path) -> io::Result<()> + Sync) {
        let remove = |patience: &mut Self, path: &PathBuf| match patience.retry(Step::Discard, path, || remove(path)) {
            Err(error) if patience.denied => Err(error),
            _ => Ok(()),
        };
        let _ = self.sparing(|patience| patience.each(paths, remove));
    }

    /// Do `work` for each item, on a few threads, and return the results in the order of the items.
    ///
    /// `work` gets a patience that does not wait. Items whose work failed with a denial are tried again
    /// after a wait of this call, which is one wait for all of them. `work` must therefore be able to start
    /// over, and has to look at the files first if [`Self::waits`] has changed. No more items are started
    /// once one has failed for another reason. The error returned is that of the first item to fail, in the
    /// order of the items: the threads take them in this order and finish what they took.
    pub(crate) fn each<T: Sync, R: Send, E: Send>(
        &mut self,
        items: &[T],
        work: impl Fn(&mut Patience, &T) -> Result<R, E> + Sync,
    ) -> Result<Vec<R>, E> {
        let mut results: Vec<Option<R>> = items.iter().map(|_| None).collect();
        let mut pending: Vec<(usize, &T, Option<E>)> = items.iter().enumerate().map(|(index, item)| (index, item, None)).collect();
        let mut wait = FIRST_WAIT;
        loop {
            let tried: Vec<&T> = pending.iter().map(|&(_, item, _)| item).collect();
            let mut outcomes = self.try_each(&tried, &work).into_iter();
            let mut denied = Vec::new();
            for (index, item, first_denial) in pending {
                match outcomes.next() {
                    Some(Outcome::Done(result)) => {
                        if let Some(slot) = results.get_mut(index) {
                            *slot = Some(result);
                        }
                    }
                    Some(Outcome::Denied(error)) => denied.push((index, item, first_denial.or(Some(error)))),
                    Some(Outcome::Failed(error)) => return Err(error),
                    // Without a failure there is an outcome for every item.
                    None => {}
                }
            }
            if denied.is_empty() || !self.wait(&mut wait) {
                return match denied.into_iter().find_map(|(_, _, first_denial)| first_denial) {
                    Some(error) => Err(error),
                    None => Ok(results.into_iter().flatten().collect()),
                };
            }
            pending = denied;
        }
    }

    /// Try each item once. The outcomes are in the order of the items, but behind the first failure some can
    /// be missing.
    fn try_each<T: Sync, R: Send, E: Send>(
        &mut self,
        items: &[&T],
        work: &(impl Fn(&mut Patience, &T) -> Result<R, E> + Sync),
    ) -> Vec<Outcome<R, E>> {
        let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
        let run = |mut patience: Patience| {
            let mut outcomes = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { break };
                let outcome = match work(&mut patience, item) {
                    Ok(result) => Outcome::Done(result),
                    Err(error) if patience.denied => Outcome::Denied(error),
                    Err(error) => {
                        stop.store(true, Ordering::Relaxed);
                        Outcome::Failed(error)
                    }
                };
                outcomes.push((index, outcome));
            }
            (outcomes, patience)
        };
        let (threads, waits, windows) = (self.threads().min(items.len()), self.waits, self.windows);
        let single_try = || Self { waits, windows, ..Self::single_try() };
        #[cfg_attr(not(test), allow(unused_mut))]
        let mut own = single_try();
        #[cfg(test)]
        {
            own.rehearsal = self.rehearsal.take();
        }
        let (mut outcomes, own) = thread::scope(|scope| {
            // If the system has no thread to spare, the work takes longer.
            let helpers = (1..threads).map_while(|_| thread::Builder::new().spawn_scoped(scope, || run(single_try()).0).ok());
            let helpers: Vec<_> = helpers.collect();
            let (mut outcomes, own) = run(own);
            for helper in helpers {
                outcomes.extend(helper.join().unwrap_or_else(|payload| panic::resume_unwind(payload)));
            }
            (outcomes, own)
        });
        #[cfg(test)]
        {
            self.rehearsal = own.rehearsal;
        }
        #[cfg(not(test))]
        let _ = own;
        outcomes.sort_unstable_by_key(|&(index, _)| index);
        outcomes.into_iter().map(|(_, outcome)| outcome).collect()
    }

    fn threads(&self) -> usize {
        #[cfg(test)]
        {
            if self.rehearsal.is_some() { 1 } else { self.threads }
        }
        #[cfg(not(test))]
        THREADS
    }

    /// Run an operation that must not blindly run twice. `look` says whether it may run. It is asked
    /// before every try that follows a wait, counting from the moment [`Self::waits`] was `since`, and
    /// after the last denied try. If `look` itself is denied, the operation waits too.
    pub(crate) fn repeat<T, E>(
        &mut self,
        step: Step,
        path: &Path,
        since: u32,
        mut run: impl FnMut() -> io::Result<T>,
        mut look: impl FnMut() -> io::Result<Look<T, E>>,
        refuse: impl Fn(io::Error) -> E,
    ) -> Result<T, E> {
        let mut first_denial = None;
        let mut wait = FIRST_WAIT;
        self.denied = false;
        loop {
            let ready = if self.waits == since { Ok(Look::Ready) } else { look() };
            let outcome = match ready {
                Ok(Look::Done(value)) => return Ok(value),
                Ok(Look::Refuse(refusal)) => return Err(refusal),
                Ok(Look::Ready) => self.attempt(step, path, &mut run),
                Err(error) => Err(error),
            };
            let error = match outcome {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            if !self.may_pass(step, &error) {
                return Err(refuse(error));
            }
            let denial = first_denial.take().unwrap_or(error);
            if !self.wait(&mut wait) {
                return match look() {
                    Ok(Look::Done(value)) => Ok(value),
                    Ok(Look::Refuse(refusal)) => Err(refusal),
                    Ok(Look::Ready) | Err(_) => {
                        self.denied = true;
                        Err(refuse(denial))
                    }
                };
            }
            first_denial = Some(denial);
        }
    }

    /// Whether the error can be another program's brief hold on a file. Windows has no separate code
    /// for a permission that is really missing, so that one is repeated too, within the limit.
    fn may_pass(&self, step: Step, error: &io::Error) -> bool {
        self.windows
            && match error.raw_os_error() {
                Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION) => true,
                // A removed file can stay listed until its last user closes it. For any other step this
                // means that a folder holds something that is not ours.
                Some(DIR_NOT_EMPTY) => step == Step::Discard,
                _ => false,
            }
    }

    /// Wait, unless this call has already waited for as long as it may.
    fn wait(&mut self, next: &mut Duration) -> bool {
        let wait = (*next).min(self.remaining);
        if wait.is_zero() {
            return false;
        }
        self.remaining -= wait;
        self.waits += 1;
        *next = (*next * 2).min(LONGEST_WAIT);
        #[cfg(test)]
        if let Some(rehearsal) = &mut self.rehearsal {
            rehearsal(Event::Wait(wait));
            return true;
        }
        thread::sleep(wait);
        true
    }

    fn attempt<T>(&mut self, step: Step, path: &Path, run: &mut impl FnMut() -> io::Result<T>) -> io::Result<T> {
        #[cfg(test)]
        if let Some(rehearsal) = &mut self.rehearsal {
            match rehearsal(Event::Try(step, path)) {
                Fault::None => {}
                Fault::Denied(code) => return Err(io::Error::from_raw_os_error(code)),
                Fault::TookEffect(code) => return run().and_then(|_| Err(io::Error::from_raw_os_error(code))),
            }
        }
        #[cfg(not(test))]
        let _ = (step, path);
        run()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::rc::Rc;
    use std::sync::{Condvar, Mutex};

    use proptest::prelude::*;

    use super::*;

    const NOT_FOUND: i32 = 2;

    fn denied(code: i32) -> io::Error {
        io::Error::from_raw_os_error(code)
    }

    /// Patience that records its waits instead of sleeping.
    fn recorded(windows: bool) -> (Patience, Rc<RefCell<Vec<Duration>>>) {
        let waits = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&waits);
        let patience = Patience::rehearsed(windows, move |event| {
            if let Event::Wait(wait) = event {
                log.borrow_mut().push(wait);
            }
            Fault::None
        });
        (patience, waits)
    }

    fn code<T>(result: io::Result<T>) -> Option<i32> {
        result.err().and_then(|error| error.raw_os_error())
    }

    #[test]
    fn a_lasting_denial_uses_the_whole_limit_once_and_reports_the_first_error() {
        let (mut patience, waits) = recorded(true);
        let mut tries = 0;
        let result = patience.retry(Step::Rename, Path::new("a"), || -> io::Result<()> {
            tries += 1;
            Err(denied(if tries == 1 { SHARING_VIOLATION } else { ACCESS_DENIED }))
        });
        assert_eq!(code(result), Some(SHARING_VIOLATION));
        assert_eq!(waits.borrow().iter().sum::<Duration>(), LIMIT);
        let millis: Vec<u128> = waits.borrow().iter().map(Duration::as_millis).collect();
        assert_eq!(millis, [2, 4, 8, 16, 32, 64, 128, 250, 250, 250, 250, 250, 250, 246]);
        assert_eq!(tries, 15);

        // The limit is for all operations of the call together: the next one gets a single try.
        let mut tries = 0;
        let result = patience.retry(Step::Rename, Path::new("b"), || -> io::Result<()> {
            tries += 1;
            Err(denied(LOCK_VIOLATION))
        });
        assert_eq!((code(result), tries, waits.borrow().len()), (Some(LOCK_VIOLATION), 1, 14));
    }

    #[test]
    fn cleaning_up_keeps_half_of_the_waiting_for_later_steps() {
        let (mut patience, waits) = recorded(true);
        let waited = || waits.borrow().iter().sum::<Duration>();
        patience.discard(Path::new("a"), || Err(denied(SHARING_VIOLATION)));
        assert_eq!(waited(), LIMIT / 2);
        patience.discard(Path::new("b"), || Err(denied(DIR_NOT_EMPTY)));
        assert_eq!(waited(), LIMIT * 3 / 4);
        // A step that matters may use all that is left, and the limit holds for all of them together.
        assert!(patience.retry(Step::Rename, Path::new("c"), || -> io::Result<()> { Err(denied(ACCESS_DENIED)) }).is_err());
        assert_eq!(waited(), LIMIT);
        patience.discard(Path::new("d"), || Err(denied(ACCESS_DENIED)));
        assert_eq!(waited(), LIMIT);
    }

    #[test]
    fn each_operation_starts_with_a_short_wait() {
        let (mut patience, waits) = recorded(true);
        for _ in 0..3 {
            let mut left = 2;
            let result = patience.retry(Step::Read, Path::new("a"), || {
                left -= 1;
                if left < 0 { Ok(left) } else { Err(denied(SHARING_VIOLATION)) }
            });
            assert_eq!(result.ok(), Some(-1));
        }
        let millis: Vec<u128> = waits.borrow().iter().map(Duration::as_millis).collect();
        assert_eq!(millis, [2, 4, 2, 4, 2, 4]);
    }

    #[test]
    fn only_passing_windows_denials_are_repeated() {
        let steps = [Step::Read, Step::CreateFolders, Step::Reserve, Step::Write, Step::Rename, Step::Link, Step::Remove, Step::Discard];
        for windows in [true, false] {
            for step in steps {
                // 2, 80, 112 and 183: not found, exists, disk full and exists.
                for error in [ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION, DIR_NOT_EMPTY, NOT_FOUND, 80, 112, 183] {
                    let passing = windows
                        && match error {
                            ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION => true,
                            DIR_NOT_EMPTY => step == Step::Discard,
                            _ => false,
                        };
                    let (mut patience, waits) = recorded(windows);
                    let mut tries = 0;
                    let result = patience.retry(step, Path::new("a"), || {
                        tries += 1;
                        if tries == 1 { Err(denied(error)) } else { Ok(()) }
                    });
                    assert_eq!(code(result), if passing { None } else { Some(error) }, "{step:?} {error} on Windows: {windows}");
                    assert_eq!((tries, waits.borrow().len()), if passing { (2, 1) } else { (1, 0) });
                }
            }
        }
        let error = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(!recorded(true).0.may_pass(Step::Rename, &error), "an error that Windows did not report");
        assert_eq!(Patience::new().may_pass(Step::Rename, &denied(ACCESS_DENIED)), cfg!(windows));
    }

    #[test]
    fn an_operation_that_never_waited_is_not_looked_at() {
        let (mut patience, _) = recorded(true);
        let never = || -> io::Result<Look<(), io::Error>> { Err(denied(NOT_FOUND)) };
        assert!(patience.repeat(Step::Rename, Path::new("a"), 0, || Ok(()), never, |error| error).is_ok());
        // After a wait in an earlier operation, the first try is checked as well.
        assert!(patience.wait(&mut FIRST_WAIT.clone()));
        let mut ran = false;
        let run = || {
            ran = true;
            Ok(())
        };
        let result = patience.repeat(Step::Rename, Path::new("a"), 0, run, never, |error| error);
        assert_eq!((code(result), ran), (Some(NOT_FOUND), false));
    }

    #[test]
    fn the_last_try_may_have_taken_effect_too() {
        let (mut patience, waits) = recorded(true);
        // The first operation succeeds in its last try, the second in the only one that is left.
        for last in [15, 1] {
            let effect = Cell::new(false);
            let mut tries = 0;
            let run = || {
                tries += 1;
                effect.set(tries == last);
                Err(denied(ACCESS_DENIED))
            };
            let look = || Ok(if effect.get() { Look::Done(()) } else { Look::Ready });
            let since = patience.waits();
            assert!(patience.repeat(Step::Link, Path::new("a"), since, run, look, |error| error).is_ok());
            assert_eq!((tries, waits.borrow().len()), (last, 14));
        }
    }

    /// Patience for `threads` threads, with real waits.
    fn threaded(windows: bool, threads: usize) -> Patience {
        Patience { windows, threads, ..Patience::new() }
    }

    #[test]
    fn work_on_many_items_is_shared_and_its_results_are_in_order() {
        let items: Vec<usize> = (0..500).collect();
        for threads in [1, 2, 8, 600] {
            let workers = Mutex::new(BTreeMap::new());
            let another = Condvar::new();
            let results = threaded(true, threads).each(&items, |patience, &item| {
                assert_eq!((patience.remaining, patience.waits()), (Duration::ZERO, 0));
                let mut workers = workers.lock().unwrap();
                *workers.entry(format!("{:?}", thread::current().id())).or_insert(0) += 1;
                another.notify_all();
                // Keep this item until a second thread has one. On a busy computer a thread can take long to start.
                drop(another.wait_timeout_while(workers, Duration::from_secs(300), |workers| threads > 1 && workers.len() < 2).unwrap());
                Ok::<_, io::Error>(item * 2)
            });
            assert_eq!(results.unwrap(), items.iter().map(|item| item * 2).collect::<Vec<_>>());
            let workers = workers.into_inner().unwrap();
            assert_eq!(workers.values().sum::<i32>(), 500);
            assert!(workers.len() <= threads && (threads == 1 || workers.len() > 1), "{threads} threads: {workers:?}");
        }
        assert!(threaded(true, 8).each(&[], |_, _: &u8| Ok::<_, io::Error>(())).unwrap().is_empty());
    }

    #[test]
    fn one_wait_serves_every_denied_item() {
        let (mut patience, waits) = recorded(true);
        // Item 7 is denied three times, every other odd item once.
        let items: Vec<usize> = (0..100).collect();
        let tries: Vec<AtomicUsize> = items.iter().map(|_| AtomicUsize::new(0)).collect();
        let results = patience.each(&items, |patience, &item| {
            let denials = if item == 7 { 3 } else { item % 2 };
            let tried = tries[item].fetch_add(1, Ordering::Relaxed);
            patience.retry(Step::Rename, Path::new("a"), || if tried < denials { Err(denied(SHARING_VIOLATION)) } else { Ok(item) })
        });
        assert_eq!(results.unwrap(), items);
        let millis: Vec<u128> = waits.borrow().iter().map(Duration::as_millis).collect();
        assert_eq!(millis, [2, 4, 8]);
        assert_eq!(patience.waits(), 3);
        let tries: Vec<usize> = tries.into_iter().take(9).map(AtomicUsize::into_inner).collect();
        assert_eq!(tries, [1, 2, 1, 2, 1, 2, 1, 4, 1]);
    }

    #[test]
    fn a_denial_of_many_items_lasts_for_the_limit_and_reports_the_first_error_of_the_first_item() {
        let (mut patience, waits) = recorded(true);
        let tries = AtomicUsize::new(0);
        let result = patience.each(&[3, 4, 5], |patience, &item| {
            let first_round = tries.fetch_add(1, Ordering::Relaxed) < 3;
            let code = if first_round { SHARING_VIOLATION } else { ACCESS_DENIED };
            patience
                .retry(Step::Read, Path::new("a"), || if item == 3 { Ok(()) } else { Err(denied(code)) })
                .map_err(|error| (item, error.raw_os_error()))
        });
        assert_eq!(result, Err((4, Some(SHARING_VIOLATION))));
        assert_eq!(waits.borrow().iter().sum::<Duration>(), LIMIT);
        // Three tries at first, then two for each of the fourteen waits.
        assert_eq!(tries.into_inner(), 3 + 2 * 14);
        // On another system the same error is final.
        let (mut patience, waits) = recorded(false);
        let result =
            patience.each(&[3, 4], |patience, _| patience.retry(Step::Read, Path::new("a"), || -> io::Result<()> { Err(denied(ACCESS_DENIED)) }));
        assert_eq!((code(result), waits.borrow().len()), (Some(ACCESS_DENIED), 0));
    }

    #[test]
    fn removing_many_files_goes_on_after_a_failure_and_keeps_half_of_the_waiting() {
        let (mut patience, waits) = recorded(true);
        let paths: Vec<PathBuf> = (0..20).map(|index| PathBuf::from(index.to_string())).collect();
        let tries: Vec<AtomicUsize> = paths.iter().map(|_| AtomicUsize::new(0)).collect();
        patience.discard_each(&paths, |path| {
            let index: usize = path.to_str().unwrap().parse().unwrap();
            tries[index].fetch_add(1, Ordering::Relaxed);
            match index {
                2 => Err(denied(NOT_FOUND)),
                9 => Err(denied(SHARING_VIOLATION)),
                _ => Ok(()),
            }
        });
        let waited = waits.borrow().iter().sum::<Duration>();
        assert_eq!(waited, LIMIT / 2);
        let tries: Vec<usize> = tries.into_iter().map(AtomicUsize::into_inner).collect();
        let once = |(index, &tries): (usize, &usize)| (tries == 1) == (index != 9);
        assert!(tries.iter().enumerate().all(once), "{tries:?}");
    }

    /// What one try of the simulated operation does.
    #[derive(Debug, Clone, Copy)]
    enum Try {
        Succeeds,
        Denied(i32),
        TakesEffectButIsDenied(i32),
        Fails,
    }

    #[derive(Debug, PartialEq)]
    enum Refused {
        Error(Option<i32>),
        Changed,
    }

    #[derive(Default)]
    struct World {
        tries: usize,
        effects: u32,
        changed: bool,
        looks: usize,
        look_denied: bool,
        waited: Duration,
        first_error: Option<i32>,
        ran_blindly: bool,
    }

    fn a_try() -> impl Strategy<Value = Try> {
        let code = prop::sample::select(vec![ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION]);
        prop_oneof![
            1 => Just(Try::Succeeds),
            6 => code.clone().prop_map(Try::Denied),
            2 => code.prop_map(Try::TakesEffectButIsDenied),
            1 => Just(Try::Fails),
        ]
    }

    /// How often an item is denied, and whether its work then succeeds.
    type Script = (usize, bool);

    /// What [`Patience::each`] returns if it may wait `waits` times: the number of the item to blame, and
    /// whether it was denied.
    fn expected(items: &[Script], waits: usize) -> Result<Vec<usize>, (usize, bool)> {
        for round in 0..=waits {
            if let Some(failed) = items.iter().position(|&(denials, succeeds)| denials == round && !succeeds) {
                return Err((failed, false));
            }
            if items.iter().all(|&(denials, _)| denials <= round) {
                break;
            }
        }
        match items.iter().position(|&(denials, _)| denials > waits) {
            Some(denied) => Err((denied, true)),
            None => Ok((0..items.len()).collect()),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

        /// The result does not depend on the number of threads or on which of them is faster.
        #[test]
        fn work_on_many_items_has_one_outcome(
            items in prop::collection::vec((prop_oneof![6 => Just(0_usize), 1 => 1_usize..5], prop::bool::weighted(0.97)), 0..60),
            threads in 1_usize..12,
        ) {
            let tries: Vec<AtomicUsize> = items.iter().map(|_| AtomicUsize::new(0)).collect();
            let indices: Vec<usize> = (0..items.len()).collect();
            // Enough for waits of 2 and 4 ms.
            let mut patience = Patience { remaining: Duration::from_millis(6), ..threaded(true, threads) };
            let result = patience.each(&indices, |patience, &index| {
                let (denials, succeeds) = items[index];
                let tried = tries[index].fetch_add(1, Ordering::Relaxed);
                patience.retry(Step::Read, Path::new("a"), || match tried.cmp(&denials) {
                    std::cmp::Ordering::Less => Err(denied(LOCK_VIOLATION)),
                    std::cmp::Ordering::Equal if succeeds => Ok(index),
                    _ => Err(denied(NOT_FOUND)),
                }).map_err(|error| (index, error.raw_os_error() == Some(LOCK_VIOLATION)))
            });
            prop_assert_eq!(result, expected(&items, 2));
        }
    }

    proptest! {
        /// Whatever happens to the tries and the looks between them, the operation takes effect at
        /// most once, a finished one succeeds, and it never runs after a foreign change.
        #[test]
        fn a_repeated_operation_takes_effect_at_most_once(
            script in prop::collection::vec(a_try(), 0..20),
            looks_denied in prop::collection::vec(any::<bool>(), 0..20),
            change_after in prop::option::of(1_usize..16),
        ) {
            let world = Rc::new(RefCell::new(World::default()));
            let on_wait = Rc::clone(&world);
            let mut waits = 0;
            let mut patience = Patience::rehearsed(true, move |event| {
                if let Event::Wait(wait) = event {
                    waits += 1;
                    let mut world = on_wait.borrow_mut();
                    world.waited += wait;
                    world.changed |= Some(waits) == change_after && world.effects == 0;
                }
                Fault::None
            });
            let run = || {
                let mut world = world.borrow_mut();
                world.ran_blindly |= world.changed || world.effects > 0;
                // A script that ends goes on being denied.
                let this = script.get(world.tries).copied().unwrap_or(Try::Denied(ACCESS_DENIED));
                world.tries += 1;
                let error = match this {
                    Try::Succeeds | Try::TakesEffectButIsDenied(_) => {
                        world.effects += 1;
                        match this {
                            Try::TakesEffectButIsDenied(code) => code,
                            _ => return Ok(()),
                        }
                    }
                    Try::Denied(code) => code,
                    Try::Fails => NOT_FOUND,
                };
                world.first_error.get_or_insert(error);
                Err(denied(error))
            };
            let look = || {
                let mut world = world.borrow_mut();
                world.look_denied = looks_denied.get(world.looks).copied().unwrap_or(false);
                world.looks += 1;
                if world.look_denied {
                    return Err(denied(SHARING_VIOLATION));
                }
                Ok(if world.effects > 0 {
                    Look::Done(())
                } else if world.changed {
                    Look::Refuse(Refused::Changed)
                } else {
                    Look::Ready
                })
            };
            let result = patience.repeat(Step::Rename, Path::new("a"), 0, run, look, |error| Refused::Error(error.raw_os_error()));

            let world = world.borrow();
            prop_assert!(!world.ran_blindly);
            prop_assert!(world.effects <= 1);
            prop_assert!(world.waited <= LIMIT);
            match result {
                Ok(()) => prop_assert_eq!(world.effects, 1),
                Err(Refused::Changed) => prop_assert!(world.changed && world.effects == 0),
                Err(Refused::Error(Some(NOT_FOUND))) => prop_assert_eq!(world.effects, 0),
                Err(Refused::Error(code)) => {
                    prop_assert_eq!(code, world.first_error);
                    prop_assert_eq!(world.waited, LIMIT);
                    prop_assert!(world.effects == 0 || world.look_denied, "a finished operation was reported as failed");
                }
            }
        }
    }
}
