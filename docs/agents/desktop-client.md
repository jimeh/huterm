# GPUI desktop client

Rules for `huterm-gpui` outside input handling and window presentation:
threading, the window model, frame scheduling, close and Quit, rendering, the
keymap and menus, overlays, and configuration. Input lives in
[desktop input](desktop-input.md); fullscreen, Quake, and the title row live in
[window presentation](window-presentation.md).

## Threading and the window model

Desktop structural commands serialize through the Mux mutex on background
workers. Never acquire it from rendering or input callbacks. Terminal clients
send directly to their own runtime, so sibling input and snapshots continue
while another workspace spawns or closes. TerminalView destruction only detaches;
window commands use assessed attachment close to detach or delete the final
view's session.

Global action callbacks run while the dispatching window is borrowed. Defer
Quit routing before updating a native window handle; a synchronous update of
the active window fails with `window not found` even though it remains open.
Reading any window handle, or the root view entity of the dispatching window,
from inside that window's action handler panics inside GPUI with `attempted
to read a window that is already on the stack`, and the panic aborts because
AppKit's selector callback cannot unwind. Cross-window and application reads
of window facts, such as quake profile rows, Quit dialog titles, and Quit
capture, go through the client window model in `Desktop::windows`, which
never touches the window stack. `views::broadcast` is only for updates that
reach every window; never read another window's view entity or
`AnyWindowHandle` for facts. The model owns each window's attachment,
workspace, active tab, and history. `WorkspaceView` keeps its tab entities
aligned with the model through `push_tab_view`, `apply_tab_view_order`, and
`drop_tab_views`.

A window also holds hidden views of every other workspace of its attached
session (`windows/hidden_workspaces.rs`, `WorkspaceView::hidden`). They have
no model entries; a hidden workspace's active tab, history, and pane focus
live in its `NavigationMemory`. `with_hidden` swaps one hidden workspace's
views into `tabs` and names it in `scope` while reconcile or an install
works on them, so the view operations apply to it; code that writes model
entries checks `tabs_shown` first, and code that must find any view the
window holds, such as the activity drain or a notification's Show Tab, uses
`all_tab_views`. Reconcile runs every hidden workspace through the same
rules as the shown one, drops the views of a workspace that left the
session, and first moves the view of a tab that moved between two held
workspaces (`adopt_moved_tabs`), so it keeps its viewer, then the view of a
pane that moved into a tab of another held workspace (`adopt_moved_panes`),
after putting its source tab's panes in projected order. Install
completions route each tab to the workspace the projection places it in.

Each `TabView` holds one `PaneView` per pane of its layout, with the
window's own focused pane and focus history, so two windows showing one tab
focus its panes independently. Reconcile installs views for tabs a window did
not spawn, such as a tab another window opened in a shared workspace, and for
panes another client split into a tab the window shows
(`windows/view_install.rs`). It drops pane views the projected layout no
longer holds, except while the window is busy or terminating, and moves focus
to the most recently focused remaining pane, else the first in traversal
order: tab views keep their panes in layout order. Losing the focused pane
reactivates the tab as losing the active tab does, so keyboard focus follows.
A finished install reconciles again, since reconcile skips a tab whose
install is in flight.

A pane that moves between two tabs a window shows keeps its view:
reconcile adopts the `PaneView`, with its viewer, scroll, and selection,
into the destination `TabView` before removal could drop it, building that
tab's view when the window had none. An emptied source tab view goes, and
the receiving tab takes over as active when the source was. An adopted view
keeps the visibility of the tab it left, so after any adoption the window
reselects its active tab without moving focus, even when the active tab and
pane did not change. Reconcile first sorts every tab's pane views into the
projected traversal order, because a swap or a move within a tab changes
order without changing membership, and a pane that adoption or removal
then takes away must hand focus to the first pane in the new order. A
pane's activity drain finds the pane by ID, so it needs no restart after a
move. A pane close follows its pane: `CloseTarget::Pane` resolves its tab
from the views each time it is requested, and an assessment refused with
`UnknownPane` or `UnknownTab` for a pane this window now shows in another
tab waits for the projection and assesses again there. When the pane left
the window instead, only that close ends, without a notice: an exit-close
returns to owed, and closes queued behind it still run.

Layout history (`windows/layout_history.rs`) lives in the window record, for
the workspace the window shows, so it dies with the window and needs no view
to prune it; a session or workspace switch moves it into the left workspace's
navigation memory (`NavigationMemory`, one entry per workspace, keyed by
session and workspace, pruned when the workspace closes or moves away).
Every rearrangement completion records through `record_layout_change`, which
keeps the commit's hierarchy sequence and ignores a completion older than the
newest entry. `reconcile` prunes every window's entries, those in navigation
memory included, against the projection after every non-empty batch, not
only in the windows `windows_to_visit` returns:
an entry can name tabs in workspaces its window does not show, and a
workspace moved to another session touches none of its tabs. A window that
loses an entry is notified, so an open palette or menu stops offering it.
Undo and redo take their entry off the history while the restore runs, so a
batch that arrives in between has nothing to prune. A restored pane that
comes back without a view keeps `restore_focus` until its install
finishes, then takes the focus. The runtime checks the restore again under
its lock, so a lagging projection costs a notice, never a wrong layout.

A session switch (`windows/session_switch.rs`) runs in four phases while
`WorkspaceView::switch` holds its phase and `busy` stays set from the guard
to the settle. The guard is `check_switch_available`: the full structural
guard plus a switch or restore in flight, a closing window, Quit, and
teardown; it cancels drags first, as `new_tab` does. One worker validates
the attachment and target under one Mux lock, resolves the workspace (the
remembered one if it still holds a tab, else the first that does, else a
shell tab in the first, creating one), and only then retargets; a failure
before the retarget closes only what it created. The completion waits for
the projection, `WindowModel::switch_session` files the left session's
`SessionMemory` (navigation and layout history) and hands back the
target's, and reconcile runs with `WindowReconcile::busy` false while the
phase is `Installing`, so removals and installs run, and with `note_emptied`
ignoring the edge its own removals cause: a push clears the mark in the
common case, but a switch whose every install fails would otherwise take
an emptied close. `apply_reopen` applies the memory once installs are idle
and calls `settle_switch`, which clears `busy`, owes the emptied close of a
window left with nothing to show (the target closed after the commit), and
resumes queued closes. A worker failure with an invalid attachment
(`SourceGone`) takes the session-gone path once the phase clears. Every
switch holds one of `pending_spawns` (`hold_switch_spawn`, at most one per
window in `Desktop::switch_spawns`) until `end_switch`, so Quit from any
window waits until `apply_reopen` published the target's navigation; the
window's removal releases it too. A Close Session of the window's own
session takes that hold as its commit starts (`commit_follow` through
`hold_for_close_commit`, recorded in `WorkspaceView::close_hold`), because
a Quit could otherwise commit after the follow-up attached and before its
navigation applied. The follow-up's install takes the hold over; every
other end of the commit (a failed commit, no follow-up, a moved
generation, teardown, a stale commit that assesses again) releases it
through `release_close_hold`, which is idempotent. The check and any
confirmation hold nothing: a Quit cancels them instead (see Close and
Quit). A switch also counts in
`Checkpoints::switching`, which defers captures and moves
`DesktopRuntime::transfers`. Tier 2 tests hold `Stage::Switch` before the
lock (a failure there fails the shell the switch would spawn) and
`Stage::Switched` after the commit. A tab whose shell exits while no window
holds a view of it, shown or hidden, records no exit-close, since only a
view's exit transition does, and a view installed later keeps the exited
tab.

A workspace switch (`windows/workspace_switch.rs`) is the guard, which still
cancels drags, and then `show_workspace` in the same update: it marks the left
workspace's bells seen, files its memory (`switch_to`), swaps the views
(`swap_shown`), gives the model the target's entries, active tab, history, and
pane focus, and selects the active tab. It holds no spawn and defers no
checkpoint, because the model is consistent when the update ends. Tabs whose
views are still installing, as right after the window attached, join as they
arrive; the window model keeps their remembered navigation in
`WindowRecord::pending` until then, which a departure files and a capture saves.
A `LeaveWorkspace` or own-workspace close follows the same way
(`follow_left_workspace`) and releases the commit's hold only after the window
names its new workspace, so a deferred checkpoint or Quit never saves the
workspace that went. New Workspace keeps the worker, which runs
`Mux::create_workspace_with_tab` under one lock so a failed shell leaves no
workspace, and the install and settle; its install keeps the left workspace's
views hidden. `install_session` takes `recovers`: a session switch and a
follow-up that chose its target for its tabs pass true, a workspace the user
selected false. Both `settle_switch` and `show_workspace` owe the emptied close
only when the session or workspace went (`shown_workspace_gone`), or when a
recovering target holds no tab any more; a selected empty workspace stays and
draws the empty state (`windows/empty_state.rs`), whose buttons take the `Panel`
key context and reach `run_empty_state_command` before the transparency panel.

What a window draws for a tab comes from `shown_layout` and `shown_zoom`. The
layout is the projection's, with the window's divider drag and the resizes it
committed but the projection does not hold yet applied. The zoom is the tab
view's own under `[panes] zoom = "view"` and the tab's runtime zoom under
`"shared"`. `sync_zoom`, run from the view's self-observer, applies a zoom
change once: the zoomed pane takes the tab's focus and the other panes hide.
Batch reconcile notifies every window showing a tab whose layout or shared
zoom changed, since a resize elsewhere changes no structure but changes
every pane's requested grid. It skips a busy window, whose own
spawn holds `busy` until it pushes its view, a window without an attachment,
and teardown. A worker subscribes the viewers under one Mux lock, the
completion waits for the projection to reach the worker's sequence, and the
window then pushes only the tabs and panes it still shows no view of, without
activating them unless it has no active tab. A failed install excludes only
its own pane, which waits for a later batch that touches the workspace or for
the persistent notice's "Try Again"; other panes of its tab still install, and
reconcile withdraws the notice once no failed pane stays projected here
without a view. A window that gains an attachment runs
its own full reconcile: the batch that carries its `AttachmentCreated` can
apply before the window records the attachment, and batch reconcile skips a
window without one. A view
installed after its pane exited shows the exit from status but announces
nothing: only the exit transition raises a notice or records an exit-close.

Resize commands, divider releases, and the layout commands (`arrange_panes`,
the cycle, `balance_panes`) share one ordered layout commit queue per window
(`windows/pane_layouts.rs`), so a balance pressed after a resize lands after
it. A layout command fits its arrangement first, in this view's content
bounds unzoomed, with `pane_geometry::fit`, whose oracle is the same
`pane_grids` and `fits_minimum` a split preflight uses; the runtime knows
weights, not pixels. A fitted arrangement equal to `committed_layout` commits
nothing, unzooms nothing, and records nothing. Otherwise the view clears only
its own zoom, as a move does, and never sends `set_pane_zoom`: the runtime
clears a shared zoom inside the arrangement's own event, so undo keeps it.
Arrangements never set `busy`, which would drop keystrokes and make reconcile
defer membership changes an arrangement does not make. A per-window count of
arrangements in flight instead makes `check_available` refuse, as `busy`
does and refuses divider presses and pane drags, and leaves terminal input
and reconcile alone. Binding paths that skip `check_available` check the
count themselves: a layout, undo, resize, pane focus, or zoom key, or a
title bar zoom, pressed while one is in flight does nothing, quietly, so a
held key raises no notices. A commit the runtime refuses or finds empty
gives the view back the zoom it cleared, unless focus or the zoom moved
meanwhile. The real grids decide `fit`: an ideal arrangement that passes
is kept, and minimum extents are exact rather than whole physical pixels,
because a fractional scale leaves dividers off the pixel grid. Each
completion waits for the projection to reach its commit's sequence before
recording through `record_layout_change`, which ignores a
completion older than the window's newest entry, because a drop from a drag
that started earlier can complete first. Tier 2 tests order other work
against `worker_hooks::Stage::Layout`, before each queue job's runtime call,
and `Stage::LayoutCommitted`, after it.

A view whose viewer reports revocation while its tab stays in the window's
workspace is replaced in place by the same worker and sequence wait. The tab's
activity drain runs `reconcile_own` on seeing it, because a revocation emits
no hierarchy event, and replacements share `PendingInstalls` with installs.
The new viewer starts unfocused with the view's requested geometry and
presentation. Registering it focused would make it the newest focus gain under
the `latest` policy and take control even if its window blurred meanwhile.
Swapping it in discards queued input and mouse ownership, re-sends geometry
and presentation that changed since the replacement started, sends the focus
the view last reported (`reported_focus`) through the input queue, since GPUI
raises no focus event for a view that stays focused, restarts
`ScrollController`, ignores replies to the old viewer by `viewer_epoch` (a
late `Revoked` would otherwise latch the scroll failure), and replaces the
tab's activity task, which waits on the old viewer's wake. A view that a
poll showed running (`seen_running`) treats an exit it first sees from status
as the exit transition, so a shell that exits while the replacement is in
flight still closes or announces. A revoked viewer's `poll` still reports the
exit until its slot is finalized. A failed replacement removes the view.

## Activity tasks and frame scheduling

Each TerminalView holds one `TerminalViewer`, its own registration with the
terminal (see [the terminal viewers plan](../plans/terminal-viewers.md); the
runtime's rules are in [the core guide](core-runtime.md#terminal-viewers)).
Each tab owns one cancellable activity task that waits on that viewer's wake
and polls it through its WorkspaceView; the presentation pump must not also
poll. Budget exhaustion schedules a continuation without waiting for another
producer wake. The desktop shows no notice for `Revoked`. Focus changes travel
in the view's InputQueue as ordered entries, exempt from its limits and from
exit closure; geometry stays latest-wins in `pending_resize`. Only visible terminal
views request snapshots. All request paths pass the shared admission gate; one
weak callback per window replenishes per-view frame allowances. It does not
request idle redraws. Keep in-flight scroll and dirtiness separate from frame
allowance, including on config reload and snapshot completion. GPUI throttles
next-frame callbacks in unfocused windows to `inactive_frame_interval`, 30 fps
by default; desktop windows set it to `None`. With the throttle, Linux
`bench:scroll` p95 input-to-paint latency rose from about 6.5 ms to 35 ms.
The frame limits also defer dirty and input-driven redraws (zed#66237). That
change adds `low_power_frame_interval` (about 30 fps in macOS Low Power Mode or
the Linux `power-saver` profile) and makes the about 60 fps cap under serious
or critical thermal pressure, macOS only, configurable as
`thermal_frame_interval`; earlier GPUI hardcoded it for forced renders and
next-frame callbacks, so turning the setting off also removes a cap older
builds had. `frame_limits::window_options` sets all three for terminal
windows and the macOS drag preview (`drag_preview::window_options`) and keeps
or clears the power pair from `[window] power_frame_limits`. GPUI reads the
intervals once, when it creates the window, so the setting applies to new
windows; the preview reads the drag source window's value each time it opens
for a drag. The Settings window and fixture windows keep GPUI's defaults.

Animations share that window callback and one earliest-deadline timer. Report
frame work and deadline work separately from presentation changes: a static hold
can require a future wake without a redraw. Entity notifications arm animations;
render-time layout changes must also rearm them, including resizes within one
grid cell. Release removes their weak registrations. Keep runtime retries and
lifecycle progress independent of display frames. Each terminal owns a bounded
pending-work wake and cancellable task; signal queued input even when admission
returns no presentation change. Retry timers run only while work remains.

Workspace notifications reconcile close and palette state. Config and bounds
changes mark terminal geometry pending and synchronize it without waiting for a
frame, including hidden-tab font and padding changes. Pointer-only updates must
not scan every tab for geometry. Reuse an armed earlier deadline when a hold
extends; do not allocate a timer per interaction. Interaction
endings must renew holds explicitly because settled drags and hovers have no ticks.
Do not suppress invalidation by comparing content generations: presentation
updates invalidate without advancing the content generation. Keep ChromeLayout
as the shared source of terminal bounds for painting, mouse input, scrollbars,
and PTY resizing. `WorkspaceView::terminal_geometry` derives each view's
`TerminalGeometry`, its bounds and scrollbar track margins, from it, and every
site that changes chrome pushes that value into the views; `TerminalView`
never computes chrome itself, and a view no workspace hosts fills its window.
Pushing does not resize: views resize where they did before. A shown view
resizes on render. Hidden views resize through the layout sync, when the
layout is pending, the scale or cell size changed, the geometry differs, or
the tab bar appeared or hid; through the fullscreen sync; and otherwise on
activation. A hidden workspace's views are outside those syncs: they keep
their geometry until the switch that shows them marks the layout pending,
so a window resize costs no more with more workspaces, while a
configuration reload still reaches them. Inside those bounds, `TerminalLayout`
computes the requested grid, which the view reports and the PTY follows while
the view controls; `requested_grid` is never what the view draws.
`GridGeometry` maps between window positions and the displayed grid, the
snapshot's `size`.

## Close and Quit

GPUI close callbacks must return false while asynchronous checks and cleanup run.
Carry close intent across pending operations, and defer application quit until
all pending spawns have published or failed. Foreground checks belong to the PTY
owner, and confirmation must move focus away from terminal action handlers.

Keep a synchronous `on_app_quit` cleanup callback for native termination. AppKit
exits without returning from `Application::run`, and GPUI grants quit futures
only 100 ms. This terminal-only hook is the exception to asynchronous desktop
cleanup: set the shared termination gate before locking Mux, reject queued spawns
after they acquire that lock, and drain existing runtimes before returning.

Quit captures every session plus window navigation and geometry before cleanup;
only the first capture writes, through repeated shutdown (see
[Session restore](#session-restore)). The native AppKit bridge
adds only applicationShouldTerminate: to GPUI's existing delegate and vetoes
until assessment, consent, and cleanup finish. Keep unsafe Objective-C calls in
native_quit.rs and native_updater.rs; run mise run smoke:macos-quit on macOS for
real terminate, cancel, retry, and allow coverage. An on_app_quit callback alone
cannot cancel Dock Quit.

Allow no-PTY Quit confirmation hosts while quitting, including when a queued
Application request outlives the final Window close. Only new shell windows
remain blocked. Use commit_close_with for capture and termination-gate changes:
validate once before side effects, then capture before teardown. A second
freshness check after capture can strand a half-accepted Quit.

`Desktop::exit_closes` owns exit-closes, one record per pane, and the window
close pipeline is the only actor that assesses and commits them. The first view
to report a pane's exit transition records it, owed under that window's
`close_on_exit` and settled otherwise, so a reload changes only future exits. An
idle window that holds a view of an owed pane, shown or in a hidden workspace,
takes it in `next_request` as a `CloseTarget::Pane`, after queued user closes,
and starts its assessment at once; any window holding the pane may take it, and
a window holds one at a time. Only the exit-close a window took reaches a hidden
pane (`pane_close_tab`): a user's close of a pane that moved into a hidden
workspace ends quietly. A committed close in a hidden workspace
(`finish_hidden_close`) touches no emptied edge; when it emptied the workspace,
`Mux::close_emptied_workspace` closes it under the lock unless it is pinned,
holds a tab again, or is its session's last. Core closes a tab with its last
pane. Keep automatic exit requests separate from the merged manual close intent,
so canceling one prompt does not lose inactive siblings. A close that never
reached Mux for its pane (cancelled, merged into a wider target that left the
tab, or found gone on a stale retry) returns to owed and is offered to the other
windows through `cx.defer` and window handles, never by reading their entities
from inside an update. Once its commit starts, the commit's completion records
the result by pane in application context, so closing the window cannot let a
second window close the same pane. Removing a window returns a close it took but
had not started committing. A failed assessment or commit settles with one
notice and is not retried. Tier 2 tests hold and fail both stages through
`windows/worker_hooks.rs`, which compiles only for tests with `test-support`;
`Stage::Assessed` holds a returned assessment before the window sees it, and
`Desktop::close_failures` counts close failure notices, so a "no notice" claim
stays observable after the window is gone.
Exited tabs retain history and local selection/scrolling;
close their input queue and reset mouse ownership without emitting releases.

A window whose last tab view goes away takes an emptied close
(`CloseTarget::Emptied`, core `CloseRequest::EmptiedWindow`) on four edges:
reconcile removed its last view, its own tab close or exit-close removed its
last tab (`remove_closed_tabs`), or a batch that touched its workspace found
its attached session gone or the workspace no longer in that session, which
needs no removed view (a window on the empty state whose workspace another
window closed). Core answers, under its lock and scoped to the attachment's
session, `ViewNotEmpty`, then `CloseEffect::LeaveWorkspace` while the
session holds any other workspace, with tabs or empty, including when the
workspace left the session that keeps one, else `Detach` or `Session`, which
apply only to a session's only workspace: an emptied window never ends a
session that still holds another workspace. A pinned workspace refuses with
`PinnedWorkspace`, which `emptied_close_pinned` settles: the mark clears,
queued closes run, and the window shows the empty state, even on its
session's only workspace, so no Quit conversion can follow.
`LeaveWorkspace` stops no
terminal, closes the workspace only if it is still an empty member, and
keeps the attachment. The completion dispatches by the effect the
assessment committed (`closes_window`): only `Detach` and `Session` remove
the window; `LeaveWorkspace` follows on the same attachment
(`follow_left_workspace`) to the window's most recent remembered workspace,
else the first in session order with tabs, else the first, holding the
commit's switch hold until that install settles. Reconcile only marks the window
(`EmptiedClose::Owed`) and never removes it, so no assessment or commit
continuation runs after its window is gone. Core decides under its lock and
refuses with `ViewNotEmpty` while the workspace holds tabs, so a tab that is
still installing, or that another window just opened, is never terminated; a
check against the projection cannot tell an arriving tab from one moved to a
sibling workspace. A refused window stays marked (`Refused`) and asks again
only from a batch that touches its workspace or an install completion that
installed nothing, and only while it shows no view and the projection holds no
tab it would install; a pushed view clears the mark. The emptied close's
assessment carries the hierarchy sequence read under the Mux lock, and a
`ViewNotEmpty` waits for the projection to reach it before deciding: batches
that arrived while the window was busy only kept the mark owed, so an
unconditional `Refused` would strand a window whose last installing tab or
session went away after core refused. After the wait, a session gone ends
the close by the last-window rule below, a window with nothing to install asks
again, and otherwise it is refused. `UnknownAttachment` removes the window
without a notice, for a `CloseTarget::Window` close as well as an emptied one
(an emptied one only after the rule below): the session closed elsewhere and
nothing is left to close. A gone session's emptied close
(`UnknownAttachment` or a refusal whose session went) applies the
last-window rule first (`close_gone_emptied`): no assessment can turn it into
Quit at its commit, so without it a Linux last window removed itself and
stranded unviewed sessions. Any other emptied assessment failure
raises one notice and clears the mark without cancelling queued closes, which
run next.

A window removed with a queued Quit (`quit_after`) continues through the
internal `request_quit`, deferred outside the window update. Dispatching the
`quit` command instead is refused by `app_command_availability` while
`quitting` is set, which abandons the Quit with `quitting` stuck.
`quit_host` picks the host, the active window and then the first open one,
skipping a removed window the platform still names as active and every
window marked `closing`: on macOS a closing window's removal is already
scheduled and would drop the Quit with it. A refused emptied close whose
sequence wait is cancelled by teardown decides nothing.

GPUI handles a native window close (zed#66181) on a
spawned foreground task, which removes the window only if the app has not
already, so a natively destroyed window stays in `cx.windows()` until that
task runs. Terminal window closes are app-driven: the close callback returns
false and the pipeline removes the window, so the deferred task finds it gone.
A clean Settings window close returns true and takes the deferred path, which
is harmless because exit decisions run from `on_window_closed`, after GPUI
removes the window. The
quake smoke covers a final-window close followed by zero-window keepalive and
recreation, and by application exit without global registrations.

`CloseTarget::Workspace` closes one workspace through
`CloseRequest::Workspace`, which core refuses with `LastWorkspace` for a
session's only one. It merges with no other target. An own-workspace close
takes the hold at its commit (`commit_follow`) and, once core removed the
workspace, even with a teardown failure, follows directly as a
`LeaveWorkspace` does (`finish_workspace_close`); a stale commit releases the
hold and assesses again. Other windows on the workspace take the emptied
path. Quit cancels and refuses an own-workspace close as it does an
own-session one (`closes_own`).

`CloseTarget::Session` closes a whole session through `CloseRequest::Session`,
with consent as for any close; its dialog lists titles from every open
window. It merges with no other target. When it closes the window's own
session, the commit's worker attaches the window to its most recently left
session that still exists right after the commit. `next_sessions` lists
the candidates in order, its navigation memory first, then the sessions
no other window or stash holds, most recently viewed first. The worker
(`DesktopRuntime::follow_up`) takes, under one lock, the first it can
show: it passes over one that closed since the window chose it, and one
that cannot be attached or needs a shell that fails. When a live candidate
failed and none is left it attaches to a fresh session (`attach_fresh`,
`Fresh::AfterFailure`); with no candidate at all nothing follows and the
window closes by the last-window rule. The worker follows when the commit
succeeded or `CloseFollow::closing` is gone under the lock, since
`Mux::close_session` removes the session before a terminal teardown error.
A shell command that cannot be built (`CloseFollow::shell`) fails only the
attempts that need a shell (`SwitchError::Shell`). A cancelled emptied
Quit's `show_left_session` uses `Fresh::Always`, so its window always shows
something it can attach. `FollowUp::skipped` names the first live candidate
that failed when the fresh session replaced it, for the "Cannot show
session" notice. The completion installs the result as a switch does
(`install_session` with the new attachment). When the fresh session fails
too, the window also closes by the last-window rule
(`close_by_last_window_rule`), and so does a `show_left_session` that could
show nothing: on Linux the last window runs Quit through `request_quit`
when it would strand unviewed sessions (`window_close_target`), clears
the emptied close its gone session owed, and records itself in
`emptied_quit`, so a cancelled Quit tries `show_left_session` again. Left
owed, that close was requested before the deferred Quit ran, failed with
`UnknownAttachment`, and removed the window and its notice. Else the window
goes, removed when its session closed and through
its emptied close while still attached, and its notice waits in the
failure latch for the next window. A completion whose close generation
moved detaches the follow-up attachment it no longer takes. Tier 2 tests
hold the follow-up at `Stage::CloseFollow` and fail its attempts there
with `fail_times`, one per candidate attach and one for the fresh shell.
Other windows on the closed session take the session-gone path, and
`reconcile` drops Quake stashes and navigation memory of closed sessions. A
stash whose workspace went moves to another of its session
(`Reopen::follow_workspace`), in reconcile and again at its summon.

Every Quit runs through `request_quit`, from outside any window update. It
first cancels, in every window, each own-session Close Session that has not
started committing (`cancel_own_session_close`): an assessing check (its
generation moves and `busy` clears), a showing confirmation (dismissed), and
one queued behind other work (dropped). Only then does it evaluate
`quit_now` against `pending_spawns`, so a Quit waits only for switches, New
Window spawns, and own-session closes that are committing. While a Quit is
requested or runs (`quit_underway`), an own-session Close Session is refused
as a command, dropped by `admit_close` if it still reaches `request_close`,
and aborted at `finish_close` (`refuse_own_session_close`), as a switch is
refused. An own-session close's commit holds `pending_spawns` and defers
checkpoints (`hold_for_close_commit`) until its follow-up settles, since
the window names the closed session until the follow-up installs. Close
Window, from the command, the window manager, or the drawn Close button,
resolves through `close_window` and `window_close_target`: on Linux, the
last open window with no Quake shortcut quits instead while a session no
window shows remains, so restore keeps it, unless a Quit is already
requested, queued, or running (`last_window_strands`), since that Quit
covers every session. `finish_close` applies the rule again as a Window close
begins committing (`close_becomes_quit`), and a window whose Window close, or
emptied close that removes it, is committing
(`WindowRecord::close_committing`, set by `note_close_commit` only for
effects that remove the window) counts as gone: closes requested in two
windows each saw the other open, and a close queued behind a switch can
become the last while it waits. A window that only leaves a workspace still
counts as open. An emptied close is always assessed first; it turns into Quit
by the same rule (`emptied_close_target`) only for a `Detach` or `Session`
assessment, and only after its commit worker found the ticket still fresh
under the Mux lock (`Mux::validate_close_scope`, the `quit_check` of
`session_switch::commit_close`), which then commits nothing. A stale ticket
assesses again, so a sibling workspace that appeared turns it into
`LeaveWorkspace`. `LeaveWorkspace` never becomes Quit, and commits even while
a Quit asks: a Quit confirmed while such a hold is held
(`quit_waits_for_holds`) waits for it as one requested then would and asks
again once it settles. Both conversions defer `request_quit` rather than
run an `Application` close in place, so they cancel uncommitted closes and
wait for a pending New Window spawn. The emptied conversion records its
window in `Desktop::emptied_quit`; when that Quit is cancelled,
`show_left_session` attaches the window afresh to the session viewed most
recently that no window shows (`left_sessions`, the one place that
choice lives), detaches its old attachment, and installs it as a switch
does, through the same `follow_up` worker and its fresh-session fallback.
macOS keeps running, and `on_reopen` calls
`session_switch::reopen_window`, which opens a window on the most recently
viewed session no window or stash holds (`WindowModel::unviewed_sessions`,
whose viewed order survives window removal), else a fresh one; a session
window that fails to open falls back to a fresh one too.
`open_session_in_new_window` uses the same worker, `attach_existing`, and a
window that fails to open detaches only its own attachment.

Automatic closes, exit-closes and emptied closes, start only from
`next_request`: after queued user closes, while the pipeline is idle (not busy
and no confirmation showing), and never in a closing window or during
teardown. A Window or Application close absorbs a pending emptied close. A
window that shows, assesses, or commits a Quit therefore stays open when its
session closes underneath it: the Quit's commit goes stale and assesses again,
and a cancelled Quit clears `quitting` before the window takes its emptied
close. A tab confirmation whose tabs all left the window is dismissed, since
its commit could only go stale. `CloseState::dismiss_confirmation` clears only
the confirmation, its assessment, and `current`, and moves the generation;
queued closes, such as a second tab's close, stay queued. User Cancel and
Escape still cancel everything through `cancel_close`.

The close dialog's Confirm listener captures the target and
`CloseState::generation` at render, and `confirm_confirmation` acts only while
`can_confirm` still sees that confirmation at that generation. Every cancel
and every new check moves the generation. GPUI dispatches a click against the
last drawn frame, so without the guard a click drawn before Cancel finds no
assessment, and `finish_close` assesses again and commits without a prompt once
the jobs end. Cancel and Escape check `can_cancel_confirmation`, and the
keyboard confirm reads the current confirmation. A tier 2 test produces the
stale click by cancelling and calling `Window::dispatch_event` in one update,
before the end-of-update draw drops the dialog.

### Session restore

`windows/persistence.rs` owns every write of the scope's saved state. It
lives on `DesktopRuntime`, because the Quit write runs inside
`commit_close_with`'s callback on a worker, and has one state: `Off`,
`Bootstrapping`, `Running`, or `Final`. Checkpoints, removals, and marker
clears go to one writer thread in the order they were queued; each write
takes the slot lock and checks the state under it, so a queued checkpoint
that loses to Final or Off writes nothing. Each checkpoint carries the
sequence `begin_capture` handed out when its capture started, and the
writer drops one older than the last it wrote: the layout comes from the
UI thread and the runtime from a worker, so two captures can finish out of
order. `finish` (through `DesktopRuntime::capture`) moves to `Final` first,
waits until the writer handled every job queued before it, so a removal or
the marker clear `settle` queued lands first, and writes on the caller's
thread; from `Bootstrapping` it removes only the `restore-attempt` marker.
Every exit path reaches it: the Quit dialog's commit, `on_app_quit`, the
post-loop `terminate()`, and `maybe_exit` after the last window closed,
which writes the empty set itself before `approved_quit`, since no
checkpoint may be due. An unchanged capture is not written again. Setting
`restore_sessions` off queues a removal; on starts `Running` and captures
at once. During a restore the setting is only recorded, and `settle`
applies it: off settles into `Off` and removes the files, on into
`Running`; only settling leaves `Bootstrapping`. A failed restore calls
`suspend`, which blocks saving for the run like an unusable store, so a
reload cannot turn it back on and the files and marker survive for the
next launch to set aside. Tests use `persistence::Recorder`,
`Persistence::pause`, and `Checkpoints::delay`; the harness defaults to an
hour, so only the path under test writes.

`windows/checkpoints.rs` debounces captures: a committed hierarchy batch,
a window-model revision (`WindowModel::revision`, moved only by saved
facts, watched through `observe_global::<Desktop>`), and a terminal
directory change restart one timer on the executor clock. Nothing is armed
while nothing changed. A capture due while `cross.reserved` holds a window
waits until the transfer settles, and one due while a window switches
sessions (`Checkpoints::switching`) until the switch settles. The layout
comes from the window model on the UI thread and the runtime capture from
a worker's Mux lock. A reservation moves `DesktopRuntime::transfers`, and a
capture that sees it moved after its runtime read may hold a transfer half
done: it is dropped and taken again, after that transfer settles if it is
still reserved. Views
publish each tab's focused pane into `TabEntry::focused` from their
self-observer, writing only what changed.

`windows/restore.rs` reads saved state before `application.run`
(`prepare`) and, with something to restore, the launch callback starts the
bootstrap instead of opening a fresh window. `Desktop::restoring` gates
reopen, Quake summons (deferred, then replayed), and `maybe_exit` until it
settles. The worker runs on its own `huterm-restore` thread, spawns with
`SpawnedTerminals::spawn` outside the lock, checks the termination gate
between spawns and again under the lock, runs `Mux::restore`, attaches each
session, and subscribes the projection, which the UI installs through
`install_hierarchy`. Until `Mux::restore` takes them, the worker alone owns
the children it spawned, so it registers with `restore::Worker`; every
termination path sets the gate, then waits there without the Mux lock until
the worker stopped and joined them or handed them over:
`terminate_with_windows` (for `on_app_quit` and the post-loop
`terminate()`) before it locks, and a committed Quit after its commit
released the lock. Otherwise AppKit can exit while the worker still holds
live shells. Each restored window opens attached to its session
(`open_window_with_profile`'s `Reopen`) and applies its saved focus once
its installs are idle (`apply_reopen`); the bootstrap settles when every
window did or went away. The worker takes one attachment per saved window
and Quake stash of a session, so two windows on one session come back
independent. A session no saved window showed comes back unviewed, with
its attachment detached and its restore notices prefixed with its name in
the first window that opens. `finish` decides that after the open loop:
when no saved window opened, because the layout was lost or empty or every
window failed to open, each session gets a window, so a launch never ends
with none and never opens a fresh session over restored ones. `plan`
hands attachments out per window, activates the saved active
window by its index in the layout, scopes each window's `remembered`
navigation into the runtime (dropping sessions that did not come back and
filtering tabs and panes), and returns unused attachments to detach. A
restored window that fails to open detaches only its own attachment
(`close_unopened`) and closes its session only when no other restored
window or stash holds it. GPUI reports window bounds
relative to the window's display, and macOS reports each display from its
own origin, so the layout saves bounds with the display's UUID
(`restore::display_uuid`, kept current by `observe_window_display`).
`restore::place_restored` reopens a window on the display with that UUID,
clamped onto its visible area, else on the primary display. X11 reports the
nil UUID for every screen, so Linux X11 saves none and keeps placing saved
bounds across every display in its one coordinate space. Any pane that did
not start in its first directory candidate counts toward its window's
fallback notice.
A restored terminal's first viewer subscribes with `spawned: true`
(`Desktop::fresh_terminals`), so a shell that exited before its view still
honours `close_on_exit`. A Quake profile's session waits in `quake_stash` for
the first summon when a registered shortcut summons the profile. Its
`Reopen::stashed` keeps the saved window layout, which `capture_windows`
appends, so a Quit or crash before that summon stashes it again at the next
launch. A stash whose workspace closes or moves follows to another
(`Reopen::follow_workspace`), and its saved layout takes that workspace's
navigation and the remaining remembered list with it.
`capture_windows` leaves out departing windows: one that shows no tab,
owes an emptied close (`WindowRecord::emptied_close`) or became the Quit
under way (`Desktop::emptied_quit`), and whose session holds no other
workspace, unless its workspace is pinned, since core refuses that close.
A refused emptied close is not owed: the runtime kept the
window, which stays saved while its tabs install. Both runtime captures
keep a tabless session only when the layout's windows or stashes show it
(`shown_sessions`) or it holds a pinned workspace, so Quit and checkpoints
never save a session a close
already ended, while a window settled on an empty workspace keeps its
session.
A reload (`quake_windows::reconcile`, through
`restore::reconcile_stash`, before the windows drop the renames it read)
moves a stash to its profile's recorded new name and opens one whose
profile is gone, no longer summoned, or already served in a regular
window, as launch does for a missing profile. A stash whose session closed
goes at the next batch, and a summon that finds its stash's session gone
opens a fresh profile session. GPUI tests cannot register global shortcuts;
`quake_windows::Registry::summoned` stands in for them.
`smoke:macos-restore` and `smoke:linux-restore` quit and relaunch on one
`HUTERM_STATE_DIR`; `HUTERM_STATE_TIMING` prints the final write's
duration.

The Settings window (`windows/settings_window.rs`) has no session and no
`WindowModel` record; `Desktop::settings` holds its handle. Code that walks
`cx.windows()` must downcast to `WorkspaceView` and skip what is not one, and
Quit hosts only a window with a model record, or its confirmation would land
in Settings and Quit would do nothing. Committing Quit closes Settings.
The macOS drag preview is another such window, open only during a drag. Code
that indexes or counts windows must count terminal windows only, as
`cross_window::terminal_windows` does, and `cx.windows().is_empty()` guards
stay correct only because the preview never outlives its drag.

## Rendering

`TerminalView` alone fills the default background, including padding and the
first frame before a snapshot; where no view draws, the empty state fills its
area with the theme background at the window's background opacity, since a
translucent window's root paints none. Keep window and renderer underlays
out of the grid. Transparency and inactive-pane tints are paint state, never prepared-row
or glyph-cache inputs. Compare snapshot `default_background` in presentation
equality even when every row keeps its `Arc`; OSC 11 also colors padding.

GPUI's `ShapedLine` contains a large inline decoration buffer. Retained terminal
rendering should cache `Arc<LineLayout>` from `layout_line`, not `ShapedLine`,
and apply colors and decorations during paint. Every `assets::application().run`
callback registers `terminal_font::register_bundled_fonts` before any font
lookup or window creation. On Linux, check the family in `all_font_names`
after adding fonts: `add_fonts` can return success for rejected bytes. On
macOS, `add_fonts` reports invalid bytes; avoid the full CoreText family scan.
Embedded DejaVu Sans Mono is Linux's terminal and interface monospace default;
macOS keeps Menlo. Resolve `monospace` and missing families to that platform
default, record the reason, and name a fallback in warnings and Settings only
when it is available. Carry the resolved `TerminalFont`, including weight, through
metrics, shaping, and reloads.

Linux font queries for Settings use fontdb, never font-kit's SystemSource or
libfontconfig in-process, because the Linux package rejects a dynamic
Fontconfig or FreeType. GPUI cannot load the `monospace` alias directly and its
fallback stack drops weight. fontdb's parsed alias keeps only the last
fontconfig alias, so Huterm does not resolve it.

Derive the terminal's grid geometry once through `GridMetrics`. GPUI
reports raw font descent as negative on macOS and Linux, so normalize it to a
positive distance before calculating cell height, baseline, or decorations.
Round grid dimensions in physical pixels using the window scale, then convert
back to logical points. Keep unrounded font measurements for scale changes;
rounding up to logical points makes Menlo 12's grid 14% too wide on Retina.

Built-in terminal graphics live in `renderer/builtin`, grouped by Unicode
range and pinned to the Ghostty reference recorded in
`third-party/terminal-graphics/README.md`. Match standalone scalars only; leave
combining sequences on the font path. Use physical-pixel cell geometry and
invalidate the geometry cache when metrics change. Round dimensions again after
converting logical points back to physical pixels: floating-point residue before
`floor` can move stroke centers by one pixel at fractional scales.
GPUI `paint_layer` controls
scene ordering, not clipping; use `with_content_mask` for diagonal overshoot.
Every primitive painted outside a layer costs a bounds-tree insertion, so paint
per-cell primitives inside grid-sized layers. Inside one layer GPUI draws all
quads, then paths, underlines, and sprites, so a quad that must cover glyphs,
such as the block cursor, needs a later layer or an unlayered paint after it.
Build built-in paths once per row origin and reuse them across paints. GPUI's
`Path` cannot be translated, so a row that paints at a new origin rebuilds them.

Nerd Font icons draw from the bundled Symbols Nerd Font through
`renderer/symbols`, not GPUI's fallback, which Linux lacks. Only standalone
Private Use Area scalars and the IEC power symbols qualify, after the built-in
check, and only when the cell's own face (variant included) has no glyph, so
patched families keep their icons. The choice runs on a layout-cache miss and
is cached with the layout. Each icon takes its Nerd Fonts patcher rule from
the generated `symbols/constraint/table.rs`, a port of Ghostty's constraints
credited in `third-party/nerd-font-constraints/`: measure its ink with
`skrifa`, constrain it against the terminal face's metrics and cap height,
and lay it out at the resulting size. The size and origin differ from the
grid's and travel in `GlyphContent::Symbol`, one layout per cell width. GPUI
scales glyphs only uniformly, so stretch rules size like fit. Never edit the
table by hand; run `mise run nerd-fonts:constraints`. The `patched_reference`
test checks every icon against patched "Nerd Font Mono" builds of three
families within 5% of a cell; treat a failure there as a placement bug, not a
tolerance to raise. Ask GPUI
for the family only after `symbols_available()`: `resolve_font` panics when a
family and GPUI's whole fallback stack are missing. GPUI loads the face only
through the `nerd-font-symbols` vendor patches, because both text systems skip
faces without an `m` glyph. Keep the family out of Settings' font lists and
terminal or interface resolution with `is_selectable_family`.

Run `mise run smoke:renderer` for production preparation/paint coverage and
inspect the held fixture when changing geometry. Keep its license notice in
the packaged resources independently of the Ghostty VT engine notice.

The sticky prompt (`desktop/command_status.rs`) is an element over the
pane's top rows whose prompt rows the terminal renderer paints
(`prepare_sticky`, `paint_sticky`). The canvas clips the grid's paint to the
rows below it, so a covered row never shows through a translucent pane.
Failure marks paint in the canvas before the grid and outside its content
mask, across the pane and its padding: ANSI cell backgrounds then cover the
tint and the selection paints over it. Marks come from the snapshot's blocks
and the status's command records matched by sequence; the two arrive
separately, so the view repaints when the records change even when no row
does, and a block without a record is unknown, never succeeded. A press on
the header stops propagation, so it starts no selection and reports nothing
to a mouse-tracking program, and sends `ScrollCommand::Prompt(-1)` rather
than an offset from the painted snapshot.

## Keymap, commands, and menus

GPUI normalizes shifted punctuation to its resulting symbol and clears Shift.
Bind reload as `cmd-<` / `ctrl-<`, not `cmd-shift-,` / `ctrl-shift-,`; test
the real `KeyBinding` matcher as well as terminal-input reservation.
Validate `when` with `KeyBindingContextPredicate::parse` before building a
`KeyBinding`; `KeyBinding::new` unwraps its predicate parse. Reserved
keystrokes derive from the compiled keymap and compare modifiers plus `key`,
never `key_char`, so `alt-r` stays reserved when macOS reports `®`. Multi-key
bindings reserve only their first stroke; GPUI owns pending sequences and matched
final strokes. Later strokes typed alone must reach terminal input. A conditional
single-key binding reserves nothing, or `ctrl-c` with `when = "selection"` would
swallow interrupts when the predicate is false. Per-scope
wrapper actions (`InvokeApp`, `InvokeWindow`, `InvokeTerminal`) route catalog
commands; anything that needs a window, such as about and open_settings, must
be Window scope because global action handlers receive only `App`. Runtime
rename commands fill omitted tab, pane, and workspace targets on the UI thread
and resolve the session under the Mux lock on the worker. A pane menu pick
gets the menu's pane only for a command whose `pane` argument is optional: a
required `pane` is a move's destination. Rebuild menus on reload so macOS
shortcut display follows user bindings. GPUI menus show the earliest binding
for an action and equal-depth dispatch ties go to the latest, so the compiled
keymap lists unconditional user bindings first and conditional ones last.
GPUI's `Not` predicate checks every ancestor context, so
`Terminal && !confirming` works across the Workspace and Terminal stack.
Pane layout contexts (`split`, `pane_zoomed`, `has_pane_*`) live in
TerminalView's own key context, because an identifier matches only the
innermost context. `sync_tab_layout` pushes them into every pane view as
`PanePlacement`, alongside geometry. `has_pane_*` must call
`TabView::neighbor`, the lookup `focus_pane_*` runs: a context that disagrees
with its command swallows the key without effect. Tier 2 tests read the
rendered contexts through `Window::context_stack`.

Text arguments accept a blank value: the core executor maps a blank rename name
to `None`, which clears the custom name. Only sessions also get a
`clear_session_name` command, for the session row menu; core runs it.
`close_session` is Runtime scope for its target but needs consent, so the
window runs it through its close pipeline and core's executor refuses it.
The palette prefills a rename's current custom name, selected, whenever the name
slot is untouched. Palette, text-field, and other UI keyboard operations are
`Focused`-scope catalog commands with a required context compiled into every
binding, never hardcoded GPUI component bindings: `palette_*` under `Palette`,
`text_*` under `TextField`. A user `when` joins the command's context with
`&&`, which matches on one node, so `text_*` with `when = "Palette"` matches
only where the two sit together: the palette's field line and the Licenses
content (`ui::input::context_with`); `resolve_entries` reports such a user
binding (`on_the_node`) among the keymap's non-fatal diagnostics, which
show as notices and in Settings. There `palette_confirm` and
`text_confirm`, and the other verb pairs, tie on depth. `WorkspaceView`
propagates the field verbs (`ui::input::FIELD_VERBS`) unhandled, and GPUI
then runs the next matching binding, the palette's, so the order of the two
never matters; a handler that consumed them would let a user's later verb
binding take Enter from the palette. `TextField` binds no Tab, so Tab
reaches the owner's focus command. `validate_supplied` guards
bindings, menus, and interactive requests; only executors run the full
`validate`, so a binding may omit prompted arguments and the palette collects
them. Keep the keybinding schema aligned: only unprompted `Always` arguments
are schema-required.

`app_command_availability` lists every Application command; a new one it
omits is refused as unknown from every shortcut and menu, while a test that
calls the handler directly still passes. Settings binds Space and the arrows
under `SettingsControl`, which only its controls and section rows carry: a
binding under `Settings` matched inside a focused text field too, because the
field's `TextField` context binds no Space, and ate the space. The roving
groups (the sidebar's sections, the theme cards, the modifier chips, and
the layout cycle's switches) give each item a `SettingsGroup` context nested
inside a `SettingsControl` wrapper around the group, or around each cycle
row, and the catalog puts `settings_next` and
`settings_previous` under `SettingsGroup`, where the arrows bind to them.
GPUI ranks a binding by the depth its predicate matches, then by later
index, so the group bindings win over any `SettingsControl` binding on the
same key whatever their order: a user arrow bound to a stepping command
leaves the groups alone, and the reverse. Both contexts on one node would
tie on depth, and the later user binding would win. The wrapper keeps the
`SettingsControl` commands (toggle, reset) reaching a group's items; wrap
only the group, since a text field under a `SettingsControl` ancestor would
lose Space to `settings_toggle`. `SettingsView::run` routes the moves to
`move_group`, which tries each group in turn, and routes `settings_increase`
and `settings_decrease` to the shortcut filter (`step_filter`) before
`step`, which finds only settings and would drop it; `step_setting` gives a
switch no steps. Page Up, Page Down,
Home, and End bind under `SettingsControl && control == slider`, which only
a slider's `SettingsControl control=slider` context matches, so the keys stay
unbound, not swallowed, on every other control. A number field's context is
`TextField` alone, so no `SettingsControl` binding reaches it; a
`SettingsControl` wrapper around it would still lose to `TextField`'s deeper
`pageup` and `pagedown`. `run_palette` pages a focused number field from
`text_page_up` and `text_page_down` instead, as it steps one from
`text_previous` and `text_next`.

A command whose arguments are all unprompted, such as `resize_pane_left` or
`close_tab`, has no palette slot. `SlotEditor::new` returns `None` for it, and
the palette runs it through `unprompted_invocation`; an editor always holds a
slot. Indexing the first slot of an empty editor once aborted the app from the
palette. The palette, menus, tab strip, pane geometry, pane drags and moves,
and the Licenses view deny `clippy::indexing_slicing` outside tests, because
user input picks positions there: look positions up with `get`, and keep an
`#[expect]` with its reason only where a constructor proves the bound. The
slot unit tests build every catalog command, so a new command of either shape
is covered.

