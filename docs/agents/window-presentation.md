# Window presentation

Rules for fullscreen, Quake windows, the title row, window decorations, and
native window handles on macOS and X11. AppKit and X11 effects in this area
often reenter GPUI or arrive late, so most rules here are about ordering.

## Fullscreen

GPUI's X11 ConfigureNotify handler stores raw event origins, including
parent-relative coordinates after a reparenting window manager restores a
window. Fullscreen smokes must compare actual root geometry through xdotool;
GPUI's windowed and Quit metadata can retain the parent-relative origin even
when physical restoration is exact. Keep size and fullscreen-cache checks
strict. Do not interpret Linux WindowBounds::Windowed as absence of fullscreen;
the X11 backend reports it even while its fullscreen flag is true.

Fullscreen native observers own a separate event queue and operation gate.
Invalidate deferred non-native work in the notification callback itself, then
signal the window-owned coalesced wake to reconcile mode on a later turn.
Fullscreen scheduling uses events and one earliest-deadline timer; only macOS
windows created without a native adapter retain fallback polling. Keep the
Quake and ordinary fullscreen state owners separate, sharing only coalesced wake
and earliest-deadline mechanics. Each Quake presentation owns its observers and
pending work; animations use the shared workspace frame registration and an
active-only target-display clock or refresh-derived fallback. Hidden healthy
Quake owners have no periodic work; macOS visible non-fullscreen profiles retain
a one-second work-area safety sample for external Dock changes. AppKit setters
and presentation cleanup,
including unexpected view release, run outside GPUI update borrows.

Observe queued native notifications and the current fullscreen flag before
accepting a toggle; dispatch effects only after that intent is accepted. Native
fullscreen must remain available when the non-native adapter is unavailable.
For display recovery, expand saved content to its restored titled frame before
clamping to the visible display, or AppKit constrains the titlebar a second time.

Fullscreen completion can precede the final frame and grid publication on macOS
and X11. Smokes must wait for settled geometry and compare PTY dimensions with
the grid published in the same snapshot. Hosted macOS native Spaces may choose
a new on-screen origin; keep non-native and X11 geometry exact, and verify exact
native placement on physical displays. A late native screen-change notification
can arrive during the next non-native entry. Record it without canceling from
the callback; main-thread display identity and frame validation distinguishes
notification noise from a real display change.

AppKit 14 can deliver native did-exit with an offscreen window frame. A later
`titled` frame setter constrains that frame, so saving it for non-native entry
makes exact restoration impossible. Reconcile native exit through AppKit's
`constrainFrameRect:toScreen:` on a generation-checked foreground turn before
publishing DidExit. Skip this adjustment when non-native recovery already owns
saved state. Never clamp a non-native saved target to disguise a failed restore.
Native notification freshness must survive operation timeout while still
rejecting newer native events and close; keep its epoch separate from the
mutation generation.

AppKit's window shadow includes a thin outline in non-native fullscreen. Save
and disable `hasShadow` on entry, and restore it with the saved style before
validating exit. Keep the frame equal to the display rather than oversizing it.
For custom fullscreen, read the current NSScreen's `safeAreaInsets`; native
Spaces already handle this. Carry those logical-point insets through ChromeLayout
and every retained TerminalView. Keep safe-area padding separate from the titlebar
inset, which also controls titlebar rendering. AppKit NSEdgeInsets field order is
top/left/bottom/right, unlike GPUI's top/right/bottom/left.

Custom fullscreen on a notched display also reads `auxiliaryTopLeftArea` and
`auxiliaryTopRightArea` as notch shelves, and a top bar with `[tabs] notch`
sits on one (`shelf_bar`). The shelf comes in window coordinates, so
`ChromeLayout::build_with` trims it to the area beside a docked sidebar, or
the first tabs draw under the sidebar. When the sidebar leaves less of the
shelf than one tab at `[tabs] min_width` and the new-tab control
(`shelf_min_width`), the bar goes back under the safe area. With a shelf bar
the sidebar's own corner row (`workspace_row`) is the bar's row, as a title
row is, and without one it starts under the safe area, never across the
notch's edge. The terminal starts one point under the safe area for the
bar's border line (`shelf_line`) even while the bar is hidden. The title row
then covers that point, because nothing else paints it and the desktop
would show through.
Native Spaces report no safe area and no shelves. Window tests inject both
through `WorkspaceView::notch_override`.

