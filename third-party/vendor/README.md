# Vendored dependencies

## Reproducing local changes

[sources.json](sources.json) pins each published crate archive by URL and SHA-256,
records its upstream VCS metadata, and lists its patches in application order.
Each patch has a stable name, a description, and an upstream link when available.
Keep each coherent fix together. GPUI's core crate (`gpui`) has hidden-window
creation, file-drop pointer-modality, test-window accessibility, keystroke
held-flag, App-free keybinding loader, native key identity, accessibility
window-bounds, and synchronous window-opening patches. Its Linux platform crate
(`gpui_platform_linux`) has X11 file-drop, key-repeat, native key identity,
accessibility window-bounds, and bounded notification-wait patches. Its macOS
platform crate (`gpui_platform_macos`) has offscreen-screen, per-window
frame-constraint, native key identity, `CVDisplayLink` frame-source, and
accessibility view adapter patches. Its Apple and wgpu text-system crates
(`gpui_platform_apple` and `gpui_renderer_wgpu`) have the icon-font exception
patch, and the Apple crate also turns off Metal display sync. AccessKit's
macOS adapter has the terminal text patches described below.

Normal Cargo builds use the fully patched vendored source through
`[patch.crates-io]`. They do not apply patches. Verify the recipe with:

```sh
mise run vendor:check
mise run vendor:check -- gpui_platform_linux
```

The checker verifies archive hashes, extracts into temporary storage, applies
patches in order, and compares file contents, executable bits, and symlink targets.
It includes hidden files and ignores empty directories, which Git cannot track.
It checks crate identities, archive VCS metadata, and Cargo override paths.
It never repairs or overwrites vendored source. An active edit session fails this
check even when no source has changed yet.