GPUI's native menu matcher uses a fixed Workspace/Pane/Editor context. Menu
ordering fixtures need a predicate true there, such as `!confirming`; `Terminal`
never participates and cannot detect conditional bindings moving ahead of defaults.
A binding none of whose predicates is true there, such as `text_cut`'s,
still shows: the matcher falls back to the first binding.

GPUI enables a native menu item when any handler on the focus path takes the
item's action type, never by its arguments. The Edit menu's Cut is
`text_cut` (`InvokeFocused`), so `WorkspaceView` registers its
`InvokeFocused` handler only while the palette or Licenses is open, and
Settings registers its handler on each field's `TextField` element
(`SettingsView::text_field`), never on the root; otherwise Cut would stay
enabled over a terminal or a switch. The terminal's `copy`, `paste`, and
`select_all` compile to their own `InvokeEdit` action
(`commands::is_edit_command`), which `TerminalView` runs and every
`ui::input::context` element answers as the field's `text_copy`,
`text_paste`, and `text_select_all` through the owner's routing. A field
must never handle `InvokeTerminal`: that would enable every terminal menu
item, such as Clear Scrollback, over the field.

GPUI still passes literal `enter` and `tab` strings to NSMenuItem instead of
AppKit's Return and Tab characters. Normalize those two key equivalents after
`set_menus` at startup and reload; leave the configured GPUI keys unchanged.
AppKit derives both shortcut display and activation from `keyEquivalent`.
Keep the native menu smoke assertions for these characters when upgrading GPUI;
remove the workaround once upstream converts them correctly.

