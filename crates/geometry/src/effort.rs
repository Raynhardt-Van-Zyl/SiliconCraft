//! A count of the work done, so that the tests can check how it grows without measuring time.

#[cfg(test)]
thread_local! {
    static LOOKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count one look at a span, a node, an edge or a pair of edges. Does nothing outside the tests.
pub(crate) fn look() {
    #[cfg(test)]
    LOOKS.set(LOOKS.get() + 1);
}

/// How many looks a step takes on this thread.
#[cfg(test)]
pub(crate) fn looks<T>(step: impl FnOnce() -> T) -> (u64, T) {
    let before = LOOKS.get();
    let result = step();
    (LOOKS.get() - before, result)
}
