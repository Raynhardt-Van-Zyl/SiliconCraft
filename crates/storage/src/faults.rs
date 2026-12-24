//! Lets the tests of other crates stop a save at one of its steps. Only with the feature `fault-injection`, which
//! no program turns on.

use std::cell::RefCell;
use std::sync::Arc;

use siliconcraft_refusal::Result;

type AtStep = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

thread_local! {
    static AT_STEP: RefCell<Option<AtStep>> = const { RefCell::new(None) };
}

/// Run `work`, in which every save of this thread calls `at_step` after each of its steps. An error from it ends
/// the save there, as an error of the file system would.
///
/// A save calls it from several threads. The steps are named `sibling` (once for each file that changes),
/// `changes`, `journal`, `prepared` and `checked`. Then the save is committed, and `renamed`, `committed`,
/// `published` (once for each of these files), `durable`, `retirement-renamed`, `retirement-synced` and
/// `completed` follow. A save that first finishes an interrupted one begins with the steps from `published` on. One that
/// keeps what it replaces has the step `kept` before all of these, when the copy is whole.
///
/// The addition of a package can finish an interrupted save too. Its own steps are `package-checked`, before it writes
/// anything, and `package-added`.
pub fn during_saves<R>(at_step: impl Fn(&str) -> Result<()> + Send + Sync + 'static, work: impl FnOnce() -> R) -> R {
    struct Restore(Option<AtStep>);
    impl Drop for Restore {
        fn drop(&mut self) {
            AT_STEP.set(self.0.take());
        }
    }
    let _restore = Restore(AT_STEP.replace(Some(Arc::new(at_step))));
    work()
}

/// What the saves of this thread do at each step now.
pub(crate) fn at_step() -> impl Fn(&str) -> Result<()> + Sync {
    let hook = AT_STEP.with_borrow(Clone::clone);
    move |step| hook.as_ref().map_or(Ok(()), |hook| hook(step))
}
