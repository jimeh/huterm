//! Compile the macOS `cv-display-link` patch's frame-demand tracker directly.
#[rustfmt::skip]
#[path = "../../../third-party/vendor/gpui_platform_macos-0.3.0/src/display_link_demand.rs"]
mod demand;

use demand::{DisplayLinkDemand, IDLE_TICKS_BEFORE_LEAVING};

/// Runs idle ticks until the window leaves its link and returns how many it
/// took, or `None` if it stayed past the grace period.
fn idle_ticks_until_leaving(demand: &DisplayLinkDemand) -> Option<u8> {
    (1..=IDLE_TICKS_BEFORE_LEAVING + 1).find(|_| {
        demand.begin_frame();
        demand.end_frame()
    })
}

#[test]
fn demand_leaves_the_link_only_after_an_idle_stretch() {
    let demand = DisplayLinkDemand::default();
    demand.started(true);

    for _ in 1..IDLE_TICKS_BEFORE_LEAVING {
        demand.begin_frame();
        assert!(!demand.end_frame(), "a short idle stretch keeps the link");
    }
    demand.begin_frame();
    demand.did_present();
    assert!(!demand.end_frame(), "a tick that presented keeps the link");
    for _ in 1..IDLE_TICKS_BEFORE_LEAVING {
        demand.begin_frame();
        assert!(!demand.end_frame(), "a present restarts the idle stretch");
    }
    demand.begin_frame();
    assert!(!demand.wake(), "a subscribed window needs no resume");
    assert!(!demand.end_frame(), "a frame request keeps the link");

    assert_eq!(
        idle_ticks_until_leaving(&demand),
        Some(IDLE_TICKS_BEFORE_LEAVING),
        "a frame request restarts the idle stretch, which then leaves",
    );
    assert!(!demand.subscribed(), "leaving the link unsubscribes");
    demand.begin_frame();
    assert!(
        !demand.end_frame(),
        "a straggler tick after leaving does nothing"
    );
}

#[test]
fn demand_resumes_once_per_idle_period_and_only_while_active() {
    let demand = DisplayLinkDemand::default();
    assert!(!demand.wake(), "a window that never started stays idle");

    demand.started(true);
    assert!(idle_ticks_until_leaving(&demand).is_some());
    assert!(demand.wake(), "the first request after leaving resumes");
    assert!(!demand.wake(), "later requests share the queued resume");
    assert!(demand.take_resume());
    demand.started(true);
    assert!(!demand.wake());

    assert_eq!(
        idle_ticks_until_leaving(&demand),
        Some(IDLE_TICKS_BEFORE_LEAVING),
        "a resumed window gets a full idle stretch",
    );
    assert!(demand.wake());
    demand.stopped();
    assert!(!demand.take_resume(), "a stop cancels the queued resume");
    assert!(!demand.wake(), "a stopped window does not resume");
}
