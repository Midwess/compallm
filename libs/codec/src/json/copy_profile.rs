use std::cell::Cell;

thread_local! {
    static COPIED: Cell<usize> = const { Cell::new(0) };
    static STAGED_OUTPUT: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn record(bytes: usize) {
    COPIED.with(|total| total.set(total.get() + bytes));
}

/// Returns and resets explicit input copies into JSON decode scratch on this thread.
pub fn take_copied_input_bytes() -> usize {
    COPIED.with(|total| total.replace(0))
}

pub(super) fn record_staged_output(bytes: usize) {
    STAGED_OUTPUT.with(|total| total.set(total.get() + bytes));
}

/// Returns and resets bytes staged in JSON encoder overflow scratch on this thread.
pub fn take_staged_output_bytes() -> usize {
    STAGED_OUTPUT.with(|total| total.replace(0))
}
