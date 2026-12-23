use super::{FLOW_MAX_BYTES, FLOW_MAX_SIGNALS};

// A single registration owns its limits across all flow openings and closes.
// Only signals use a time window. Pulls can proceed as soon as credit returns.
#[derive(Default)]
pub(super) struct Budget {
    pub pending: usize,
    pub incoming: SignalWindow,
    pub outgoing: SignalWindow,
}

#[derive(Default)]
pub(super) struct SignalWindow {
    start: u64,
    count: usize,
    bytes: usize,
}

impl SignalWindow {
    pub(super) fn take(&mut self, now: u64, bytes: usize) -> bool {
        if now < self.start || now - self.start >= 1000 {
            self.start = now;
            self.count = 0;
            self.bytes = 0;
        }
        if self.count == FLOW_MAX_SIGNALS || bytes > FLOW_MAX_BYTES - self.bytes {
            return false;
        }
        self.count += 1;
        self.bytes += bytes;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_windows_bound_bytes_and_count_and_reset_after_clock_changes() {
        let mut window = SignalWindow::default();
        for _ in 0..FLOW_MAX_SIGNALS {
            assert!(window.take(1500, 0));
        }
        assert!(!window.take(2499, 0));
        assert!(window.take(2500, FLOW_MAX_BYTES));
        assert!(!window.take(2501, 1));
        assert!(window.take(0, FLOW_MAX_BYTES));
    }
}