## Overlays, focus, and notices

Give confirmation dialogs an explicit viewport-clamped width before measuring
wrapped text. GPUI's w_full/max_w combination can measure a shorter height and
let buttons escape the panel; keep text and button containers nonshrinking.

Focus listeners (`on_focus`, `on_blur`) run inside a draw, where a
`cx.notify()` or `window.refresh()` is lost until the next input event. Work
whose result must show, such as validating a field on blur, goes through
`cx.defer_in`. Keys match only along the focus path of the drawn tree, so a
focus left on a control that went away leaves every binding dead. The
Settings window records each control it draws (`action_stop` marks it, and
a pane layout's template field marks its path) and moves focus to the window
when the focused control was not drawn, or when focus stays across a frame
outside the view's tree. A pane layout or cycle row that went away hands
focus to the same control of a neighbouring row instead (`layout_neighbour`,
from the rows the last two frames drew): a user layout's to the next row,
else New layout; a cycle row's to the next row, else the previous one. No
recovery runs while a dialog is open: a dialog opening over a control that
just went away takes focus on its first frame, after the recovery was
scheduled, and the recovery would take it back out of the dialog.

GPUI dispatches input against the last drawn frame. A press that lands before
the frame showing a dialog's scrim still reaches the covered terminal, whose
mouse-down listener must `prevent_default` to stop `track_focus` from focusing
it. The terminal's `on_focus` hand-back to the dialog cannot cover that case:
GPUI raises focus events by comparing drawn frames. When the dialog takes focus
and a stale press returns it to the terminal before the next draw, no event
fires and the terminal keeps focus. Keys that arrive before the terminal is in
a drawn frame are dropped: after focusing a window, input smokes repeat a probe
key until the fixture reads one, then send a release byte, instead of typing
immediately or sleeping.

Advance tab-overlay animation through the shared window frame clock;
call GPUI's `request_animation_frame` only while rendering. Despite its wording,
the GPUI method requires a current view and panics from a timer callback.
Terminal gestures retain move/release ownership beneath an overlay until the
deferred pointer reconciliation hides it; overlay hit bounds alone must never
discard that release.
Non-modal overlays over the terminal, such as toasts and the scroll pill, stop
presses but never releases: a drag that started in the terminal must still end
there, and the terminal ignores releases it does not own.

Overlays share the palette's grammar: every keyboard action is a catalog
command bound under a key context. The close dialog and the About panel use
`confirming`, menus `menu`, and focused toasts `notices`; each binding is
conditional, so it reserves no terminal key. The About panel's Licenses view
wraps its dialog content, the search field, list, and buttons, in the
`Palette` and `TextField` contexts, so `Input` editing and the list's keys
work from any of them without new commands; `WorkspaceView` sends
Focused-scope commands to it before the palette while it is open. That
wrapper is deeper than the dialog panel's `confirming`, so its Escape,
Enter, and Tab bindings win.
A repeated close shortcut while `confirming` must not confirm. Menus and
dialogs return focus to the terminal when they close; the menu button never
keeps it, or terminal bindings stop matching until the user clicks back in.

The Window Transparency panel (`windows/transparency_panel.rs`) has its own
modal `Popover` and guard, separate from the menus' one, mounted after the
window-level listeners as the menu's is; `close_menu` leaves it alone. Opening
a menu (`mount_menu`, `open_native_menu`), the palette, or a dialog
(`sync_dialog`) closes it first, and opening it closes an open menu. Its keys
are the `panel_*` Window-scope commands under the `Panel` context, with
`Panel control=slider` and `Panel control=button` on its controls, so Page
Up, Page Down, Home, End, and Reset bind on sliders alone and Enter and Space
on buttons; `run_command` routes them to the panel before its generic menu
dismissal. Settings' commands and contexts are not reused: `Settings` would
bring Settings entries into the palette. It closes on Escape, the command
again, an outside press (including one before its first frame), window
deactivation, and a window or application close, and each close focuses the
active terminal, which is the tab's focused pane once the pane focus was on
has closed. `overlay_holds_focus` counts it, and a reload keeps it open: its
rows are read at render. Each row records its content bounds through a
`canvas` probe as it paints, and `focus_panel_control`, which every keyboard
move and Reset's or Reset All's hand-back goes through, reveals the focused
control's whole row from them; a row's bounds do not depend on focus, so the
last paint's stand. The root's blur-mode opacity reaches what the root
draws in flow, so the palette and dialogs fade with it, while the deferred
popovers, menus, and tooltips stay solid.
Focus a toast gives up while a dialog shows goes back to the control the
dialog opened on (`restore_tab_focus`), since the terminal's hand-back
misses a change made between two frames.

GPUI's `on_hover` also fires when a layout change puts an element under a
resting pointer, so a menu that opens beneath the pointer would select the
row there. Menu rows select on `on_mouse_move`, which needs real motion, and
a select's menu opens on the value its control shows (`Menu::select_item`).
A GPUI test needs a second frame (`window.refresh()`) before hover settles.

Huterm's menu drills into a `listbox::Row::Submenu` in place: a click opens
it on release, and its rows carry their own element ids (`menu-subitem`), so
the release that opens it cannot complete a click on the row drawn where the
pointer rests. `Menu::content_height` measures the tallest level, so every
level fits in the window, and `Placement::holding` keeps the shown level on
the placed edge: an upward menu's bottom, a downward one's top. That edge is
on the anchor unless placement slid the menu to fit. Native menus cascade
instead, and tags number every entry depth-first, separators and submenu items
included; `NativeMenu::entries` and `id_at` read the same order, and
`appkit_menu`'s `check_built` checks it in `smoke:macos-menus`.

Each open menu carries a `MenuKind` and pointer anchor; derive button state
and pick targets from them, not from whether any menu is open. The popover
has one trigger probe, so only the open menu's trigger mounts it: the menu
button while any menu is open. A probe in the wrong trigger makes the guard
count a press on the open trigger as outside, so the toggle reopens the
menu. The session list is no menu: see [Sidebar chrome](#sidebar-chrome).
It reads the projection at every render, so the window is a title consumer
while it is open: `reconcile` notifies every window when names or
attachments change and open session lists on any structural batch (tab
counts). Its "exited" tags come from `Mux::exited_sessions`, read on a
worker each time it opens; a generation drops a superseded answer. A
native menu `subtitle` and alternate items stay supported in `appkit_menu`
for menus that need them; no menu builds them now, and `subtitle` shows
only when the item responds to `setSubtitle:`, which arrived in
macOS 14.4 while the floor is 14.0. A terminal
menu's kind names the terminal it opened over, and a pane menu's its pane,
because their picks act on whatever is focused: `menu_target_live` closes
either renderer's menu once focus leaves that target, such as when its pane
closes and a sibling takes focus, and drops a pick that arrives first. A
second open while a native menu is open or still waiting for its popup is
dropped quietly; the first menu opens. A terminal right-click's link rides
on the next snapshot request and opens the menu when it answers or after a
bounded wait. `MouseState::down` records a local press as
held, so sample `owns_pointer_gesture` before it; a right press during another
gesture must not open a menu. Emulator-side edits such as Clear Scrollback's
`CSI 3 J` reach the emulator only while the native stream is at ground.
`EscapeHint` ignores UTF-8 state and must not gate injected bytes. Ghostty's
full reset, like its RIS, resets the palette but keeps dynamic OSC color
overrides.

Clickable controls pair their hover style with an `.active` pressed style:
`Swatch::pressed`, `accent_pressed`, or `selection_pressed` in overlays.
Title-row and tab-bar buttons are `Button`s in `TabColors::control()`, which
carries the bar's control hover and pressed overlays. Pane title-bar buttons
are too; the zoom toggle reports `Button::toggled` and takes `control_hover` as
its fill while zoomed. `Swatch` is passed
by value and must stay under Clippy's 256-byte limit, so derive further shades
through methods rather than fields.

Every drawn shortcut goes through `key_hint::KeyHint`: macOS modifier
symbols, Linux modifier words, and Lucide icons for Return, Tab, Backspace,
and the arrows on both. Add icons through `scripts/ui-icons.ts`, never as
hand-drawn glyph boxes. `window.shortcut_hints` gates key caps on the scroll
pill, dialog buttons, and the About panel; the palette and menus always show
theirs. The tab position default differs by platform, so the schema describes
it instead of stating a default, and the config template leaves it commented.
Pin `position` in smoke fixtures whose geometry assumes one.

GPUI's wgpu shader draws zero-blur shadows, such as the focus ring, as sharp
shapes on Linux, as Metal does (zed#57685). Xvfb captures of GPUI windows are
black, so check Linux visuals in `vm:linux:dev`.

Palette ranking ties fall back to catalog order. A new command whose title
shares a prefix with an existing one, such as Copy Tab Directory beside Copy,
must come after it in the catalog, or the palette smoke's `copy` query selects
the new command.

Notices replace both status strings. Configuration and keymap diagnostics are
persistent notices keyed by source, and every reload replaces that source, so
a still-failing file raises them again after dismissal. `Desktop::config_report`
holds the active configuration's problems as data, from startup and each
reload, and both the persistent notices and the Settings notice derive from
it, so a window opened later reports what startup found. Command and terminal
failures expire on the window's single earliest-deadline timer; persistent
notices schedule nothing. Terminal failures reach the window through the tab's
activity drain, including hidden tabs. Mux stops a closed tab's runtimes
before the window drains the close, so a pane may meet `Stopped` while the
window still shows it; `TerminalView` raises no notice for `Stopped` after an
observed exit or a requested close. Root-shell exit is not a failure: only a
tab kept by `close_on_exit = false` announces it. Smoke state serializes the
stack as `w0.notices=<n>` and newest-first `w0.notice<i>=<severity>|<source>|<message>`.

A reported command failure with no live reporter, such as one from a global
hotkey, goes to the active window. `Desktop.latched` holds it only while no
window can show it, and the next window to open or become active takes it
rather than copying it. A failure left latched after a window showed it is
shown a second time, in the next window to open or become active.
`WorkspaceView::can_show_notices` decides which windows can show one: a
closing window and a hidden Quake window cannot, although the platform can
still name either as the active window. A new window takes the latched
failures as it opens, except a Quake window whose setup failed: it is removed
while still hidden. A Quake window whose shell fails to start after it opened
has already taken them, and they close with it. An existing window takes the
latched failures only while it is active and passes that check. Every window
does so when it becomes active. A Quake window also does so whenever its
visibility is synchronized, because a show that reverses a hide, or a
recovery from a failed transition, leaves it active with no activation to
follow. A successful configuration reload clears the failures still latched,
so a stale hotkey conflict does not outlive the configuration that caused it;
an unrelated failure waiting there is dropped with it.

### Program notifications and progress

`windows/terminal_notifications.rs` presents notifications a view's refresh
took (`RefreshResult::notifications`) and rechecks each with `is_current`
first. `presentation` decides by whether a Huterm window is active (each
window's `is_window_active`, the Settings window included, never
`cx.active_window()`, which is AppKit's main window), whether the terminal is
drawn where the notice would go, and
`native_notifications::availability`, which tests override through
`Notifier::availability`, since the test binary has no bundle. Show Tab is the
private `SHOW_PANE` notice action, handled before the catalog like
`RETRY_INSTALL`; `reveal_pane` runs from `cx.defer`, because it updates
windows, the notice's own included, and it summons a hidden Quake window,
switches to a hidden workspace that holds the pane, and clears a zoom that
hides the pane. A hidden workspace's views deliver notifications as a
hidden tab's do. Program notices use
`NoticeSource::Program`, one per tab, so failures never replace them.
System notification tags name the pane and a serial number, and their click
handler reveals the pane the same way. Linux bodies escape markup.
The attention mark is `BellPresentation::notified`, which the visual-bell
setting does not clear.

Progress draws as `TabStatus::Progress` and, with `progress_bar`, the pane's
bar. Indeterminate motion is a 125 ms step, not a frame animation: the
workspace render records `progress_motion` from indicators it draws (each
tab's focused pane and each shown pane; never a pane a zoom hides), its
animation schedule asks for the next step's deadline, and the tick notifies
the workspace and each shown pane whose bar moves.

## UI components

Generic components live in `crates/huterm-ui`, one file per component under
`src/components/`, each opening with its contract; primitives (tokens, focus,
accessibility, scrollbars) sit at the crate root. The plan is
[UI components](../plans/ui-components.md). The crate may depend only on GPUI
and `unicode-segmentation`, so it takes colors as `huterm_ui::tokens::Tokens`
and exposes methods rather than catalog commands. `desktop/overlay.rs`
re-exports `Tokens` as `Swatch` and builds it with `tokens(theme)` and
`overlay_colors(theme)`; the orphan rule rules out `from_theme` constructors on
the crate's types.

`[font] ui_family` and `ui_size` reach the chrome through
`huterm_ui::typography`, never through config reads in the crate.
`apply_typography` sets the `Typography` global (families and scale) at
startup and on every reload. Each window root calls `Typography::apply`, which
sets the window's rem size, at the top of `render`, before anything measures
text, and sets `font_family` on its root element. Write chrome text sizes, line
heights, and the heights of rows and controls that hold text as
`typography::ui(points)` rems. Keep spacing, radii, and icons in points. A rem
always scales, so a size that must stay fixed stays in points. At scale 1 the
rem is GPUI's default 16 points, so a `ui` size draws exactly at its design
size. Code that measures text or places rows outside layout, such as tab title
widths, `Menu::content_width` and `content_height`, and `OptionList` row
heights, converts with `window.rem_size()` and names `Typography::of(cx).family`.
At that point the root's inherited family is not on the text-style stack yet.
GPUI lays tooltips out outside the window tree, so `Tooltip` names the family
itself. A terminal view's root sets the terminal font, so chrome drawn inside
it, such as the scroll pill, link status, and size panel, names the interface
family too. Place a menu with the default minimum at `menu::min_width(window)`,
the width it draws at. Terminal-window bar heights and the terminal grid stay
in points.

`Tokens` corrects arbitrary themes toward WCAG's minimums, and the `contrast`
test in `desktop/overlay.rs` checks a table of the (text, fill) pairs Huterm
draws in every bundled theme; add a pair there when a new one appears.
`scripts/ui-components.test.ts` rejects raw `accent`, `warning`, `danger`,
`bg`, or `dim` used directly as a text color; a color chosen in a branch
still needs a reviewer. Draw
text on a solid fill with `on(fill)` or `on_accent()`, never `bg`, and shade
its hover and pressed fills with `shade`; draw secondary text on a selected
row with `muted_on(selection)`, colored text with `accent_text()` and its
siblings, and focus rings through `focus_ring()`. Draw key caps and tags on a
row or button, which hovers and presses, outlined with `cap_on` rather than
filled, so no chip fill stacks on those fills. `dim` is for disabled text
only; placeholders use `muted`.

`pub` items of a library are always live, so `#[expect(dead_code)]` cannot
mark a component that lands before its caller: the expectation is never met
and Clippy fails. A component's first consumer is its entry in
`desktop/gallery.rs` (`cargo run -p huterm-gpui --example
component_gallery`), and `scripts/ui-components.test.ts` fails when a
component file has none.

Draw a focus ring through `huterm_ui::focus::ring`, which applies the shadow
to the element, never GPUI's `.focus()`, `.in_focus()`, or `focus_visible`
styles, and mount `focus::tracker()` once in the window's root view.
`focus_visible` rechecks GPUI's input modality every frame, and any pointer
move switches it to mouse, so its ring vanished when the pointer was nudged
after Tab. The tracker remembers whether the last press was a key or a pointer
button (pointer motion is not a press) and decides a focus change by it; a
pointer press hides the ring, because pressing the already-focused control
does not change focus. Key listeners on an element see only keys dispatched
along the focus path, so the tracker notes keys with an app-wide keystroke
interceptor. It records during paint, after lists that render rows while
prepainting. The same script test rejects those styles and `focus_ring`
references in `huterm-ui` outside `focus.rs`, and in the terminal-window files
whose buttons migration 3b moved; other `huterm-gpui` files keep their own
until the migrations replace them. In the Settings window it counts the GPUI
focus styles left for later migrations, so lower the count when one moves.

Settings builds its buttons, links, switches, segmented controls, tri-states,
modifier chips, tags, and counts from `huterm-ui`: `action_button` makes a
`Button` that runs an action key, and `SettingsView::listen` adapts a
component callback to the view, as `cx.listener` does for element events. A
read-only control passes its reason (`read_only_reason`, `lock_reason`,
`keys_lock_reason`) to the component's `disabled`, which shows it as a
tooltip and accessible description and refuses a press's focus; the command
paths (`step`, `toggle`) refuse a read-only control themselves, because a
control can turn read-only while it has focus. Tests click these components
through `simulate_a11y_action` from the window, not inside a view update, since
the click updates the view.

Settings' key recorders are `huterm_ui::components::key_recorder::KeyRecorder`
entities, one per action key (`krec:<row>`, `kadd:<command>`, `grec:<entry>`,
`gadd`), created by `SettingsView::recorder` with that key's focus handle and
drawn each frame by a `KeyRecorderButton` with the file's shortcut, so the
component never caches it. The crate registers no interceptor: the window's one
keystroke interceptor feeds every key to the recorder that started last
(`intercept_key`), even after it stops, so that recorder swallows a held key's
repeats and a Return or Space meant to save that lands just after the chord
timeout. A recorder cancels itself on blur, window deactivation, and an outside
press; an outside press also ends that Return or Space guard. It tells a held
key's repeat by `KeystrokeEvent::is_held`, which only interceptors receive set
(see [desktop input](desktop-input.md)). A recorded key lands through
`follow_changed_default`, which first keeps the shortcut's drafts
(`keep_drafts_for_new_key`): fields follow a shortcut by its binding, so a new
key would otherwise drop them. It gives the edited row's identity before the
write the binding's new identity, so `follow_moved_rows` moves those fields
together with every other row's. Queued writes and other editors can move the
entries first, so a user entry is matched by the key its write's locator
replaced; the locator's row only tells identical entries apart. Without a
match the fields fall to `follow_moved_rows` alone, which moves a draft to an
identical entry. `set_globals` has no context to cancel a
recording whose global shortcut moved, so it marks the recording stale, and the
next frame or keystroke cancels it.

The terminal window's dialog, title-row, tab-bar, and toast buttons are
`huterm_ui::components::button::Button`s, as are pane title-bar buttons;
tabs and the scroll pill are not. An owner sizes, places, and restyles a
`Button` through `Styled`, which applies over its variant, adds overlays such
as the menu button's notice dot as children, and gives a button on another surface's
palette its own `Colors`. Its click action takes no event, so
`WorkspaceView::button_action` adapts a view method. Chrome buttons take no
focus handle, so they never hold focus, and `stop_presses` keeps their
presses from the title row's move gesture and the tab strip. The close
dialog, About, and Licenses buttons take focus inside their dialog's
`Modal` cycle, so their ring follows `focus::ring` and the terminal window
mounts `focus::tracker()` too; no terminal-window button uses
`Button::current` any more. A click on a button focuses it, as a browser
does. Licenses moves between its buttons with Tab and Shift-Tab only,
because the arrows stay with its list and search. A dialog opened from the
native app menu right after a key press can show its ring at once, because
AppKit menu clicks reach GPUI as no pointer event. A
button with a tooltip shows it below itself while its ring shows and it is
not clipped (`tooltip::focused`), an expanded button shows none, and an
icon-only button's label is its tooltip.

The corner switchers are `huterm_ui::components::menu_trigger::MenuTrigger`s:
their accessible names ("Session: name", "Workspace: name") differ from
their visible labels, which `Button` cannot do, since a button's label is
its name. The owner measures the names (`measure_session_label` and
`sync_workspace_chrome`, run before layout) and passes the label width it
resolved, so layout, hit testing, and the drawn switcher agree;
`menu_trigger::width_for_label` is the one width formula. Size them with
the title row's `CONTROL_SIZE`: the component's default height is the
24-point control height, not the row's 26.

Text fields are `huterm_ui::components::input::Input` entities, and
`huterm_ui::text` holds the UTF-16 range conversions that `Input` and
`desktop/composition.rs` share. `ui/input.rs` is the adapter that maps the
catalog's `text_*` commands onto `Input` methods; route a field's commands
through `crate::ui::input::run`. Draw every field inside
`ui::input::context` (Settings: `SettingsView::text_field`), which carries
`TextField`; a field outside one gets no editing keys. A right press on an
enabled field keeps a selection under the pointer, else places the caret,
focuses the field, and dispatches `huterm_ui`'s `ContextMenu` action from
it, deferred so the handler can read the field. The window roots handle it
and open `windows/field_menu.rs`'s `MenuSpec` as the other context menus
open: natively under `window.macos_native_menus` (Settings presents it
itself through `Desktop::menu_presenter`), else in their one popover,
returning focus to the field on a pick, Escape, or an outside press. Picks
run on the field through `ui::input::run`; the terminal window routes them
through `run_menu_pick`. A native menu leaves GPUI focus on the field, so
nothing below applies to it. A native field menu closes once its window no
longer shows the field: `menu_target_live` checks the palette's and
Licenses' fields, and Settings closes its own on a section change and,
after each frame, once that frame's focus tree no longer holds the field
(`shows_field`), such as a row a reload hid or removed or a closed dialog's
field. Holding the field proves nothing: Settings keeps fields for rows it
is not showing. Opening the
popover blurs the field, so a Settings field's blur listener skips its
commit while the field's own menu is open. Every close that does not hand
focus back to the field goes through `drop_menu`, which leaves the field in
`field_menus.left`, and `settle_menu_left` runs the skipped commit: the menu's
blur close, a section change, or the next frame for a caller without a
context. `request_close` closes the menu onto the field instead, so the
focused field's own save,
or its refusal that keeps focus there, applies. `run_command` refuses
commands
while the palette is open but lets menu commands through, and Settings' `run`
gives an open menu its commands before an open dialog takes every command.
`Input` refuses typing, composition, paste,
cut, and deletion while read-only or disabled, but the owner's `set_text` and
`replace` always apply. The palette and Licenses draw their own frames
around `Chrome::Bare` fields until their migrations; Settings fields are
`Chrome::Framed`, and a field inside an `InputGroup`, such as Settings'
searches, uses `Chrome::Grouped`. `NumberField` and `Slider` step along
`huterm_ui::steps::Steps`, whose grid clamps every user change to the range.
`Steps` counts a value within a thousandth of a step of a grid value as on
it: `f32` opacities widen to `f64` with noise, and on a 1% grid a stricter
tolerance made Left from 61% stay at 61%.
Settings builds a number setting's `Steps` with `values::steps` from the
schema's bounds, an exclusive minimum as the first grid value above it, an
unsigned integer `format`'s limit when there is no `maximum`, and
`x-huterm-step`; an open end gets a far stand-in bound, so an empty field
steps as `values::empty_step` says, from the default or to the minimum, never
to that stand-in. `x-huterm-control = "slider"` picks a `Slider` instead of a
field; without `x-huterm-unit` its readout is a percent, so the model refuses
a unitless slider whose range leaves 0 to 1, and `values::steps` pages it by
ten percentage points; other bounded ranges page by a tenth of the range.
`x-huterm-zero-label` replaces the readout at exactly 0, as "Off" does for an
amount that 0 turns off. Row controls take a fixed width: a full-width control
squeezes the row's description to a character per line.
A locked Settings field is `Input`'s disabled state with the lock
reason, not read-only, so a press takes no focus. Settings commits number
fields itself (`with_commit_on_blur(false)`), so a conflicted draft survives
focus moving to Use mine or Use file, and routes every `NumberField` change
through `commit_field`; keep text that Settings shows in a number field going
through `show_text`, which keeps the field's value in step.
GPUI sends focus and blur events only while a window is active, so a test of
blur behavior, such as `NumberField`'s commit, activates its window first.

`Combobox` and `Command` drive a list from a field that the owner keeps and
draws with any chrome, and focus never leaves that field. Mount a `Combobox`
entity as the last child of a relatively positioned wrapper around its
field: it measures the wrapper and draws its suggestions in its own
non-modal `Popover`, mounting that popover's guard itself, since a non-modal
guard never stops a press. A non-modal guard also closes on a wheel outside
the content and lets the wheel scroll what it is over, and an open
popover's trigger probe asks for another frame when the trigger moves, so a
list placed from the field's last paint follows it. GPUI's test mode
delivers no frames, so a test of that follow, or of a list revealing its
highlight after a parent resized it, pumps `Window::simulate_next_frame`,
after first draining the frames already pending, or another request
redraws in its place. The filter runs once per `Edited`, which `Input`
emits before `Changed` for the user's edits alone, so an owner's `set_text`,
such as Escape putting back a value, opens nothing. Ending a composition
leaves the text as it is and emits neither, or a combobox would take it for
an owner's write and start browsing. A caret or selection move emits
`Moved`, which refilters a list that shows, so suggestions for the name
before the caret, as the condition field's, follow it. GPUI completes a
click on whichever element holds the pressed element's id at the release,
through that frame's listener, so `option_list` keys rows by option id,
never by position, and a list that changes under a held press picks
nothing in its place; option ids are unique within a list. A refilter
that finds the same options leaves the list where the user scrolled it.
The filter reads its own data, never the owner's entity: it also runs
inside `open`, `toggle`, `select_next` and `select_previous` on a closed
list, and `refresh`, which an owner usually calls from its own action
handler mid-update. `Command`
takes the items its owner filters and ranks through `set_options`,
typically from `Changed`, and draws them inline; turn off its pointer
highlight where the highlight shows details, as Licenses does. A picker
whose Enter must never reach another row, as the palette's identity
pickers, takes `HighlightFallback::Clear`, and an owner that restarts at
the first row on each query calls `select_first` after `set_options`. Route
list commands to their methods: a combobox's return `false` when the key is
the owner's, such as a second Escape or Enter with nothing highlighted. Both
set their field's `ListState`, so it reports an `EditableComboBox` whose
description is the highlight, because the list draws outside the focused
field, where GPUI ignores an active descendant. A press on a row prevents
the default focus change, and a combobox's list also occludes and stops it,
so the field never blurs before a pick. Test such a press under a focusable
root, as a window's root view is, or no blur could happen without them.
GPUI blurs the focused field when its window deactivates, which closes a
combobox's list. GPUI also reports a notification made during a draw to no
observer, so a combobox cannot observe a field its owner disables while
rendering, as Settings does; it checks its field when it draws instead.

Settings has two comboboxes. A keybinding's `when` field suggests context
names with `with_auto_highlight(true)`, so Return completes the name before
the caret; `Keys::completions` holds each list by its field's entity, which
keeps it as the field moves between rows; its rows draw names in the
monospace font through `with_content`. The font family field suggests the
installed families with no highlight, so Enter saves the typed name, and a
pick saves the family through `commit_field`, as Enter does. Its
`with_browse` list shows every family on the shown one until the user edits
the field, and the chevron addon calls `toggle_browsing`; the chevron has no
focus handle, so it is no tab stop, and carries the read-only reason itself,
since a disabled `InputGroup` keeps a button's own reason. The families come
from `scan_fonts`, which enumerates them on the background executor when the
window opens, comes forward, or follows a reload; on Linux only the first scan
runs, since GPUI's cosmic-text database never rescans. The "not installed"
note reads `Desktop::unavailable_fonts`, what the last font resolution fell
back from, not the scan, so it describes the running fonts. A scan that
disagrees with that record asks for one manual reload per distinct result;
without that guard a reload that still cannot apply the font would loop. If
Settings opens before any terminal resolves its family, it resolves the
family once on opening so its note and scan agree without a reload. The GPUI
test platform lists no installed fonts, so font tests call
`set_families`, which makes every later scan find those families, and set
`unavailable_fonts` to the state they assume. `run_list` routes the field
verbs to the focused field's list first; the field's own behavior gets the keys
the list leaves alone.

The terminal weight scan mirrors GPUI's candidate filter before matching full
face properties: require an `m` glyph (with GPUI's icon-font exception), and on
macOS check the numeric CoreText traits before calling font-kit's
`properties()`. That accessor can panic. Linux scans the shared fontdb database
and checks glyphs through font-kit's statically linked FreeType loader,
without invoking font-kit's native source. Build the process-wide database
lazily on the background executor when Settings first enumerates weights.
Append bundled faces after the Linux system scan, matching GPUI's database.
On macOS enumerate the bundled faces for DejaVu Sans Mono, since GPUI prefers
them to installed copies. The `monospace` alias enumerates the resolved
platform family and keeps its weight selector enabled.
Catch enumeration failures on the background worker and reject completions for
an older family or generation.

The terminal window has two `Command` lists. The palette mounts one per
stage or identity slot, named "Commands" or for the slot, and drops it for
a slot that takes text, clearing the field's `ListState`. Its rows draw
through `with_content` from the palette's own entity, so they follow its
results, availability, and keymap; a picker row's id is its value's
`Debug` text, so the highlight follows the value through reorders. Beyond
`HighlightFallback::Clear`, the pickers keep one rule of their own: a
rebuild that removes the highlighted row marks the highlight lost, so
Enter commits nothing and later rebuilds leave nothing highlighted until
the user moves or filters, while a picker filtered empty takes its initial
row when a rebuild brings one. A replaced list can still report a press on
the frame it last drew, so the palette ignores events from a list it no
longer holds. Both lists turn off the pointer highlight: a moving pointer
would otherwise move the palette's highlight, so Enter would run whichever
row the pointer last crossed, and Licenses' highlight shows the details.
The Licenses list names each component by its catalog index. A press on a
row prevents the default focus change, which the panel's own press handler
respects, so the list's wrapper focuses the search itself. Both lists
register on the window's `FrameClock`, which drives their scroll
indicators as it does the window menu's. The palette's smoke state reads
its scroll fields through `Command::scroll_position` and
`Command::scrollbar`, and its `hover` field, the row under the pointer,
through `Command::hovered`.

Open menus and selects in a `huterm_ui::components::popover::Popover` and
mount its `guard` in the owner's root view on every frame, open or not. The
guard's capture-phase press listener reads the live open state, so it also
stops a press that arrives before the popover's first frame, when no backdrop
is drawn yet. GPUI runs capture listeners in paint order, and the guard
stops the presses it consumes, so the terminal window mounts it after its own
window-level listeners, which every press must reach. The window, tab,
terminal, and field menus share that window's one popover; the first three
return focus to the active terminal and a field's menu to its field. GPUI also
blurs a focused menu when its window deactivates.
The activation observer runs first and closes the menu onto the terminal;
the deferred blur close also skips an inactive window, so it can never strand
focus on a dropped menu. Opening a menu drops a right-click still waiting for
its link lookup, because the press that dismisses the menu no longer reaches
the terminal to cancel it.

On macOS those menus, the pane title bar menu, and text fields' menus open
as native `NSMenu` popups by default (`window.macos_native_menus`). Their
builders return a `menu_spec::MenuSpec` that lowers to the listbox model or
to a `NativeMenu`, and the terminal window's picks from either go through
`run_menu_pick`; Settings runs its field menus' picks itself. The
`AppKit` presenter pops the menu from a
`performSelector:afterDelay:inModes:` perform in the common run-loop modes,
and cancels it the same way. A
`performSelectorOnMainThread:...modes:` perform queued from the main thread
never ran there, so the menu never opened. A popup waits while another
window's menu still tracks, because nested popups would share one pick
slot. Never pop it from a GPUI
foreground task: those run inside a main-queue block, the run loop drains
no main-queue block while one runs, and every GPUI task and frame stalls
until the menu closes. The menu tracks outside GPUI's
borrows, so GPUI keeps painting and `refresh_menu` can cancel a menu whose tab
went away. Window tests cannot run `AppKit`: the harness clears
`Desktop::menu_presenter`, and `window_tests/native_menus.rs` installs a fake.
`smoke:macos-menus` checks the built `NSMenu` items, and the overlays smoke
opens and cancels a real popup through `native_menu_tracking`.

Component
click listeners ignore `ClickEvent::Keyboard` through
`huterm_ui::click::from_keyboard`, so a removed Enter or Space binding really
removes the key.
GPUI sends that implicit click only to the focused element: a test of the
filter must focus the element that holds the listener, or it passes without it.
A composite such as a single-choice `ToggleGroup` keeps focus on its container,
so its items never receive the implicit click. GPUI clicks only on the key-up
that follows the same key's key-down with focus unchanged, so a test of the
filter sends both, for a key nothing binds there.

`Tabs` and `RadioGroup` are roving groups instead: each item takes its own
focus handle and draws its own ring, and only one item is a tab stop
(`huterm_ui::roving::stop`, which a multiple `ToggleGroup` shares). The
owner routes its move commands through `roving::move_focus` and its
activation command through `roving::activate`, passing a `roving::Group`
built from its state when the command arrives: the handles, the selection,
and whether the group is enabled now. Both return the index to select, and
`None` for a disabled group, a group without focus, or the selected item.
A disabled group keeps the focus it had, so its keys still reach the owner;
`collapsible::toggled` applies the same rule to a trigger. GPUI reports a
window's deactivation to blur listeners, since an inactive window's focus
path is empty, so a control that cancels on blur needs no activation
observer. A test window starts inactive, and GPUI reports no focus change in
an inactive window, so a test of a blur listener activates its window first
(`window.activate_window()`); the desktop harness's Settings window delivers
no focus events either. A new
`FocusHandle` is not a tab stop until it says so, so a test's plain
focusable stand-in needs `tab_stop(true)` for `Window::focus_next` to reach
it. GPUI clips a child's outer ring to a container with `overflow_hidden`,
such as a `Card` or a scrolled sidebar, so full-width rows (vertical tabs
and collapsible triggers) draw `focus::ring_inset` instead of `focus::ring`.
`ScrollArea::reveal` takes `ContentBounds` the owner recorded during
paint, such as through a `canvas` probe in the focused row, because GPUI
has no query for an element's bounds by focus handle. They are in content
coordinates, so a second reveal before the repaint moves nothing; reveal
only sets the offset, so the owner redraws when it returns true.
`focus::ring` and `ring_inset` add such a probe to the control whose ring
they draw, and `focus::ring_bounds` reports where it last painted; a
control that draws its focus some other way adds `focus::probe` itself, or
Tab to it never scrolls. `ScrollArea::scroll_to_top` puts a target's top at
the viewport's top instead, for leading with a section. A reveal that waits
for a frame callback judges at render whether the layout can still change,
not in the callback: a read that finishes between the paint and the callback
leaves the recorded bounds stale while the view already looks settled.

Open a dialog in a `huterm_ui::components::dialog::Modal`, draw its `Dialog`
or `AlertDialog` as the last child of the area it covers while it is open, and
mount `Modal::guard` on every frame, as for a popover. The guard stops presses
and wheel events on the scrim outside the panel, and reports such a press to
the owner, never for an alert. It lets presses and wheel events outside the
scrim through unreported, so what lies around the dialog's area, such as a
client-drawn frame's resize edges, keeps working. Before the dialog's first
frame no scrim has painted, so the guard stops a press anywhere. The panel
carries the `confirming` context: route `dialog_focus_next` and
`dialog_focus_previous` to `Modal::focus_next` and `focus_previous`, which
cycle through the dialog's
declared controls and its enabled buttons, and give its buttons no
`SettingsControl` context, which would win for Enter, Space, and the arrows.
Give each button `keymap::DIALOG_BUTTON_CONTEXT` (`confirming control=button`)
instead: Space's `dialog_confirm` default has `when = "control == button"`,
and a binding's command context and `when` must match on one context node, so
both names sit on the button and Space never reaches a field in the dialog.
The Licenses buttons carry no such context, since Space there types into the
search.
A text field in a dialog carries the `TextField` context, as Settings'
fields do, so Left and Right edit it rather than run `dialog_focus_*`. Its
owner routes `text_confirm` to the dialog's confirm action and
`text_cancel` to `Dismissal::Escape`; `TextField` binds no Tab or
Shift-Tab, so they reach the panel's `dialog_focus_*` and Tab never leaves
the dialog. GPUI falls through to an outer context's binding when a deeper
context's action has no handler or its handler propagates, so an unhandled
verb still reaches the dialog's binding for the key, but a handler that
consumes a key without acting traps it in the field. Focus moves in on the
dialog's first frame, and `Modal::close` returns it to the target given to
`open`; with every control disabled it enters on the first button. Window
deactivation and owner changes are the owner's to route; a dialog normally
stays open while its window is inactive. A body that can outgrow the window
puts its long content in a `ScrollArea` made with `fill()`, which shrinks
with the body, since a plain `ScrollArea` grows to its content's height and
never scrolls there; the body shrinks and clips so the footer stays inside
the panel, where the guard lets presses through. The
guard stops presses on the scrim outside the panel, except on the content of
a popover registered with `Modal::beneath`: Settings and the terminal window
register their one popover, so a field's context menu that reaches past a
dialog's panel still takes its presses. Mount the popover's guard before the
dialog's, so a press outside the menu closes it there. A simulated press in a
GPUI test draws a
notified window first, so a stale-frame test opens without notifying,
presses, and notifies afterwards. In the desktop harness, `simulate_click`
still draws after an update through the Settings window's handle, so its
stale-frame test dispatches the press with `Window::dispatch_event`.

The Settings layout is built from the step 6 components. The sidebar is a
vertical `Tabs` with the section handles, one tab stop that the group
commands move and select along; the footer's links take `tab_index(1)`
(`footer_stop`), so Tab from the sidebar enters the section and Shift-Tab
from its first control returns. The `theme` setting is the Theme mode row,
a horizontal `Field` whose control is the segmented mode switch, with the
mode cards and the theme cards under its line (`render_theme_body`). The
theme cards are two card `RadioGroup`s, light themes then dark ones
(`settings_window/themes.rs`), whose moves run through both and choose the
theme; every picker write is one `Batch::Theme` over the `theme.*` keys,
sets before removals. A setting's
row is a `Field` (`render_row`), with its conflict under it as a warning
`Alert`; the rows that only lead to another
section are `Item`s, as are the `unbind` rows, whose key caps draw through
`Item::title_element` while the key's text names the row; a command search
result is a link `Item` (`Item::link`) on its `kgo:` action stop, so it is
one focusable, named `Link` that `settings_toggle` and a click run; a
command row is a `Collapsible::item` whose shortcut summary is the item's
action, drawn inside the trigger (`actions_in_trigger`) so the whole row
hovers and toggles; groups of rows are titled `Card`s (`group_card`, which
uppercases the title); the invalid-file banner is a danger `Alert`; and an
empty global shortcut list is an `Empty`. `render` notes a focus that moved
since the last frame and defers `reveal_focused`, which scrolls the pane only
when the ring shows (`focus::visible`, so a pointer press scrolls nothing),
the ring painted inside the pane's columns, and no dialog or menu is open. A
row whose label sits apart from its controls, such as a user layout's name
above its template, Rename, and Delete, draws `reveal_group` over itself with
their handles, and the reveal shows the row with the ring. Smoke state reports
`settings.scroll` and `settings.in_view` for it. `open_at_group` names a
group card, such as Appearance's Transparency for the terminal window
panel's Edit Defaults in Settings; `select_section` drops the request.
`settle_group_reveal` scrolls the card to the pane's top only from a frame
drawn with no file read or theme scan running and once two such frames
drew it in one place, since a new window scans its themes after its first
frame and the gallery then grows above the card. The pane is a
`ScrollArea::fill` under a fixed header that names the section, or "Search
results"; the view owns its `ListScrollbar`, advances it in `animate_lists` on
the suggestion lists' wake, and shows it when a reveal scrolls. Its viewport
starts under the header, so reveals and `settings.in_view` never count a
control hidden behind the header as shown. The sidebar's section list is a
second `ScrollArea::fill` between the pinned search field and the
`flex_none` footer. `select_section` marks the section for
`reveal_section_tab`, which scrolls the list to the tab's slot of the list's
painted bounds: tabs share its height evenly, and `Tabs` reports no per-tab
bounds, so Next Tab, which selects without moving focus, reveals too.

Show advanced is `[settings] show_advanced` in the file, not view state: the
in-page button writes or removes it and `shows` reads it through `value`, so
a pending change applies at once. Global shortcuts list under Show, Hide, and
Toggle Quake in Keybindings through the Quake section's `render_global`, on
the same `grec:`, `gprofile:`, `gon:`, and `gdel:` action keys and
`Edit`s; a recorder keyed `gadd:<command>` adds one for that command.

The terminal window has one dialog slot too, `WorkspaceView::dialog`. The
top dialog draws in it: the close confirmation, else Licenses, else About.
Every change of top dialog goes through `sync_dialog`, which opens the slot
again for the new dialog, keyed by the confirmation's generation so each
new confirmation opens on its primary button, and render calls it too
before it mounts the guard, for a change that skipped it. Focus that
returns to the dialog from elsewhere, such as a toast, goes to the control
that last held it (`Modal::last_focused`), so Cancel stays Cancel, and else
to the one it opens on. Closing returns focus to the window's handle,
unless focus already left the dialog, and the caller then focuses the
terminal. The close confirmation is a bare
`AlertDialog` that opens on its primary button (`AlertDialog::initial_focus`);
About and Licenses are bare `Dialog`s, whose content draws its own header
and footer, and `LicensesView` draws its own with a clone of the slot's
`Modal`. The slot draws through `modal_layer`, so inside a client-drawn frame
the scrim covers only the content, rounded at its top corners
(`Dialog::scrim_corners`), and the frame's resize edges still work. None
closes on an outside press or on deactivation, so the guard's callback
ignores the reason. In Licenses, a press that focuses nothing
returns focus to the search, and so do Escape that clears the search and a
selection or search change that hides the focused Website or Copy button.
The `Palette` and `TextField` contexts wrap the buttons, so the list keys and
text commands work from a button. While Website, Copy, or Done has focus, a
canvas over
the search field registers the search `Input`'s handler for that button with
`window.handle_input`, wrapped in `SearchFromButton`. Unbound keys then reach
the search through the platform's ordinary text input, so dead keys, IME
composition, and Linux's Shift-only rule behave as on the focused search,
and Space, which no binding there claims, types a space. The wrapper
focuses the search before text, marked text, or a paste applies, and the
composition continues there under the search's own handler, because the
`Input` holds the marked text. GPUI's tests cannot send marked text through
the window, so the composition test calls the view's handler directly. A
forwarded text command focuses the search before it edits, except Copy,
which changes nothing to show.
Smoke state reads `dialog_focus`, `about_focus`, and `licenses_focus` from
real focus.

The Settings window has one dialog slot, in `settings_window/dialog.rs`. A
section adds a `Prompt` variant, opens it with `open_dialog`, and draws it
from `render_dialog` with buttons from `dialog_button`. Each button answers
with an action key that `act` runs, and `dialog_cancel` runs the prompt's
Cancel key. `run` routes the `dialog_*` commands to the slot and, while a
dialog is open, ignores every other command except the window's close,
minimize, zoom, and fullscreen. App commands such as Quit and Settings… go
through the application's handler, not `run`, so they still work and need
no gate.

A prompt with a text field opens with `open_field_dialog`, which gives the
slot its `Input`, and its renderer draws the field inside a `Field`, wrapping
the `InputGroup` in `SettingsView::text_field`, declares the field's handle
with `Dialog::focusable` and `initial_focus`, and names the key Enter runs in
`Prompt::confirm`. `run_palette` calls `run_dialog_field` first: it routes
`text_confirm` to the confirm key, `text_cancel` to the prompt's Cancel, and
every other text command to the field, and while a dialog is open it takes
them all. Tab and Shift-Tab reach `run_dialog` as `dialog_focus_*` and move
through the modal's cycle; the window's `focus_prev` would leave the dialog,
since the field is its first control. The New profile and Rename profile
dialogs (`quake.rs`,
`render_name_dialog`) check the typed name on every frame, show the message
under the field, and disable the primary button, which then leaves the Tab
cycle. Settings ignores an outside press on its dialogs, as a macOS sheet
does, so a typed name survives a stray click. A save of several patches,
such as a rename's, goes through `saving.rs`'s `Batch`: `submit_batch`
queues it, and they go to `ConfigFile::apply` together, so a failed save
writes nothing. When its turn comes, the values it moves are read from the
file as the window last read or wrote it, so an edit made elsewhere to them
conflicts, but the entries it rewrites (`Batch::current_patches`) are found
in the file as it is when the batch applies, since a reference added
elsewhere would otherwise survive a successful rename. `batch_outcome` lists
the values `pending` shows meanwhile, including each value a rename copies
under the new name, so an edit made there before the batch lands takes the
copied value as its base and builds on the batch instead of conflicting;
`batch_baseline` makes a field there sync against that value, not the file,
until the batch lands, so a draft typed over it is not taken for a conflict
when an earlier save lands. `batch_refused` says why it failed and drops the
queued and pending edits under the new name, which written alone would create
it; `batch_started` and `batch_settled` follow a batch outside the window. A
rename records itself in the window model when its write starts
(`quake_rename_started`) rather than moving the Quake window's association: a
reload that read the file before the rename can apply after it, and its
`reconcile` would turn the moved window into an ordinary one. The save can
also replace the file, and a reload read and apply it, before the save
settles on the main thread. The save's continuation settles the record
before `written_batch`, even when Settings has closed: noted when the write
landed, dropped when it wrote nothing. Each reload takes
`quake_renames_noted` before it reads, and `reconcile_quake` moves a window
along the running and noted renames to the first name the file it read has,
dropping the noted renames that read already shows. Another rename adds a
`Batch` variant, as `RenameLayout` (`layouts.rs`) does for pane layouts;
nothing outside the window follows a layout, so its `batch_started` records
nothing. A layout's deletion is a batch too (`DeleteLayout`): its
`current_patches` refuses it, writing nothing, when an active keybinding or
the cycle in the file as it is then names the layout, since one added
elsewhere or pointed there by a rename queued ahead of it would otherwise
name a missing layout; `Batch::fresh` applies it to that read. Because it
reads afresh, a deletion queued behind a write that would have made the
layout, a rename to its name or a creation, goes when that write does not
land (`drop_queued_deletes`); otherwise it would delete a layout of that name
another editor made. Whether a failed write was a creation comes from the
change (`expected` was empty), not from the window's read, which an earlier
save in the queue can have updated. Every conflict and error must sit on a
drawn row, since `request_close` refuses while any conflict exists and
nothing else shows it: a rename clears the old name's, and
`forget_gone_layouts` drops those of a layout a load or save shows gone,
with its field's draft. A user pane layout's template is an ordinary
Settings text field
over a setting `layouts::template_setting` makes for its path, as a quake
profile's fields are, so commits, Escape, conflicts, and a rename's
baselines work unchanged. `commit_field` refuses a template that does not
parse before any write, so the message under the field is the parser's,
not the validator's.

GPUI reports an accessibility node only for an element with both an `id` and a
`role`; set disabled, read-only, invalid, modal, and live states with
`huterm_ui::a11y::States`, since GPUI has no setters for them. GPUI's
`aria_position_in_set` and `aria_size_of_set` pass AccessKit's values through
unchanged, and AccessKit differs from ARIA: a position is zero-based, and the
AT-SPI adapter adds one and reads the size from the set's container, never
from the item. The macOS adapter reads neither. States are per node too: a
disabled container does not disable its items, so set them on each. The vendored
GPUI's `test-window-accessibility` patch activates accessibility in test
windows: tests read `Window::debug_a11y_tree_json`, which spells element ids
in their `Debug` form (`Name("id")`), and act through
`Window::simulate_a11y_action`. A missing tree must fail a test, not skip it.
GPUI performs an accessibility `Click` on a node with no action listener as a
pointer press and release at the node's center, so it arrives as
`ClickEvent::Mouse` and passes the keyboard filter; tests click child-id items
that way through `testing::a11y_send`.

AccessKit announces a live node when it is added, and descendants inherit
live state. The macOS adapter announces the node's value, also when the value
or the live state changes, and posts the announcement on the window. The
AT-SPI adapter announces the node's name, which a `Label` takes from its
value, also when the name changes but never when only the live state does,
and sends the event from the node's own object. So only a live `Label` with
a value announces on both, and a node that only turns live announces on
macOS alone. A live node named only by its label, such as Settings'
`error_message`, announces on Linux but not on macOS. The first tree GPUI
sends after assistive technology connects is diffed against an empty root,
so every live node it holds announces.

### Notice accessibility

Each toast is a `Role::Alert` (`AXApplicationAlert` on macOS, a
notification on AT-SPI) named by `NoticeContent::accessible_text`: severity,
title, message, and location. Its drawn text is not exposed, so nothing
reads twice, and a collapsed toast reads the same as an expanded one. Its
actions and Dismiss are its children. A toast announces once through a live
`Label` leaf that its `a11y_synthetic_children` adds; live state on the toast
would pass to its buttons, which would announce too. `NoticeStack::begin_frame`
picks the toasts that announce: shown, not announced before, and only while
the window is active, `is_a11y_active`, and `can_show_notices` holds. So a
notice raised behind announces when its window comes forward (activation
redraws), a hidden Quake window's when it is summoned, and one drawn before a
screen reader connected in the redraw GPUI forces then. The leaf stays for
`ANNOUNCEMENT_HOLD` (one second) on the same mount, with a scheduled wake to
remove it, because AT-SPI sends the announcement from the leaf and a reader
may query it after the next frame; neither adapter announces a node that
stayed unchanged. A notice that returns from the overflow stays quiet, and
one that overflowed before any frame showed it announces when first shown.
Each window announces its own notices, so a diagnostic every window raises
announces again in each window the user brings forward. Failures of
`Command` and `Terminal` sources are assertive (High priority on macOS);
everything else is polite (Medium). A toast's element id carries
`Notice::mounts`, and the overflow chip's (a `Label`, "N more notices")
carries the stack's count of its returns, for the reason a terminal's
carries `a11y_shows`. Window tests read the last frame's tree, which holds
the leaf for its whole hold.

GPUI's `Svg` reports no role, so an icon that needs a node, such as a tab state
mark (`tab_bar::mark_elements`, an `Image` named by `TabMark::name`), sits in a
`div` that carries the id and role. Pane title bars are `Group`s named by the
pane's title.

### Terminal accessibility

Each shown terminal's root `div().id("terminal")` is a read-only
`Role::Terminal` node (an `AXTextArea` on macOS), named by its pane's title,
which `WorkspaceView::configure_pane` pushes while assistive technology is
active. GPUI keeps one `a11y_synthetic_children` closure per element, so that
closure writes the states through `States::write` and pushes the published
`desktop/terminal_a11y.rs` model: text runs for the displayed rows, a hidden
`Role::Caret` child, and the selection. `States::apply` there would replace
the text. A synthetic child carries its creator's element id in
`debug_a11y_tree_json`, so tests skip `synthetic` nodes to find the element.

A hidden tab's terminals leave the tree, and AccessKit's AT-SPI adapter
reports each removed node's object `defunct`, which Orca then ignores for
good. GPUI derives a node's ID from its element id path, so a terminal shown
again would come back as that defunct object. The element id is therefore
`("terminal", a11y_shows)`: `WorkspaceView::pane_elements` keeps the views
the last frame drew and calls `TerminalView::a11y_shown` for a view drawn
after a frame without it. Bump it only then, never per frame, since each new
identity removes the node and adds another; synthetic children's IDs derive
from the parent's, so they follow it. On macOS a re-shown terminal is a new
element too.

The model reads only the snapshot the frame paints, `GridGeometry` (the
displayed grid clipped to the painted bounds), `Selection::range()`, the
metrics, and the scale; it never calls the runtime or takes the Mux lock.
Its text is Copy's text of the whole displayed grid, and a selection inside
the grid reads Copy's text of that selection. `terminal_a11y::Document` runs
Ghostty's plain formatter with `unwrap` and `trim`
(`PageFormatter.formatWithStateEmit` in `formatter.zig`) over the displayed
cells, step by step: an empty cell or a space is a blank, written only once
text on its logical line follows; a line break is written only once text
follows it; a row part with no text at all, which a written space is not, is
a line break of its own. A row keeps the blanks pending before it only when
its own wrap-continuation flag is set, whatever the row above says, as Copy
reads it; core keeps that flag fresh (see
[snapshot row flags](terminal-engines.md#runtime-behavior)). Selection ends
move as Ghostty moves them: a start on a spacer to its wide character, a
start on a spacer head past its row, and an end on a spacer head onto the
wide character that wrapped. Concealed text
stays, because Copy keeps it. Each character sits on the row that draws it,
a grapheme cell is one character, and spacers add none. A row with no
characters has no run, because AccessKit misbehaves next to an empty one
(AccessKit #836 and #837). A displayed grid whose Copy text is empty, such as
one `CSI 2J` cleared, would then have no runs: macOS would lose its text-range
attributes and caret frame, and AT-SPI its Text interface. So its document is
one line break, one cell wide, in the cursor's cell, or in the first cell when
no cursor is displayed, and the caret is collapsed on it. This empty-document
rule is the one place the document's text is not Copy's. A view that displays
no rows or columns still has no runs and no selection. A run holds at most
255 characters, because word starts are `u8`, and continues through
`next_on_line`. The caret is the painter's `cursor_bounds`, clipped to
the grid, with a hidden cursor's cell. macOS reads the caret's frame from that
node, but AT-SPI clients read `getCharacterExtents(caretOffset)`, the
character at the caret. So a cursor past its row's trimmed text moves that
row's line break, or the document's last character, in geometry only: the
line break takes the cursor's cell, and the last character, after which
AccessKit draws the document's end with no width, stretches to the cursor's
cell. The text never changes for it, since it must stay Copy's. A cursor on a
row with no characters has no character there, so AT-SPI still places the
caret on the row its offset falls on. With no selection, a word or line still
expanding, or a selection Copy would copy nothing from, the caret is a
collapsed selection where a selection starting at the cursor would start.
Accessibility writes are ignored.

`view_tests::a11y::the_accessible_text_matches_copy_for_random_selections`
is the parity check: over real terminals whose screens hold written spaces,
empty cells, wraps, wide characters, blank rows, IL and DL, ED 1 above a
continuation, and EL above one after a snapshot, it compares the document and
over a thousand seeded random selections with the runtime's Copy text.
Change Copy and the model together, and extend its fixtures when a mismatch
turns up. Its whole-grid comparison expects `"\n"` where Copy is
empty, by the empty-document rule, and its fixtures include a cleared screen.
One selection case cannot match, and the check exempts exactly it: Ghostty
writes a selected row part with no text as a line break even when the row
soft-wraps, such as the empty cells before a spacer head, and writes the
blanks pending before such a row after that break. No range of a document
holding the grid's Copy text reads that, so a selection that passes such a
part before its last row reads the row's blanks as spaces instead. The
check exempts a part whose row soft-wraps, for its line break, or whose next
row continues it by its own flag, for the blanks that pend after that break.
The two flags agree except below rows ED 1 reset, where only the next row's
continuation remains, and on rows IL and DL move, where the row above still
wraps but the moved row's continuation is cleared, so no blanks pend.

GPUI rebuilds and sends the whole tree every frame, and AccessKit diffs it into
notifications, so the pushed model must stay identical between publications.
`terminal_a11y::Publisher` builds only while `window.is_a11y_active()`. Content
alone republishes at most every 100 ms through one deferred wake, an executor
timer rather than the frame clock, whose `Instant::now()` deadlines test
executors cannot advance. Selection, geometry, metrics, scale, viewport, and
grid size publish at once, an equal model publishes nothing, and nothing
requests a frame for accessibility otherwise. A row's cells are cached by its
`Arc<TerminalRow>`, displayed columns, cell width, and clip, and its runs by
those and which of its characters the document holds; the formatter pass,
placement, node IDs (keyed by displayed row and run), and the selection are
rebuilt each time, since rows move between indices. The vendored
`accesskit_macos` patches report the visible range, the caret's frame while the
selection is collapsed (never at the focus of a selection with extent), and one
`AXValueChanged` then `AXSelectedTextChanged` per terminal text change; see
[the vendor README](../../third-party/vendor/README.md). The terminal must
never post `AXLayoutChanged`.

GPUI's macOS view is a subview of the window's content view and the window's
first responder. AppKit resolves the application's `AXFocusedUIElement` from
the first responder, so the AccessKit adapter must subclass GPUI's own view;
upstream GPUI's `SubclassingAdapter::for_window` subclasses the content view,
and the focused element stopped at the window even though the terminal node
reported `AXFocused`. The vendored `accessibility-view-adapter` patch fixes
it, and `smoke:macos-accessibility` fails if the focused element is anything
but the terminal's `AXTextArea`.

## Tab bar layout

The README describes the tab bar's options. These are the layout mechanics
that rendering, hit testing, and smoke geometry depend on.

Vertical tabs stay 32 pixels tall and fill the sidebar width.
Drag the sidebar's inner edge to resize it between 140 and 400 logical pixels,
capped at half the window width. Each window keeps
its preferred width for its lifetime, including through temporary window
shrinking. The vertical new-tab button is a row with the same insets as the
tabs; it follows the last tab and stays visible at the bottom when tabs
overflow. Horizontal bars reserve a 32-point slot for it and center a 26-point
button across the bar, matching the pill inset, so it never touches the bar
border. Strip bars are 32 points tall; Pill bars are 34 so 26-point pills keep
4 points on every side.
Pill strips also start with a leading margin so the first pill's visible edge
sits at that same inset, and hovering a pill never hides its dividers.
`pill_accent = true` widens every pill's left padding to keep titles aligned,
and the close-button slot stays reserved whatever `close_button` shows, so tab
widths never change. Fullscreen auto-hide reserves no bar space; a top bar can
be revealed from the macOS notch-height region and appears below the notch, and
repeated reveal activity restarts its one-second hold.

Left and right placement follow `style` too: Strip rows span the column, merge
into the terminal, put the accent line on the window edge, and outline the
active row above and below. A first active row level with the pane area's top
leaves its top line to the pane-area top border, which then continues across the
sidebar, or beside a notch to the screen edge; under a sidebar's title strip
with no such border it draws its own. Pill rows are rounded, inset in the
column, and carry the same optional accent bar. On macOS windowed left and right
sidebars span the full content height with one divider. Rows start below the
title row, which spans only the terminal column in the terminal background. The
menu button stays at the window's top right, above the sidebar when it is on the
right, and native traffic lights stay at the top left. Empty space in both the
terminal title row and the sidebar's top strip moves the window and takes
title-bar double-clicks; neither strip opens a menu on a right press. Keep the
sidebar strip and menu button inside `chrome`, after the occluding bar
background, and the full-height resize handle above the strip so it wins at the
divider. There is no rounded interior terminal corner or scrollbar-track offset
beside it.

A title row without tabs has a one-point line above the pane area when the
shown layout has multiple panes, including while zoomed, or a drawn visible
pane title bar touches its top edge. That check compares the bar's top with the
pane area's top exactly, so a bar placed with an inset never adds the line.
Hover bars do not add it either. The line uses the terminal's actual origin,
including a Linux client frame's inset; fullscreen, Quake, and server-decorated
Linux windows have no such title row.

Under a notch in non-native fullscreen the column and its edge run to the top
of the screen, its rows stay below the safe area, and the strip beside it keeps
the terminal background. While a top bar is visible or revealing, the macOS
titlebar and the non-native fullscreen safe area above a notch use the tab bar
background; otherwise they use the terminal background. `[tabs].notch = "left"`
(the default) or `"right"` places a top bar in the auxiliary area beside the
notch in non-native fullscreen, read from `NSScreen`'s auxiliary top areas,
and `"off"` keeps the bar below the
notch: the bar keeps its
height, sits at the bottom of that area, and the terminal starts directly under
the safe area, so auto-hide leaves it in place. Fullscreen quake profiles read
the same shelves from their own window. Without a notch, in windowed mode, or in
native fullscreen the key is ignored.

Render measures titles and
caches their widths; `TabStrip` uses the cached widths for layout, reveal, and
drop slots. Vertical tabs ignore `width`.

Trackpad and wheel scrolling move the strip without selecting a tab. Horizontal
bars show floating arrows that indicate hidden content and animate scrolling
when clicked, plus a slim `Scrollbars` indicator along their bottom edge that
never expands or shows a track but still drags and jumps. Vertical columns use
the same overlay on their right edge instead of arrows: it appears on scrolling
and reveal, widens once the pointer rests on it (200 ms) or at once on a
press, jumps on a track press, and drags through the window-level capture
that also serves tab reordering. It sits
inboard of the sidebar resize handle by the handle's width so the two never
overlap, and both tab bar indicators fade after 700 ms rather than the
terminal's two seconds. Explicit selection or creating a tab reveals it;
ordinary redraws preserve manual scroll. Drag a tab to reorder it within its
window, horizontally or vertically. The preview and insertion position remain
constrained to the bar when the pointer leaves it; release commits and Escape
cancels. During a drag, hovering an overflow edge scrolls continuously without
changing the active terminal. Reordering preserves terminal processes, focus,
selection, and scroll position. Cross-window moves and tear-out remain deferred.

## Sidebar chrome

The user-facing "sidebar" is the workspace panel in code
(`workspace_chrome.rs`, `workspace_panel.rs`, `workspace_*` fields and
`WindowLayout::workspace_panel_*` in saved state). `sidebar_width`,
`resize_sidebar`, and `SIDEBAR_WIDTH` belong to the vertical tab column.

`workspace_chrome::resolve` decides, purely, whether a window docks the
sidebar (`Panel`) or keeps it hidden (`Hidden`, with the workspace switcher
while the session has two or more workspaces and the session switcher when
`[sidebar] session_switcher_in_corner` asks), from the window's visible
state, the `[sidebar]` settings, the workspace count, and the terminal width
a docked sidebar would leave: under 384 points it stays hidden and `narrow`,
leaving the saved visible state alone, and the sidebar button opens a sheet.
Layout, rendering, hit testing, popovers, and smoke state
(`workspace_chrome=`) all read it. `corner_host` decides where the sidebar
button and switchers go: on the right just inside wherever the menu button
goes; on the left the matching leading spot.
`ChromeLayout::build_with` carves a docked band from the content first and
partitions what is left (`area`) exactly as a window without one; a hidden
sidebar without a corner slot must reproduce the old layout, and
`workspace_chrome/tests.rs` keeps a verbatim copy of it as the oracle. The
left corner controls take a leading slot (`CornerSlot::Lead`) from a
horizontal strip's `strip_inset`, or one row per switcher above a column's
tabs (`CornerSlot::Rows`); the right ones add to `bar_trailing` and the
title row's corner width. `switchers_icon_only` is the one rule for when
the switchers show only their icons, which reservation and drawing both
read. Each hidden placement draws the sidebar button where the docked
sidebar's strip does: right after the traffic lights or the row's lead on
the left, `CORNER_GAP` inside the menu button on the right. The side sweep
in `window_tests/workspace_panel.rs` compares the two in a title row.

Render reads the workspace count and measures the shown name in
`sync_workspace_chrome` before laying out, so layout outside render
resolves the same chrome. `Touched::contains_chrome` names the sessions
whose workspace list, order, names, or tab counts changed; `windows_to_visit`
visits every window on them and reconcile notifies them. The workspace
switcher's popover and a narrow window's sheet share `switcher_popover`; the
session list (`session_control.rs`) has its own `session_list_popover`. Both
are non-modal GPUI popovers even under native menus, and each guard ignores
presses in the menu popover, so a row menu opened from either stays, and the
switcher's guard also ignores presses in the session list, which the sheet's
session row opens. A popover whose anchor goes closes at the end of render
(`switcher_anchor_went`, `session_list_anchor_went`). Both lists draw
`sidebar_rows::list_row`; their rows take the `Sidebar` key context and its
`sidebar_*` commands, which `run_session_list_command` takes first while a
session row holds focus. A press never moves keyboard focus to a row, and
becomes a row drag past the shared threshold, a `Workspace` or `Session`
payload of [the drag model](desktop-input.md#the-drag-model). Drops call
`Mux::move_workspace` or `Mux::move_session` with the row they land
before, by ID, on a worker. Workspace rows draw a pin mark and a status
dot (`workspace_status.rs`). One application task (`start_status_feed`)
follows core's viewer-free status feed, reading on a worker one read at a
time into `Desktop::statuses`, and moves every window record's
`BellBaselines` after each read, each hierarchy batch, and a window's
attach and switch, since a terminal can ring before the projection lists
it and a window can open between reads; `Statuses::note_followed` records
which terminals a pass already saw, so only a terminal the projection lists
for the first time counts its earlier bells; `install_session` and
`show_workspace` mark the left workspace's bells seen before `switch_to`, so
a bell seen while shown never marks the row after the window leaves. A
hidden workspace's views mark their tabs as hidden tabs do, never as seen.
Rows read the dot at render from the projection, the statuses, and the
record, and the shown workspace's row never shows a bell.
A pinned refusal of an emptied close waits for the projection, as a
`ViewNotEmpty` one does, and owes the close again when the workspace went.
Row menus (`MenuKind::WorkspaceRow`,
`MenuKind::SessionRow`) are ordinary menus and may open natively. A sidebar
change relays out every terminal as a window resize does; a settled selection
follows its text through it (#373).

## Configuration and schemas

Theme reload must invalidate prepared row colors even when the terminal snapshot
is unchanged. Font changes must also invalidate glyph layouts and update PTY cell
pixel dimensions even if the row/column count stays the same. Keep bundled theme
licenses in the packaged resources.

Treat malformed TOML and invalid legacy engine values as fatal at startup.
Omitted and explicit `ghostty` values are silent; explicit `alacritty` launches
Ghostty with the migration warning. For valid TOML, fallback from unrelated
settings errors must preserve clipboard policy and the migration diagnostic.

Fatal snapshot errors set the runtime closing gate; latch client snapshot
failure so pending scroll or invalidation cannot create an immediate retry loop.

`desktop/config_watch.rs` owns the `notify` watcher on its own worker thread,
which starts, reconfigures, and drops it: `FSEvents` blocks while starting and
joins a thread when dropped, so the GPUI thread only sends `Settings` and
receives `Report`s. Watch directories non-recursively, never files, and a
missing directory through its nearest existing ancestor; keep the ancestor
watched until the descendant's registration succeeds, and keep it when that
registration fails. The ancestor's non-recursive watch misses edits inside the
failed directory, so a reconcile that ends with a registration failed raises
the `Unavailable` warning and reports watching off. A reconcile that ends with
every registration held reports watching on, which takes the warning back from
every window and the latch and re-arms it. Record each registered
directory's identity and register it again when the identity changes or an event
removes or renames the directory itself: inotify drops a removed directory's
watch and keeps following a renamed one, so a directory replaced at the same
path is otherwise silently unwatched. Match events against each input as given,
with only its directory canonicalized, and fully resolved: native events name a
symlink through its real directory, so resolving the link itself misses a
retarget when the configured path is not canonical, such as under macOS's
`/tmp`. Ignore every `Access` event: fingerprinting opens the files, so reacting
to inotify's open and close events loops. Every load and reload records
`config::Inputs`, a fingerprint of the bytes it consumed plus the theme files it
read or probed; reconcile compares the current fingerprint with the last
*attempted* reload's, not the last successful one, so restoring good content
after a broken save reloads. Each registration change schedules one catch-up
reconciliation for changes made while no watch covered them, including the
stream restart `FSEvents` performs on every `watch` call. With no events the
worker blocks on its channel: no timer, no reads. On the desktop,
`config_watch::Reloads` admits one reload at a time; a report during a reload
marks it dirty even when the content matches, and one follow-up runs when it
finishes. A report can also arrive after the reload a Settings save asked
for, because the worker fingerprinted the write against the older inputs, so
an automatic reload whose reread finds the file as Settings last wrote it
keeps a save's footer report. The comparison is with that write, not with the
last read, which may already hold another editor's change. Such a reload
still clears a "Not applied" or invalid report, since a theme or a font
outside the file may have changed. A reload that applied the file with refused
global shortcuts reports "Applied with a warning" in place of a save's report.
The footer line shows only such a summary; `FileStatus::notice` spells out a
warning or failure above the section from its first read on, one message per
binding conflict, config warning, or refused shortcut, and a
warning starts folded until Details shows it, so it never pushes the section
down unasked. The notice outlasts the saves and reloads that follow it, so it
never vanishes and returns while they run: a write's problem lasts until a
write succeeds, and a reload's until a later reload's reread applies the file
in full. A reread that finds problems again updates the notice in place and
keeps it unfolded if the user unfolded it.
Every finished reload sends the watcher fresh `Settings`, including after a
failure, which keeps the previous `watch_config`. An automatic reload that
finds the file missing is skipped silently, since editors remove it while
saving. An editor that truncates the file and writes it more than `QUIET_PERIOD`
(150 ms) later can briefly apply the empty file, that is the defaults, until the
write's event reloads the full content; this risk is accepted. An automatic
reload may start until Quit is committed, while the confirmation is open and
while teardown runs, since Cancel would otherwise leave a change saved meanwhile
unapplied; none starts once Quit is committed. Committing Quit drops the
watcher's handle, and a reload that finishes afterwards applies nothing, since
applying would register the global shortcuts Quit just removed.

The `huterm_config::document` patch service edits `config.toml` by splicing
byte ranges, never by re-serializing, and refuses any splice whose reparsed
value tree or comments differ from what the operation asked for. `apply`
resolves every entry locator once, against the file as it is when the call
starts, and keeps each entry's identity through the call's own edits and
removals; resolving again after an earlier patch can land on an identical
twin. Its desktop
validator, `config::validator`, must stay free of side effects: it compiles the
keymap and global shortcuts but registers nothing. Every desktop writer,
including Settings' queues and the pane menu's Auto-hide Title Bars preference,
holds `config::write_lock()` on its background worker through load and apply.
The process-wide lock keeps the patch service's final recheck and rename
serialized across windows. A successful menu save calls `reload` even with
watching disabled, and so does `WrittenNotDurable`, whose file already changed,
with a warning; any other failure leaves the in-memory mode alone.

Configuration schemas are generated from `huterm-config` with its `schema`
feature; that crate must remain independent of GPUI and terminal engines.
`mise run schema:generate` updates both committed files; `schema:check` compares
bytes without writing. Keep selected/named theme projections and catalog-derived
keybinding constraints aligned with application parsing through the shared
`schemas/fixtures.json` cases. Do not stamp release versions into schema files;
release packaging verifies their bytes against the selected checkout.
Taplo 0.10.0 skips properties beside a schema's `allOf` during completion.
Keep common keybinding fields in its first member, with command constraints in
later `if`/`then` members. This preserves command completion and specific argument
diagnostics; it does not provide command-specific argument completion.
`mise run smoke:schema-editor` drives the pinned Taplo language server against
the committed schema, and CI's Policy job runs it. Prompted arguments are
optional in the schema, so its argument checks use constraints such as
`select_tab.index` bounds rather than required properties.

Constraints, descriptions, and Settings metadata live on the config types:
`#[schemars(range(...))]`, `regex`, doc comments, and `extend` with the
`x-huterm-*` keys that `huterm_config::settings` reads, including
`x-huterm-step` and `x-huterm-control` for number settings. `schema.rs` keeps only
what no single type owns. Every schema property needs `x-huterm-label` unless
it is a namespace object, or `SettingsModel::load` fails, and the coverage
test in `desktop/settings.rs` fails until a new setting has a generic control,
an override, or a file-only entry. `x-huterm-inherits` names the setting an
unset one shows, steps from, and describes ("Uses Appearance > Transparency
(60%)."), as a Quake profile's `opacity` inherits `window.opacity`; the model
refuses a reference to a missing setting or another kind. `SettingsView::value`
and `default_value` resolve it, so a pending Reset or a pending change to the
inherited setting shows at once, while the changed dot, Reset, and write
conflicts still read the profile's own key, and the inherited value is never
written. Doc comments become schema descriptions
with their line breaks; editors render them as soft wraps, and the model joins
each paragraph's lines.