Keep the original non-native fullscreen restoration display frozen and track the
last fitted display separately. Screen rearrangement can temporarily put the
old window frame on another screen; compare the target display geometry before
treating that as a transfer. Refit outside GPUI updates without changing focus,
window ordering, shadow state or presentation leases.

A native transition timeout cancels requested work without proving AppKit stopped
animating. Reject native dispatch and non-native entry while the adapter's native
transition remains unresolved, before saving state or acquiring a lease. Keep
this guard at effect dispatch so normal pending toggles can still change intent.
A late native completion still reconciles normally; an unavailable adapter must
not block explicit native fullscreen.

GPUI's macOS window-hover flag reports activation and can retain the last mouse
position after exit. Gate fullscreen tab reveal with the current AppKit pointer's
display membership so leaving for another display dismisses the overlay. Keep a
slow pointer deadline only while revealed or while the native fullscreen top
edge can receive pointer entry outside the content view. Capture pointer events
before terminal handlers and reconcile after gesture ownership changes.

## Native window handles

`transparency::Alpha` owns native alpha for ordinary and Quake windows:
the configured factor, `transparency::resolve`'s `native_alpha`, times the
normalized fade. Blur mode (macOS, `blur > 0`, and `opacity` or
`background_opacity` below 1) pins the configured factor at 1 and moves
`opacity` to the root element's GPUI opacity, because the window server's
blur fades with native alpha: on macOS 27.0.1 a probe behind a clear window
with radius 20 measured stripe sharpness 0.25 at alpha 1, 31.75 at 0.5, and
50.75 at 0.2, against 63.75 without blur. Structural underlay checks read
`Effective::translucent`, never `background < 1`, so the faded root over an
opaque background still paints one background per region. The Quake fade
stays a native-alpha factor in both modes.
`transparency::RootOpacity` keeps the root opacity the view paints apart
from the resolved one, so the painted root follows the native alpha write:
entering blur mode, native alpha goes to 1 first and the root takes the
opacity in the continuation `Alpha::sync` runs after a successful write;
leaving, the root drops to 1 in that same continuation. A failed write
publishes nothing, so the root keeps its old opacity. This orders the state,
not the screen. The native alpha write and the GPUI frame that carries the
new root opacity present separately, so a mode switch can still show one
frame at the old combination (`opacity` squared, or 1). Without a scheduled
write, as in tests or after a failed handle lookup, both apply at once.
`transparency::Blur` owns the radius
(`CGSSetWindowBackgroundBlurRadius`, resolved once with `dlsym`, on the
`windowNumber` read at the write). It writes on a later foreground turn and
reads the desired radius then; only a successful write records the applied
radius, and a failure leaves it unknown, logs once per window, and waits for
the next change, reload, or style change to try once more, with no timer.
Without the private symbols it writes nothing, keeps the radius unknown, and
reports `blur_radius=unsupported` in smoke state.
It never writes 0 to a window that never blurred or already has 0, which
avoids a radius-0 lockout reported elsewhere (it did not reproduce on macOS
27.0.1). A Quake style change, a conversion, and a native fullscreen change
mark the radius unknown, so the next frame writes it again; closing the
window drops the pending write. Native writes must preserve and
reconcile factors changed by reentrant callbacks. Opacity reload keeps the
Quake effect generation: effects read the live configured factor, and cancelling
them can discard an already-issued Show or Hide. Progress and deadlines stay
unchanged. Recovery and cleanup restore the configured factor. Without
transparency support only the configured factor drops to 1: the Quake fade
needs a compositor, not a 32-bit visual. `Alpha::sync` writes on a later
foreground turn, so a reload publishes `reloading=false` before its native
alpha lands (about 40 ms later in the Docker Quake smoke); smokes wait for the
readback instead of asserting it at publication. Background appearance
follows the shared pure policy at open, reload and decoration changes; refresh
after applying it because GPUI's native setters do not redraw.
Pane creation reads cached transparency support instead of probing X11.
Only desktop install, window open, and reload probe; a reload copies
`Desktop::transparency_support` into every window. Paint reads the resolved
`WorkspaceView::transparency`, not the support field, so a test that changes
support must resolve again and must set the desktop's cache too, or the next
reload reverts it. `DesktopHarness::support_transparency` does both. Linux CI
has no `DISPLAY`, so its probe reports `Unavailable`.