Archives come from the verified local cache or Cargo's registry archive cache.
Missing archives are fetched from the pinned HTTPS URLs and cached under
`.native/vendor/archives`. A checksum mismatch fails; explicitly remove a corrupt
cached archive before downloading it again. CI's Dependencies job, `mise run
verify`, and the vendor pre-commit check enforce reproduction.

## Editing a patch

Agents own this workflow as part of an authorized fix. Choose the patch that owns
the behavior, resolve routine conflicts, and complete verification without asking
the user to operate the patch tools or approve bookkeeping steps.

1. Read the crate's manifest entry and patch descriptions. Inspect `vendor:status`
   before starting or resuming work. Start a session before editing source:

   ```sh
   mise run vendor:status
   mise run vendor:start -- gpui_platform_linux x11-file-drop
   ```

2. Edit the real vendored directory and run the affected builds and tests normally.
   All patches remain applied there. Repeat the edit/build/test cycle as needed;
   there is no patch manipulation between builds. Keep edits confined to the
   selected fix. A session records all changes in that crate, including additions,
   deletions, binary files, and executable bits.
3. Once the fix passes its behavioral checks, fold those edits into its patch:

   ```sh
   mise run vendor:finish -- gpui_platform_linux
   ```

4. Inspect the resulting patch diffs and run `mise run vendor:check`, followed by
   `mise run verify` before handoff. Commit the source and recipe together when
   committing is authorized. Do not leave an active session at handoff.

`start` creates a private Git repository under `.native/vendor/sessions`, commits
pristine upstream and each existing patch, and leaves the build tree unchanged.
`finish` captures the tested build tree, folds its edit delta into the selected
patch, and replays later patches. Earlier patches remain byte-for-byte unchanged.
Later patches are regenerated when their diff changes. Final verification applies
the generated patch text and requires an exact match with the captured build tree
before replacing patch files. The private commits are local bookkeeping and never
enter Huterm's history.

### Conflicts and interrupted work

`vendor:status` prints the active phase, target, workspace, and next command.
When replay conflicts, the tool exits unsuccessfully with the workspace path and
instructions. This is work for the agent, not a request for user approval.

- Open the conflicting files under the printed workspace's `tree/` directory.
  Inspect the original patch, the tested vendored source, and Git's conflict
  stages. Preserve the selected fix and each later patch's intent. Resolve and
  stage the files there, then run `mise run vendor:continue -- <crate>` from Huterm.
  Do not manually rebase, reset, commit, or cherry-pick in the private repository.
- If a resolved stack differs from the tested tree, the tool stops before writing
  patches. Correct the current replay result in the private `tree/` and continue.
  Review ownership as well as final behavior; do not move an entire earlier fix
  into the last patch merely to make the comparison pass. Cancel and start with
  `--adopt-edits` if the original patch choice was wrong.
- To do more edit/build/test work after starting finish, run `mise run
  vendor:reopen -- <crate>`. It retains a replay backup, returns to the editing
  phase, and preserves current vendored edits. Run finish again after testing.
- After interruption, use status and the indicated continuation command. State
  records completed replay steps and pending patch publication, so continuation
  can recover when Git committed or some patch files were written before exit.
- `mise run vendor:cancel -- <crate>` preserves source edits and moves session
  data to the printed backup path. If patch publication had started, it restores
  the original patch files first. It does not discard unrelated recipe edits.
  Canceled and reopened backups can be removed after recovery is complete.

Do not edit the manifest or patch files during a session. Recipe changes stop
finish rather than being absorbed. Preserve and reconcile any concurrent edits.
Commands use a per-crate OS lock; only one command may mutate that session at a
time. Sessions are local to a worktree. Run session commands on the host; the Linux
runner copies the fully patched build tree but excludes host `.native` state.

If source edits predate a session, inspect their diff and establish that they
belong to the authorized fix. Then explicitly adopt them:

```sh
mise run vendor:start -- gpui_platform_linux x11-file-drop --adopt-edits
```

The recipe still defines the baseline. Adoption assigns the existing source delta
to the named patch; it does not accept unrelated changes or rewrite the recipe.
Use the same option after canceling if you need to retarget preserved edits.
Never adopt unexplained drift merely to make verification pass. Ask the user only
when the intended behavior or ownership of unrelated work cannot be established.

## Adding a patch or upgrading a crate

For a new independent fix, add a named empty patch file and its manifest entry at
the end of the series, then start a session targeting it. The empty patch changes
nothing until finish records the implementation. Insert earlier only when a later
patch needs that dependency. Document the reason and any upstream reference.

For an upgrade:

1. Obtain the new published archive and record its checksum and VCS metadata.
   Use the release archive, not a Git checkout. Packaging can change files.
2. Extract it into the new versioned vendor directory and update the manifest and
   Cargo override. Preserve the old recipe in a temporary directory while working.
   Start the new manifest entry with an empty patch list and verify the baseline.
3. For each old patch still needed, add a named empty patch and start its session.
   Apply the old patch to the new vendored tree, resolve conflicts, and finish to
   record the migrated fix. Follow the old dependency order; omit fixes supplied
   upstream. Validate the full result with the affected native tests. A clean
   textual patch application does not establish behavioral compatibility.
4. Update dependency versions and `Cargo.lock` as needed, remove the superseded
   source and patch files, update the provenance notes, and run `mise run verify`.
   Check both macOS and Linux for GPUI changes.

When upstream includes every required fix, remove the override, vendored source,
patches, and manifest entry, then validate the registry dependency instead.

## GPUI crates

Zed publishes GPUI to crates.io from its standalone `zed-industries/gpui`
repository. Huterm uses `gpui` 0.3.0, from revision
`531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`, whose crates pin each other
exactly. Only the five patched crates are vendored: `gpui`,
`gpui_platform_linux`, `gpui_platform_macos`, `gpui_platform_apple`, and
`gpui_renderer_wgpu`. The other GPUI crates, such as `gpui_platform`, resolve
from the registry. Each archive's `.cargo_vcs_info.json` records the revision
and crate path that `vendor:check` compares with the manifest. The registry
archive is the reproducible source of truth. All published files are retained;
Cargo's `.cargo-ok` extraction marker is omitted. Keep upstream formatting in
these directories.

Upstream supplies fixes that earlier Huterm patches carried: the buffered X11
event drain (zed#62081), app-owned macOS title-bar drags (zed#41839,
zed#60620), sharp zero-blur shadows in the wgpu renderer (zed#57685), the
borderless traffic-light guard, explicit application lifetime, a live X11 window
handle, a patched Taffy grid, explicit float literals, sprite sorting by atlas
texture rather than tile (zed#65814), a nil-screen guard in the macOS
maximized check, and bounds notifications when an X11 window manager changes
`_NET_WM_STATE` fullscreen without a geometry event (zed#65671).

## GPUI icon-font exception

GPUI's macOS (`gpui_platform_apple`) and Linux (`gpui_renderer_wgpu`) text
systems skip
any face without an `m` glyph when loading a family, except Segoe Fluent Icons,
and their fallback chains load through the same check. Huterm's bundled Symbols
Nerd Font has no `m`, so each crate's `nerd-font-symbols` patch adds it to that
exception: by full name on macOS and by PostScript name, `SymbolsNF`, on
Linux. Huterm never measures that face by `m`. Remove both patches, the vendored
crates, and their overrides when a reviewed release loads such a face as a
primary font; the native `renderer::symbols` test and `smoke:renderer` check it
on both platforms.

## GPUI X11 native file-drop correction

Huterm's `x11-file-drop` patch is restricted to X11 native file-drop sequencing
and complete URI-list decoding. Type negotiation selects `text/uri-list` wherever
it appears in inline offers or `XdndTypeList`; text-only offers are refused.
Native selection conversion uses a temporary requestor
window per drag. Late replies from canceled drags cannot be mistaken for a
new drag in the same Huterm window. No synthetic Pending/Submit event reaches
terminal mouse handlers before a valid Entered event. Invalid or truncated
native lists are refused as a whole. App-specific path quoting, paste admission,
and status feedback remain in Huterm.

Remove the patch once a reviewed GPUI release supplies equivalent native
sequencing, whole-payload validation, and stale-reply isolation. Rerun both
platforms' desktop integration smokes when removing it.

GPUI suppresses hitbox hover while the last input was a key press, and only
mouse and touch events end that state. Native file drags arrive as `FileDrop`
events without mouse events, so a drop after typing found no target and was
discarded. The `file-drop-pointer-modality` patch counts drag entry, movement,
and drop as pointer input. The integration smoke types a barrier key after
positioning the pointer and before each native drop, so it fails without it.

## GPUI window lifetime and native state

GPUI still calls `map_window()` even for `WindowOptions { show: false }`.
The `hidden-window-creation` patch gates that call on `show` and propagates
mapping errors. Quake addresses the exact window through GPUI's X11 handle.
GPUI 0.3.0 destroys the X11 window only when its platform window drops, so the
handle cannot outlive it and the former `x11-window-handle` patch is gone. The
native quake smoke checks an untouched hidden GPUI window before any hide
operation, then summons a real profile through the OS shortcut and reads its
native state. Upstream X11 window destruction no longer
stops the event loop; GPUI's `QuitMode` now decides instead, and Huterm selects
`QuitMode::Explicit` so its close/quit coordinator owns zero-window lifetime.
The native smoke proves that active global registrations retain a zero-window
process, and that final-window close without registrations still exits it.

GPUI's macOS display link and maximized check tolerate a nil `NSWindow.screen`
while an animated window is fully offscreen. The `macos-offscreen-screen` patch
reads backing scale from NSWindow, which retains the real scale without a
screen. A synthetic offscreen scale can
resize Metal's drawable at 2x while GPUI returns to 1x after moving onscreen.
The native quake smoke checks retained resize, drawable/viewport agreement, and
PTY geometry.

The `macos-offscreen-frame` patch adds a per-window `gpuiAllowsOffscreenFrame` opt-in
and `setGpuiAllowsOffscreenFrame:` setter. It defaults to false. Only opted-in windows
bypass `constrainFrameRect:toScreen:`; other windows retain AppKit constraints.
Huterm enables it throughout quake presentation and disables it on regular
conversion and retained-window cleanup. AppKit clamps intermediate top-edge
animation frames even with a zero borderless style mask. The native smoke checks
actual slide intermediates and restored constraints on regular conversion.

## GPUI synchronous window opening

GPUI 0.3.0's `App::open_window` returns a task that opens the window on a
later turn of the foreground executor, and fails if the app starts quitting
first. Its synchronous body, `App::open_window_sync`, is crate-private. The
`open-window-sync` patch makes it public with no other change, so every
Huterm window, including restored, Quake, Settings, and drag-preview windows,
still exists with its handle before the opening update returns. Huterm checks
quitting itself before opening a terminal window. Remove the patch once
Huterm settles the pending-open interleavings that issue #516 lists and
opens windows asynchronously; the window lifecycle tests and both platforms'
desktop smokes cover the call sites.

## GPUI frame source

GPUI 0.3.0 paces each macOS 14+ window with its view's `CADisplayLink`. The
`cv-display-link` patch makes `uses_view_frame_source` return false, so every
window joins the shared `CVDisplayLink` registry GPUI keeps for earlier
systems. On real hardware a view link that GPUI recreated as a quake window
became visible sometimes stayed unpaused with a frame pending and never fired,
so the quake smoke's echo after a canceled Quit timed out; `main` and a forced
`CVDisplayLink` passed. In virtual machines, GPUI's earlier
`CAMetalDisplayLink` source also stopped after a short burst while
`CVDisplayLink` kept ticking, which the former `vm-display-link` patch handled.
Upstream replaced that source with the view link for other reasons: it
scheduled drawables several frames ahead, needed manual display tracking, and
froze windows after sleep.

GPUI's `CVDisplayLink` registry has no demand pausing, so a visible idle window
takes every tick. The patch adds `DisplayLinkDemand`: a window leaves the
registry after `IDLE_TICKS_BEFORE_LEAVING` (30) ticks without a present or a
frame request. The next `schedule_frame` or frame-waker call queues a
main-queue task that rejoins the link and draws at once, because GPUI's frame
waker must not take the window lock. `step` ignores ticks the link queued
before the window left it; GPUI's dirty state survives, and the window rejoins
through that resume or through the occlusion, screen, or transaction-draw
restart. The tracker lives in `display_link_demand.rs`, which
`huterm-gpui`'s `gpui_display_link_demand` test compiles directly. The grace
period keeps keystroke latency at `main`'s level; leaving
after one idle tick cost about a frame.

Under `CVDisplayLink` pacing, presented drawables queue for vsync and
`nextDrawable` blocks the main thread for up to a frame, which delayed scroll
snapshot replies past `bench:scroll`'s budget. The `gpui_platform_apple`
`no-display-sync` patch turns off the layer's display sync, as proposed in
GPUI's issue tracker, so a drawable stays free. Composited windows still
update at vsync; direct-to-display presentation in native fullscreen may tear.

[Window presentation](../../docs/agents/window-presentation.md#quake-windows)
records the measurements. Apple deprecated `CVDisplayLink` in macOS 15. Drop
`cv-display-link` and `no-display-sync` together when `smoke:macos-quake` on
real hardware and CI's macOS smokes pass with upstream's view link, and the
idle, scroll, and output-latency benchmarks stay within `main`'s range.

## GPUI keybinding loading without an App

GPUI 0.3.0 resolves `secondary-` from the application's host OS, so
`KeyBinding::load` takes an `App`, and `KeyBinding::new` accepts only static
keystrokes. Huterm compiles keymaps without an `App`: the configuration
validator checks a candidate file off the main thread, and unit tests build
GPUI's `Keymap` matcher directly. The `keybinding-load-with-os` patch adds a
public `KeyBinding::load_with_os` that takes the keyboard mapper and
`OperatingSystem` explicitly and calls the same private loader as `load`.
Huterm passes `keymap::Platform::os()`, so a keymap compiled for one platform
resolves `secondary-` for that platform. Remove the patch if upstream exposes
an equivalent App-free constructor.

## GPUI held-key flag for keystroke interceptors

Settings' key recorder takes keys through an application keystroke
interceptor, but GPUI's `KeystrokeEvent` did not say whether a key-down was a
held key's repeat, so a held key recorded its repeats as a chord. The
`keystroke-held-flag` patch adds `KeystrokeEvent::is_held` and fills it from
the `KeyDownEvent` at the one interceptor call in
`Window::dispatch_key_event`. Keystroke observers, modifier-only keystrokes,
and every other construction site set it to `false`. macOS already sets
`KeyDownEvent::is_held` from `isARepeat`, and Wayland on GPUI's own repeat
timer.

GPUI's X11 client always reported `is_held: false`. Without XKB detectable
auto-repeat, which GPUI did not request, the server sends each repeat as a
release and a press with the same timestamp. The `x11-key-repeat` patch asks
for detectable auto-repeat once per connection, as GTK does, so a repeat
arrives as another press with no release before it, and tracks the keycodes
down (`linux/x11/key_repeat.rs`): a press of a key still down is held. Focus
leaving the window forgets every key, since its release may reach another
client. A server that refuses the flag leaves every press unheld. The flag
also stops the synthetic releases, so a held key's `KeyUp` arrives once, at
its real release, as on macOS. GPUI's event reducer drops a release that a
press of the same key follows within 20 ms, as a repeat's synthetic release;
with the flag granted, every release is real, so the patch skips that filter
there and a fast fresh press neither loses its `KeyUp` nor reads as held. A
server that refuses the flag keeps the filter. The reducer also held only the
batch's latest release, so a release that another followed, such as K's before
Control's, was lost; the patch delivers it, since only a press makes a release
synthetic. `huterm-gpui`'s
`gpui_x11_key_repeat` test compiles the tracker and the reducer's release
decision directly. An input method that consumes a release it
was forwarded leaves its key marked down until the key's next release, so
one fresh press of it reads as held.

Both patches are candidates to upstream to Zed's GPUI, which is the owner's
call. Drop each once a reviewed GPUI release reports the flag to
interceptors, and marks X11 repeats, equivalently; the key recorder tests in
`huterm-ui` and the Settings recorder tests fail without the first.

## GPUI accessibility window bounds on Linux

AccessKit's AT-SPI adapter turns node coordinates, which GPUI gives relative
to the window, into screen coordinates by adding the root window bounds it was
last given, and reports those bounds as the window frame's extents. GPUI's
Linux windows implement `a11y_update_window_bounds`, but core GPUI never
called it, so screen coordinates equaled window coordinates and the frame had
no extents. The core `a11y-window-bounds` patch calls it when assistive
technology activates the adapter, in the task that already refreshes the
window then, and in `Window::bounds_changed`, which every platform move and
resize reaches, while the adapter's active flag is set. It reads the flag
itself rather than the frame's copy, so a move between activation and the
next frame still reaches the adapter. X11 reads the bounds with a server
round trip, which windows skip while no assistive technology is connected.
macOS's implementation is empty; AppKit converts there.

The Linux `a11y-window-bounds` patch makes the bounds right. On X11 it asks
the server for the window's root origin through the existing
`get_root_position` helper, because GPUI's stored origin keeps
raw ConfigureNotify coordinates, which can be relative to the window
manager's frame (see
[window presentation](../../docs/agents/window-presentation.md#fullscreen)).
GPUI's own origin tracking is left unchanged, since fullscreen, Quake, and
restore code is written against it. X11 also reported the window's rectangle
minus its `_GTK_FRAME_EXTENTS` insets as the inner bounds, but GPUI's
coordinates start at the X window's origin with client-side decoration insets
inside it, so a window with a decoration shadow had every screen point off by
the inset; both bounds are now the X window's rectangle. Wayland has no global
position, so it reports the window's size at the origin: screen coordinates
stay the window's own, and the frame gets extents.

None of this runs on the test platform, whose window has no adapter. The
Linux GNOME VM's AT-SPI probe is the check: the terminal's screen extents
must be its window extents plus the window's screen origin, and the frame
must report extents, after moving and after resizing from the top-left
corner. Drop the core patch when a GPUI release calls the hook itself, and
the Linux patch when upstream reports equivalent bounds.

## macOS exclusive global shortcuts

`global-hotkey-0.9.0` is the published Apache-2.0 OR MIT crate, with one Carbon
registration flag changed to `kEventHotKeyExclusive`. Carbon's default permits
several applications to register the same shortcut and can accept registrations
that receive no events. Exclusive registration lets Huterm report conflicts and
retain the previous working configuration instead of claiming an unusable grab.

The archive SHA-256 is
`adda8c76a5139df3bae0eb0413c2cd746f66594e0bb66231a4daa0be3172da70`; its upstream
revision is `b4185ab2f37b62e4d1bd2b8410fcf93e338f55fc`. All other published files
are unchanged. Remove this patch when a reviewed release exposes exclusive
registration and Huterm selects it. The native quake smoke holds the shortcut
in a separate process and checks startup and reload rejection.

## portable-pty child descriptor limit

`portable-pty-0.9.0` is the published MIT crate from WezTerm's `pty` directory.
The archive SHA-256 is
`b4a596a2b3d2752d94f51fac2d4a96737b8705dddd311a32b9af47211f08671e`; its upstream
revision is `f8921727a11b9f8b073e8c24821d72fd41283500`. All other published
files are unchanged.

The `child-nofile-limit` patch adds a Unix-only `CommandBuilder::nofile_limit`
setter that stores an optional soft and hard `RLIMIT_NOFILE` pair, like the
existing `umask` field. The Unix `pre_exec` closure applies it with
`setrlimit` after `close_random_fds` and before the umask, and ignores failure,
as Ghostty does. This lets Huterm raise its own soft limit while children keep
the limit it started with; see
[the descriptor limits plan](../../docs/plans/descriptor-limits.md). The crate
exposes no safe pre-exec hook, and Huterm denies `unsafe_code`, so the
child-side call lives here. `pty::tests::child_starts_with_the_configured_open_file_limit`
in huterm-core checks the child's soft limit. Remove the patch when a reviewed
release offers an equivalent option.

## Native keyboard identity

The `native-key-identity` patches in `gpui`, `gpui_platform_macos`, and
`gpui_platform_linux` retain layout characters, held Shift, and the physical
US key for Huterm's Kitty encoder. Core GPUI carries an optional plain
`KeyIdentity` on `KeyDownEvent` and interceptor `KeystrokeEvent`, leaving
`Keystroke` equality
unchanged. Synthetic, IME-only, and replay events can omit it. macOS reads the
native keyCode and Unicode layout; Linux reads active XKB layout levels and
evdev physical codes before shortcut normalization. Pure helper tests compile
both platforms' physical maps on either host; native input smokes exercise the
real event paths. Drop each patch when a reviewed GPUI release exposes and
populates equivalent identity without changing binding equality. Rerun both
platforms' input smokes when removing them.

## AccessKit macOS terminal text

`accesskit_macos-0.26.3` is the published MIT OR Apache-2.0 crate from
AccessKit's `platforms/macos` directory, the version GPUI 0.3.0 resolves. The
archive SHA-256 is
`ce02dc63b43f0c9296af9ac946312a2dc8814427d7a64d2d600971dac55b6076`; its
upstream revision is `c88605b96d04431f9c3c792464a0f2f253480e94`. All other
published files are unchanged. Huterm's terminal node is a `Role::Terminal`
whose text runs are the displayed rows (see the terminal accessibility rules
in [the desktop client guide](../../docs/agents/desktop-client.md#terminal-accessibility)).
Three patches complete what assistive technology needs from it:

- `visible-character-range`: `accessibilityVisibleCharacterRange` returns the
  document range of a node that supports text ranges, and the selector is
  allowed for it. The terminal's document is the displayed grid, so all of it
  is visible.
- `caret-frame`: while the selection is collapsed, `accessibilityFrameForRange:`
  for a zero-length range at it returns the bounds of the node's `Role::Caret`
  child, through the usual `to_ns_rect` conversion, when it has one. Upstream
  answers a zero-width rectangle that `NSIsEmptyRect` rejects, so clients that
  place UI at the caret found nothing. A selection with extent has no insertion
  point, and the caret can be rows from its focus, so it keeps AccessKit's
  answer, as does every other range and every node without a caret child.
- `terminal-selection-with-text`: for a `Role::Terminal` node, a text change
  posts one `AXValueChanged`, whether its runs or its own value changed, then
  `AXSelectedTextChanged` when it has a selection, as Terminal.app and iTerm2
  do; a change to the caret child's bounds posts `AXSelectedTextChanged` too.
  A collapsed caret keeps its raw run position while earlier rows change, so
  its UTF-16 offset moves without a selection change. Upstream also posted a
  second `AXValueChanged` from the node's own value. No path posts
  `AXLayoutChanged`. Other roles keep upstream behavior.

The crate's behavior needs AppKit, so `smoke:macos-accessibility` is its check
(see [the smokes guide](../../docs/agents/desktop-smokes.md#accessibility-smoke)).
Propose the patches upstream once confirmed, and drop each when a reviewed
release, or a GPUI release that moves to a newer AccessKit, supplies the
behavior; a GPUI release that bumps AccessKit needs this vendoring revisited.
