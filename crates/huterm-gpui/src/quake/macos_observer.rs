//! Main-thread `AppKit` notifications for a Quake window.
use super::*;
use crate::quake::observation::{CHANGED, DISPLAY, Signal};
use objc::{declare::ClassDecl, runtime::Sel};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::OnceLock,
    time::Duration,
};

thread_local! {
    static OBSERVERS: RefCell<HashMap<usize, Rc<Inbox>>> = RefCell::default();
}
struct Inbox {
    native_transition: Cell<bool>,
    signal: Signal,
}
#[derive(Clone)]
pub(crate) struct Observer(Rc<Observation>);
struct Observation {
    target: Retained,
    inbox: Rc<Inbox>,
    platform: Platform,
}
impl Drop for Observation {
    fn drop(&mut self) {
        // SAFETY: Remove only this owned observer from both registration centers.
        unsafe {
            if let Ok(center) = center() {
                let _: () = msg_send![center, removeObserver:self.target.0];
            }
            if let Ok(center) = workspace_center() {
                let _: () = msg_send![center, removeObserver:self.target.0];
            }
        }
        OBSERVERS.with(|entries| {
            entries.borrow_mut().remove(&(self.target.0 as usize))
        });
    }
}
impl Window {
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit notification registration inventory"
    )]
    pub fn observe(
        &self,
        signal: Signal,
        platform: &Platform,
    ) -> anyhow::Result<Observer> {
        // SAFETY: Retained NSWindow and observer live on the main thread. Selectors
        // publish facts only, so synchronous AppKit delivery cannot reenter GPUI.
        unsafe {
            let target: *mut Object = msg_send![observer_class()?, new];
            ensure!(!target.is_null(), "Quake observer unavailable");
            let inbox = Rc::new(Inbox {
                native_transition: Cell::new(false),
                signal,
            });
            OBSERVERS.with(|entries| {
                entries
                    .borrow_mut()
                    .insert(target as usize, Rc::clone(&inbox))
            });
            let observer = Observer(Rc::new(Observation {
                target: Retained(target),
                inbox,
                platform: platform.clone(),
            }));
            let center = center()?;
            for name in [
                c"NSWindowDidMoveNotification",
                c"NSWindowDidResizeNotification",
                c"NSWindowDidChangeOcclusionStateNotification",
            ] {
                register(
                    center,
                    target,
                    name,
                    sel!(changed:),
                    self.0.native.0,
                )?;
            }
            for name in [
                c"NSWindowDidChangeBackingPropertiesNotification",
                c"NSWindowDidChangeScreenNotification",
            ] {
                register(
                    center,
                    target,
                    name,
                    sel!(displayChanged:),
                    self.0.native.0,
                )?;
            }
            for name in [
                c"NSWindowDidBecomeKeyNotification",
                c"NSWindowDidResignKeyNotification",
                c"NSApplicationDidBecomeActiveNotification",
                c"NSApplicationDidResignActiveNotification",
                c"NSApplicationDidHideNotification",
                c"NSApplicationDidUnhideNotification",
            ] {
                register(
                    center,
                    target,
                    name,
                    sel!(changed:),
                    std::ptr::null_mut(),
                )?;
            }
            register(
                center,
                target,
                c"NSApplicationDidChangeScreenParametersNotification",
                sel!(displayChanged:),
                std::ptr::null_mut(),
            )?;
            for name in [
                c"NSWindowWillEnterFullScreenNotification",
                c"NSWindowWillExitFullScreenNotification",
            ] {
                register(
                    center,
                    target,
                    name,
                    sel!(willTransition:),
                    self.0.native.0,
                )?;
            }
            for name in [
                c"NSWindowDidEnterFullScreenNotification",
                c"NSWindowDidExitFullScreenNotification",
            ] {
                register(
                    center,
                    target,
                    name,
                    sel!(didTransition:),
                    self.0.native.0,
                )?;
            }
            let workspace = workspace_center()?;
            for name in [
                c"NSWorkspaceActiveSpaceDidChangeNotification",
                c"NSWorkspaceScreensDidWakeNotification",
                c"NSWorkspaceDidActivateApplicationNotification",
            ] {
                register(
                    workspace,
                    target,
                    name,
                    sel!(displayChanged:),
                    std::ptr::null_mut(),
                )?;
            }
            observer.0.inbox.signal.notify(DISPLAY);
            Ok(observer)
        }
    }
}
impl Observer {
    #[expect(clippy::unused_self, reason = "shared X11 observation contract")]
    pub fn failed(&self) -> bool {
        false
    }
    pub fn native_idle(&self) -> bool {
        !self.0.inbox.native_transition.get()
    }
    pub fn refresh_period(&self, display: &Display) -> Option<Duration> {
        // SAFETY: Screen is selected afresh from NSScreen.screens on the main thread.
        unsafe {
            let screen = self.screen(display).ok()?;
            let interval: f64 = msg_send![screen, minimumRefreshInterval];
            Duration::try_from_secs_f64(interval)
                .ok()
                .filter(|period| !period.is_zero())
        }
    }
    fn screen(&self, display: &Display) -> anyhow::Result<*mut Object> {
        let displays = self.0.platform.displays()?;
        let index = displays
            .iter()
            .position(|candidate| candidate.id == display.id)
            .context("animation display disconnected")?;
        // SAFETY: No event-loop turn occurs between matching the display and indexing
        // the authoritative screen list; still validate its current count.
        unsafe {
            let screens: *mut Object = msg_send![class("NSScreen")?, screens];
            let count: usize = msg_send![screens, count];
            ensure!(index < count, "animation screen unavailable");
            let screen: *mut Object = msg_send![screens, objectAtIndex:index];
            ensure!(!screen.is_null(), "animation screen unavailable");
            Ok(screen)
        }
    }
}
pub(crate) fn work_area_changed() {
    OBSERVERS.with(|entries| {
        for inbox in entries.borrow().values() {
            inbox.signal.notify(DISPLAY);
        }
    });
}
unsafe fn center() -> anyhow::Result<*mut Object> {
    // SAFETY: Main-thread Foundation singleton.
    unsafe { Ok(msg_send![class("NSNotificationCenter")?, defaultCenter]) }
}
unsafe fn workspace_center() -> anyhow::Result<*mut Object> {
    // SAFETY: Main-thread AppKit singleton.
    unsafe {
        let workspace: *mut Object =
            msg_send![class("NSWorkspace")?, sharedWorkspace];
        Ok(msg_send![workspace, notificationCenter])
    }
}
unsafe fn register(
    center: *mut Object,
    target: *mut Object,
    name: &CStr,
    selector: Sel,
    object: *mut Object,
) -> anyhow::Result<()> {
    // SAFETY: Named Foundation notification and retained observer with matching selector.
    unsafe {
        let name: *mut Object =
            msg_send![class("NSString")?, stringWithUTF8String:name.as_ptr()];
        let _: () = msg_send![center, addObserver:target selector:selector name:name object:object];
    }
    Ok(())
}
fn with_inbox(object: &Object, callback: impl FnOnce(&Inbox)) {
    OBSERVERS.with(|entries| {
        if let Some(inbox) =
            entries.borrow().get(&(std::ptr::from_ref(object) as usize))
        {
            callback(inbox);
        }
    });
}
extern "C" fn changed(object: &Object, _: Sel, _: *mut Object) {
    with_inbox(object, |inbox| inbox.signal.notify(CHANGED));
}
extern "C" fn display_changed(object: &Object, _: Sel, _: *mut Object) {
    with_inbox(object, |inbox| inbox.signal.notify(DISPLAY));
}
extern "C" fn will_transition(object: &Object, _: Sel, _: *mut Object) {
    with_inbox(object, |inbox| {
        inbox.native_transition.set(true);
        inbox.signal.notify(CHANGED);
    });
}
extern "C" fn did_transition(object: &Object, _: Sel, _: *mut Object) {
    with_inbox(object, |inbox| {
        inbox.native_transition.set(false);
        inbox.signal.notify(DISPLAY);
    });
}
fn observer_class() -> anyhow::Result<&'static Class> {
    static CLASS: OnceLock<Option<&'static Class>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            let mut declaration =
                ClassDecl::new("HutermQuakeObserver", Class::get("NSObject")?)?;
            // SAFETY: Every selector has one Objective-C object argument and returns void.
            unsafe {
                for (selector, callback) in [
                    (
                        sel!(changed:),
                        changed as extern "C" fn(&Object, Sel, *mut Object),
                    ),
                    (sel!(displayChanged:), display_changed),
                    (sel!(willTransition:), will_transition),
                    (sel!(didTransition:), did_transition),
                ] {
                    declaration.add_method(selector, callback);
                }
            }
            Some(declaration.register())
        })
        .context("register Quake native observer")
}