Window-only startup captures can be stale while AppKit reports the window
occluded. `isVisible` only means the window is ordered on screen; check
`occlusionState & NSWindowOcclusionStateVisible` (bit 1) for native frame
delivery. GPUI stops its display link when that bit is absent. An appearance
change can trigger a native display while paced frames remain stopped, so a
successful capture after an opacity reload does not prove frame progression.
Record occlusion alongside pane installation and snapshot progress before
attributing an empty startup capture to terminal layout or paint alpha.
Opening Opaque or delaying transparency by a frame does not resolve occlusion.

GPUI's inherent `Window::window_handle` returns its own handle; qualify
`HasWindowHandle::window_handle(window)` when obtaining the raw AppKit handle.
Map its `HandleError` explicitly into anyhow; it does not implement
`std::error::Error` with the current dependency features.

Every window reads its corner radii once as it opens, from `NSWindow`'s
private `_topCornerRadius` and `_bottomCornerRadius` behind
`respondsToSelector:` (`native_titlebar::corner_radii`), before a Quake
attach strips its style; a release without them falls back to a version
table and logs once. The pane indicator takes the radii from the current
`chrome_hidden()` and frame state on every frame, never from the open-time
state, and smoke state publishes them as `window_radii` with
`radius_source`. GPUI test windows have no `AppKit` handle, so window tests
set `WorkspaceView::native_radii` themselves.

Each window's `NSWindow.appearance` follows the theme through
`native_appearance::FrameAppearance`, from the same `theme_is_dark` that
native menus use, so a light theme keeps a light frame under a dark system.
The setter runs on a foreground turn after the render that noticed the
change, since `AppKit` relays it to GPUI's window state at once.

`[theme] light` and `dark` pick the theme from the application's appearance
only, through `system_appearance::system_dark`; never read
`Window::appearance`, which the frame override changes. A light theme for
dark mode would otherwise light the frame, pick the light-mode theme, and
keep switching. A forced window appearance also hides system changes from
GPUI's per-window callback, so `native_system_appearance` observes
`NSApp.effectiveAppearance` by KVO and reads it with
`bestMatchFromAppearancesWithNames`: GPUI's `App::window_appearance` maps
the high-contrast appearances that Increase Contrast selects to light. On
Linux the desktop portal's changes reach every window's appearance
callback, Settings' included, which follows too, and the portal answers
after startup, so a dark desktop can start on the light theme for a
moment. `Desktop::system_mode` records the mode last followed; Settings
reads it rather than the platform, and `follow` redraws every window on a
change of mode even when both modes use one theme. Never call
`App::set_window_appearance` outside smokes: it pins `NSApp.appearance`.
`window_tests::system_appearance` and the presentation-query smoke, which
sets the smoke application's own appearance, cover the no-loop property.

GPUI reports each new size during a window edge drag but neither its end nor
a pointer resting mid-drag. `native_live_resize` observes the will-start and
did-end live-resize notifications for each `NSWindow` and only sends the
state over a channel; the window's task applies it, and `sync_tab_layout`
holds every pane's size indicator while it lasts, as it does for a sidebar
drag. A divider drag holds only the panes beside it. Linux has no such
state, so the indicator lingers after the last resize there.

The drag preview (`windows/drag_preview/macos.rs`) is a GPUI `PopUp`, which
GPUI opens as a `Titled | FullSizeContentView` nonactivating panel at the
popup level with `CanJoinAllSpaces | FullScreenAuxiliary`. It opens with
`focus: false`, `show: false`, a transparent background, no inactive frame
cap, and the power frame caps that `[window] power_frame_limits` selects.
After open, a spawned task sets the style mask to borderless plus
`NonactivatingPanel`, hides any standard buttons, and sets
`ignoresMouseEvents`, no native shadow (the view draws its own inside a
margin), `excludedFromWindowsMenu`, no hide on deactivate, and
`IgnoresCycle`. Frames change with `setFrame:display:` and show with
`orderFront:`, never `makeKeyAndOrderFront:`; both run in spawned tasks outside
any GPUI update, since `AppKit` reports frame and style changes to GPUI
synchronously, and each skips itself when a newer update is queued. Visibility
comes from `isVisible` read back after the call. The panel class answers
`canBecomeKeyWindow` with yes, so nothing may send it a key request.

