//! Frame demand for windows paced by the shared `CVDisplayLink` registry.
//!
//! Kept free of platform dependencies so Huterm's `gpui_display_link_demand`
//! integration test can compile it directly.

use std::cell::Cell;

/// Consecutive idle ticks after which a window leaves its display's link.
///
/// Leaving after a single idle tick put keystroke frames about a frame behind
/// `CAMetalDisplayLink` pacing, even though a resume draws at once: typing
/// kept leaving and rejoining the link. Staying subscribed through short
/// pauses keeps ordinary input on the running link. 30 ticks is 250 ms at
/// 120 Hz.
pub const IDLE_TICKS_BEFORE_LEAVING: u8 = 30;

/// Frame demand for a window paced by the shared `CVDisplayLink` registry.
///
/// A window leaves its display's link after [`IDLE_TICKS_BEFORE_LEAVING`]
/// consecutive ticks in which GPUI neither presented nor asked for another
/// frame, so an idle window receives no callbacks, and a display's link stops
/// once all its windows are idle.
/// Waking only records demand: the window rejoins the link on a later
/// main-queue turn, because GPUI's frame waker must not take the window lock.
#[derive(Default)]
pub struct DisplayLinkDemand {
    /// Whether the window may receive frames: visible and not inside a
    /// synchronous transaction draw.
    active: Cell<bool>,
    /// Whether the window is subscribed to its display's link.
    subscribed: Cell<bool>,
    /// Whether GPUI asked for a frame since the current tick began.
    woken: Cell<bool>,
    /// Whether GPUI presented since the current tick began.
    presented: Cell<bool>,
    /// Whether a task to rejoin the link is already queued.
    resume_queued: Cell<bool>,
    /// Consecutive ticks without a present or a frame request.
    idle_ticks: Cell<u8>,
}

impl DisplayLinkDemand {
    /// Records that the window may receive frames and whether it subscribed.
    pub fn started(&self, subscribed: bool) {
        self.active.set(true);
        self.subscribed.set(subscribed);
        self.idle_ticks.set(0);
    }

    /// Records that the window left its display's link and may not rejoin it
    /// until it starts again.
    pub fn stopped(&self) {
        self.active.set(false);
        self.subscribed.set(false);
        self.presented.set(false);
        self.idle_ticks.set(0);
    }

    /// Records a frame request. Returns whether the caller must queue a task
    /// that rejoins the link, which [`Self::take_resume`] then confirms.
    pub fn wake(&self) -> bool {
        self.woken.set(true);
        let resume = self.active.get() && !self.subscribed.get() && !self.resume_queued.get();
        if resume {
            self.resume_queued.set(true);
        }
        resume
    }

    pub fn subscribed(&self) -> bool {
        self.subscribed.get()
    }

    /// Consumes a queued resume. Returns whether the window should still
    /// rejoin its display's link.
    pub fn take_resume(&self) -> bool {
        self.resume_queued.set(false);
        self.active.get() && !self.subscribed.get()
    }

    pub fn did_present(&self) {
        self.presented.set(true);
    }

    pub fn begin_frame(&self) {
        self.woken.set(false);
        self.presented.set(false);
    }

    /// Ends a tick. Returns whether the window should leave its display's
    /// link because GPUI neither presented nor asked for another frame for
    /// [`IDLE_TICKS_BEFORE_LEAVING`] ticks.
    pub fn end_frame(&self) -> bool {
        if self.presented.get() || self.woken.get() {
            self.idle_ticks.set(0);
            return false;
        }
        let idle_ticks = self.idle_ticks.get().saturating_add(1);
        self.idle_ticks.set(idle_ticks);
        let pause = self.subscribed.get() && idle_ticks >= IDLE_TICKS_BEFORE_LEAVING;
        if pause {
            self.subscribed.set(false);
            self.idle_ticks.set(0);
        }
        pause
    }
}
