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
//! These calls of the crate are not repeated, because no passing denial reaches them: locking
//! `project.toml` (it already waits for the other session), reading the manifest through the locked
//! handle, reading a file's identity from an open handle, and stepping through an opened listing.
//! Flushing a directory happens only on Unix, where a second flush can hide lost data.

use std::io;
use std::path::Path;
use std::thread;
use std::time::Duration;

/// The most that one storage call waits in total.
pub(crate) const LIMIT: Duration = Duration::from_secs(2);
/// The wait after the first denial of an operation. Each further wait of the operation is twice as long.
const FIRST_WAIT: Duration = Duration::from_millis(2);
const LONGEST_WAIT: Duration = Duration::from_millis(250);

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
            #[cfg(test)]
            rehearsal: None,
        }
    }

    /// Follow the rules of Windows, or of other systems, and ask `rehearsal` about every step.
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
        let kept = self.remaining / 2;
        self.remaining -= kept;
        let _ = self.retry(Step::Discard, path, run);
        self.remaining += kept;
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
                    Ok(Look::Ready) | Err(_) => Err(refuse(denial)),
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
    use std::rc::Rc;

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