Guard nil retained handles before invoking `objc` message macros, including in
retained-handle destructors. Adapter drop moves native resources, such as an
AppKit owner, into deferred cleanup and leaves nil placeholders behind. The Rust
message dispatch path dereferences its receiver before Objective-C receives it,
even though Objective-C permits nil.

## Quake windows

Quake native effects run after returning from GPUI's App/window update borrow;
AppKit frame, style, and visibility changes can synchronously reenter GPUI.
Keep a generation check before every effect, and wait for native Space exit
before restoring style or applying quake geometry. Quake fullscreen shares the
existing application presentation lease pool. Hide only the associated window,
never the whole application. GPUI needs the tracked hidden-window vendor
patch: `show: false` otherwise maps on X11. The X11-handle patch reports a
destroyed window as unavailable. Run the quake native smoke to verify both.

Openbox may place a remapped window after its unmapped geometry was configured.
Quake must observe mapping and reassert the final EWMH frame until it settles,
including `animation = "none"` and zero-duration transitions.

GPUI 0.2.2's X11 `drop_window` stopped the platform loop on the last native
window, bypassing Huterm's zero-window keepalive. Upstream moved that policy
into `QuitMode`, whose default still quits after the last Linux window; the
application sets `QuitMode::Explicit` so Huterm's close/quit coordinator owns
that lifetime. Pair zero-window global
summon coverage with ordinary final-window exit coverage when upgrading GPUI.

Quake profile definitions and portable validation live in `huterm-config`;
keep desktop geometry and animation behavior in `huterm-gpui`. The global
keybinding schema restricts the shared command catalog to quake commands.
Extend shared schema fixtures and the desktop global compiler parity check
together; native key support and OS registration remain runtime checks.

Global shortcut registration is partial, never transactional: each refused
grab is a warning naming the key, a failed release is logged, the rest of the
configuration applies, and the next reconcile retries both. Only a compile
error, such as an unknown profile or a duplicate, fails a reload. A key that
starts an in-app binding the user wrote is such an error; one that starts
only in-app defaults is a `shadowed` warning in the report's conflicts, so a
new default never stops an existing configuration from loading. Keepalive
requires a dispatchable binding whose native grab is still owned. A grab whose
release failed stays tracked for cleanup but must not keep a zero-window
application alive by itself.

Restore the retained GPUI NSView as AppKit firstResponder after quake style
changes and activation. setStyleMask can replace it while GPUI focus remains
true: raw Return still reaches the shell, but printable text is lost. Release
the retained view with the window in deferred native cleanup.

AppKit returns no NSScreen for a fully offscreen window during quake slides.
GPUI display-link and maximization getters must handle nil; screen and occlusion
callbacks restart the display link when the window returns.

