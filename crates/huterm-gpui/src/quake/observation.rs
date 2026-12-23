//! Native producers publish coalesced facts without entering GPUI.
use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};

pub(crate) const CHANGED: u8 = 1;
pub(crate) const DISPLAY: u8 = 2;

#[derive(Clone)]
pub(crate) struct Signal(Arc<State>);
struct State {
    sender: async_channel::Sender<()>,
    flags: AtomicU8,
    diagnostics: bool,
    fact_wakes: AtomicU64,
}
impl Signal {
    pub fn new(sender: async_channel::Sender<()>) -> Self {
        Self(Arc::new(State {
            sender,
            flags: AtomicU8::new(DISPLAY),
            diagnostics: std::env::var_os("HUTERM_QUAKE_SMOKE").is_some(),
            fact_wakes: AtomicU64::new(0),
        }))
    }
    pub fn fact_wakes(&self) -> u64 {
        self.0.fact_wakes.load(Ordering::Relaxed)
    }
    pub fn notify(&self, flags: u8) {
        if self.0.diagnostics {
            self.0.fact_wakes.fetch_add(1, Ordering::Relaxed);
        }
        self.0.flags.fetch_or(flags, Ordering::AcqRel);
        let _ = self.0.sender.try_send(());
    }
    pub fn take(&self) -> u8 {
        self.0.flags.swap(0, Ordering::AcqRel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn facts_coalesce_into_one_wake() {
        let (sender, receiver) = async_channel::bounded(1);
        let signal = Signal::new(sender);
        signal.take();
        signal.notify(CHANGED);
        signal.notify(DISPLAY);
        assert_eq!(receiver.len(), 1);
        assert_eq!(signal.take(), CHANGED | DISPLAY);
        assert_eq!(signal.take(), 0);
    }
}