Every macOS window paces its frames with `CVDisplayLink`. GPUI 0.3.0 uses the
view's `CADisplayLink` on macOS 14+, and the `cv-display-link` patch replaces
that choice. With the view link on real hardware, the quake smoke's echo after
a canceled Quit timed out while `main` passed: a link that GPUI recreated as
the window became visible during a quake show or hide sometimes stayed
unpaused, with a frame pending, and never fired, so the window drew nothing.
Rebuilding the link again when the window changed screen did not prevent it,
and forcing `CVDisplayLink` passed. GPUI's earlier `CAMetalDisplayLink`
source failed in virtual machines instead: on Apple-virtualized macOS
(GitHub's macos-15 and macos-26 runners, kernel `RELEASE_ARM64_VMAPPLE`), it
stopped issuing updates after a short burst while unpaused, while a
`CVDisplayLink` on the same display kept ticking at about 60 Hz. Host runs, VM
runs, and CI therefore exercise the same frame source. GPUI's early draw after
a key press, `draw_after_input`, needs the view link and stays inactive.

GPUI's `CVDisplayLink` source ticks for as long as a window is visible: two
idle windows took about 123 wakeups per second against `main`'s 3.4. The patch
pauses on demand instead. A window leaves its display's link after
`IDLE_TICKS_BEFORE_LEAVING` (30) consecutive ticks without a present or a
frame request, and the next request rejoins the link and draws at once rather
than waiting a tick. Leaving after a single idle tick matched `main`'s idle
cost but put input frames about a frame behind: painted keystroke medians of
9-12 ms against `main`'s 4.6-8.1 ms, and a failed 8 ms `bench:scroll` wakeup
budget. With the grace period, keystrokes painted in 4.0-4.8 ms and echo in
5.6-5.7 ms, at `main`'s idle cost.

`bench:scroll` still failed its wakeup budget in 4 of 7 runs, because
`nextDrawable` blocked the main thread for over 2 ms about 200 times a run, up
to 12.9 ms: `CVDisplayLink` callbacks reach the main thread late enough that
presented drawables queue for vsync. The `gpui_platform_apple`
`no-display-sync` patch turns off the Metal layer's display sync, which cut
the blocks to one or two a run, and `bench:scroll` passed 7 of 7. Composited
windows still update at vsync; direct-to-display presentation, in native
fullscreen with an opaque background, may tear.

`CVDisplayLink` still stops while the window lacks the Visible occlusion bit.
The `macos-offscreen-screen` patch remains for the maximized check and backing
scale. The quake smoke's recreated window shows frame delivery indirectly:
only a delivered frame renews the snapshot allowance, so its echo after
`READY` and after a canceled Quit each need one.

Reassert macOS quake geometry during settling after changing presentation options.
AppKit can move the frame after its initial write. Keep X11 fullscreen geometry
under the window manager and retain the native-transition gate.

Refresh the selected display work area before and while settling quake geometry.
Fullscreen presentation hides the menu bar and dock, so cached visibleFrame can
become wrong when its lease is released. Update active targets without restarting
progress or renewing the transition deadline.

Carbon non-exclusive RegisterEventHotKey can succeed while delivering no events
because another application owns the shortcut. Keep the global-hotkey patch using
kEventHotKeyExclusive so startup/reload conflicts fail and cannot create a falsely
usable keepalive registration. The same patch maps `eventHotKeyExistsErr` to
`AlreadyRegistered`, which Huterm reports as "already in use by another
application".

Keep quake titlebar visibility separate from fullscreen tab policy: partial quake
windows are frameless but retain the configured tab bar. Resolve tab presentation
from actual quake fullscreen state, share layout synchronization with ordinary
windows, and suppress overlay reveal while the quake window is hidden.

Quake work-area refits must preserve focus; only explicit summons request it.
While initial activation has never been observed, SettleVisible may retry Show on
a bounded cadence within the original deadline. Once observed, later app switches
must never re-arm retries. Activation samples taken while a native fullscreen
transition is unresolved, or while the observed fullscreen state differs from
the target, are ignored: a still-active window must not cancel its Show as a
Space exit begins, and AppKit can revert an activation granted before the
Space switch ends. Hosted runners hit both after a fullscreen-to-windowed
reload. A failed return-focus attempt must not undo a successful
native hide.

AppKit clamps intermediate top-edge frames even for borderless windows. Quake
opts only its own native window into unconstrained frames, retaining that flag
while hidden and restoring default constraints on regular conversion and cleanup.

Read backing scale from NSWindow while offscreen: NSScreen can be nil, and a
synthetic 2x fallback can resize Metal's drawable at a different scale from GPUI
after an on-screen move. Keep retained half/quarter/half resize coverage tied to
native view and drawable dimensions, GPUI viewport/scale, and PTY rows/columns.

RandR can return monitors with no primary flag. Missing retained monitors and
regular-to-quake conversion must fall back to the first remaining monitor.

`quake::placement` owns which display a Quake window uses. A fallback chosen
after a disconnect only lasts until the next show from hidden, which resolves
the profile's `display` again; treating the fallback as the window's display
kept a reconnected primary from ever winning. A regular-presentation move pins
its display only while the display arrangement and selector are unchanged,
and any observed change drops the pin even if a reconnect restores it.
Refits skip regular presentation, so a `placement::Excursion` started on
entry observes display notifications there: it drops pins, and a return
after any display change pins nothing, because the system, not the user,
may have moved the window. Carry `regular_bounds` whenever the display's
frame changes, by its origin delta: they otherwise stay on the creation
display, and macOS re-anchors every display's coordinates when the primary
changes, so a no-op toggle round trip would pin a stale display.

For withdrawn X11 windows, merge ABOVE/STICKY into `_NET_WM_STATE` before mapping;
window managers ignore state client messages until they manage the window.

Quake auto-hide keys off application deactivation or key status moving to
another Huterm window, never key loss alone. Non-activating panels from other
processes, such as 1Password Quick Access, take key status while Huterm stays
active and `NSApp.keyWindow` is nil or still names the quake window. The macOS
witness `panel` command covers this in `smoke:macos-quake`; wait for
`focus_observations` to advance after the observed key change before closing
the panel, or the step can pass before the hide rule ever sampled the loss.

The `ordinary activate_window` smoke command moves key status to the sibling
Huterm window, which must still hide the quake. The external grab probe walks
`GRAB_CANDIDATES`, owns the first free chord as `chord=`, verifies and releases
a second as `free=` for Huterm's own registration case, or writes `failed` with
every candidate's error and quits. Nothing in that probe may panic inside
GPUI's launch callback, which cannot unwind and aborts with a crash dialog.

Unchanged visible quake summons only activate the window. Preserve fullscreen
leases and native state; re-enter the transition path for changed profile or
target geometry. Fullscreen geometry ignores work-area-only changes.

Quake presentation is driven by owned native observers and explicit deadlines.
Animations share the workspace frame callback. On macOS 14+, an offscreen or
unmapped animation uses a display link from its selected `NSScreen` until window
frames arrive; stalled clocks use refresh-derived pacing only while animating.
X11 uses one private cancellable event connection shared by Quake windows, with
RandR timing for the active animation fallback. A missing refresh rate uses a
reported 16 ms compatibility cadence.

AppKit has no dedicated notification for every external Dock work-area change.
Visible, non-fullscreen Quake profiles therefore resample the work area once a
second. Hidden profiles release that timer and resample on summon; display,
Space, and Huterm presentation-lease changes still wake them immediately.
An X11 observer connection failure is reported and enables a one-second safety
sample for its affected owners. Smoke inspection reports `work_area_fallback`,
`quake_timer`, `quake_clock`, and `quake_frame_demand`; the state publisher never
wakes production work.

## Title row and window decorations

`tabs.position = "titlebar"` resolves through
`tab_position::resolve_tab_position`: `top` in fullscreen, Quake windows, and
Linux windows without granted client-side decorations. Only drawing code
matches `Titlebar`. GPUI's `WindowControlArea` hit testing does nothing on
macOS or X11. Huterm owns macOS title-bar drags: windows set
`app_owns_titlebar_drag`, and `title_row_gestures` moves them through
`start_window_move` on the first drag motion and runs `titlebar_double_click`.
Otherwise the window server takes a press on a tab in the title strip as a
window drag, and AppKit and Huterm could both act on a double-click. GPUI
supplies both pieces upstream (zed#41839, zed#60620). AppKit's traffic-light
size varies (12 points under GPUI 0.2.2, 14 points now), so a merged row reads
the native close button once the window exists and centres the buttons in the
strip at AppKit's left inset through `set_traffic_light_position`; a fixed
offset drifts when the size changes. GPUI keeps repositioning them for that
window, including after regular-to-Quake conversion; it skips a borderless
window, which has no buttons, and Quake windows never request a position.
`smoke:macos-palette` asserts the centring from the `traffic_lights` state.

What follows the traffic lights in the strip starts `TRAFFIC_LIGHT_GAP`
past the zoom button, whose position differs between macOS releases: 69
points in on macOS 27 and about 60 on macOS 26. `sync_frame` measures the
buttons on every sample (`measured_traffic_lights`), and
`WindowFrame::traffic_light_inset` carries the result to the merged row,
the corner controls and their drop region, a docked sidebar's strip, and a
left column's top strip. Do not reintroduce
a fixed width there. Fullscreen moves the buttons out of the window, so it
keeps the windowed value; a window with nothing to measure, such as a
borderless Quake window or a test window, keeps its last value or the
`TRAFFIC_LIGHT_INSET` fallback. The titlebar smoke checks the gap beside a
hidden and a docked sidebar.

While the tab bar is hidden (`Presentation::Hidden`), the active tab's marks
from `WorkspaceView::tab_marks` come before the row's title, on the macOS
strip or an unmerged Linux client row, drawn by `tab_bar::mark_elements` as
in a tab. Add a new mark to that list, not to the row. Fullscreen and Quake
windows have no title row and Linux server decorations no Huterm row, so
they show no mark there, and native window titles never carry one. Window
tests read the row's marks from `drawn_title_marks`.

While the tab bar is hidden, the row's empty space accepts a pane from a split
tab to open a new tab. `title_row_layout` shares its bounds and control
exclusions between rendering and pane-drop hit testing.

The sidebar button and switchers beside it (`corner_host`, see the desktop
client guide's sidebar chrome) feed rendering, the tab strip's trailing
widths (`bar_trailing`, which `TabStrip::new` and the tear-off pill read),
`title_row_layout`'s corner exclusions and title padding, popover anchoring,
and smoke state (`sidebar_button`, `session_host`, `session_rect`). Bar
geometry asks as the bar-shown variant (`corner_host(chrome, true)`), as the
menu button's does, so an overlay bar's reveal never moves the slots. Beside
a left or right column under a title strip the right corner paints above
the occluding full-height bar at the window's top-right corner. Like the
menu button they occlude and stop presses, so the row's move and
double-click gestures never start on them.

A docked sidebar (`windows/workspace_chrome.rs`) never changes who owns the
title row: `window_frame`, the Linux frame inset, drawn buttons, and
decoration requests read the tab position resolved for the platform. It
holds its corner of the title row (`panel_corners`): the traffic lights or
leading window buttons and the sidebar button on the left, and the trailing
buttons, the menu button, the sidebar button, and a title-bar session
control on the right, drawn by `panel_corner_controls` over its top strip,
which keeps the row's move and double-click gestures. The title row then
spans only `ChromeLayout::area`, and `title_row_layout` drops the held
corner's exclusions. Without a title row the sidebar keeps a 32-point strip
of its own for the button. A hidden sidebar's button and switcher add their
width to the title row's corner exclusions (`corner_leading`,
`corner_trailing`).

The macOS Settings window hides AppKit's title bar the same way: a
transparent title bar with `app_owns_titlebar_drag`, the title still
"Settings" for accessibility and the Window menu, and the traffic lights
centred in the 52-point section header strip (`HEADER_HEIGHT`) over the
sidebar. Its header and the empty strip above the sidebar's search carry
the same move-on-first-motion and double-click gestures. Keep controls out
of that strip, since a press there never reaches them. A Settings dialog's
scrim starts below the strip, as a sheet leaves the title bar, because the
modal guard stops every press it covers and the window could not move while
a dialog is open. The `macos-settings` smoke step drags both with real HID
input, drags the header under a dialog, and presses the search below them.
On Linux it keeps server decorations and draws neither the strip nor the
gestures.

X11 moves also need `start_window_move`. GPUI grants
X11 client-side decorations only when, at client start, the window manager
lists `_GTK_FRAME_EXTENTS` in the root
`_NET_SUPPORTED` (Mutter and KWin do, Openbox does not); its compositor probe
accepts any EWMH window manager. It silently falls back to server decorations
otherwise, so read `window.window_decorations()` instead of trusting the
request; decoration changes arrive through the window appearance callback.
The client-frame smoke appends `_GTK_FRAME_EXTENTS` to Openbox's
`_NET_SUPPORTED` under `xcompmgr` to stand in for such a window manager.

The drawn window buttons follow XSettings `Gtk/DecorationLayout`, read on a
dedicated x11rb thread. GPUI is built without Wayland, so XWayland's XSettings
also covers Wayland sessions; do not add a GSettings or portal reader unless
that changes. Smoke state publishes the new layout order before the next paint
moves `window_buttons` rects, so poll for settled geometry. Each drawn button
is a `huterm_ui` `Button` that occludes and stops its press, so neither the
title row's move gesture nor the tab strip sees it. GPUI's test window always
reports server decorations and `sync_frame` resamples them on every frame, so
window tests set `WorkspaceView::decorations_override`, which also draws the
Linux row on macOS.

Start a title-row move on the first drag motion, not the press: the window
manager's move grab otherwise swallows the second click of a double-click.
Openbox also grabs the keyboard for a move and releases it only after it
handles the button release, which can come after the window reaches its new
position. Smokes probe with `XGrabKeyboard` until the grab is free before
typing; a key typed earlier is lost.

GPUI's X11 setters such as `set_title` and `set_client_inset` wait for a
checked reply, which reads pending events into x11rb's queue. calloop watches
only the socket, so an event queued this way, such as a new window's
MapNotify, can wait forever: GPUI never starts that window's refresh loop and
requests no further frame. GPUI drains those buffered events after each
foreground task (zed#62081); `bench:scroll` under twm and the composited
client-frame smoke both stall without it. Still seed cached platform values,
such as the window title, with what the window opened with, and call these
setters only when the value changes.
