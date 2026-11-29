# Named servers and desktop attachment

Status: approved. Plans [issue #45][issue-45] (parent [#18][issue-18]) and
the server half of [#21][issue-21].

Server mode moves the runtime that owns PTYs into a background process, so
terminals keep running when every desktop window closes and when the GUI
quits. Each named server is its own process with its own socket and saved
state. The desktop attaches to one over the [runtime IPC](runtime-ipc.md)
contract, which [#44][issue-44] implemented, and a menu bar or tray helper
shows and controls running servers. Embedded mode stays the default and
opens no endpoint.

This plan covers the daemon and its lifecycle, the desktop's runtime
interface with an embedded and a remote implementation, the server-mode
window flows (New Window, close, Quit, reconnect), restore in server mode,
moves across GUI processes, the server half of #21, and the menu bar
helper. It adds `huterm server` subcommands to the
[command-line entry point](huterm-cli.md) that [#350][issue-350] shipped.
The rest of the CLI is [#46][issue-46].

## Decisions settled with the maintainer

The maintainer agreed to these on 2026-11-29, and the plan below follows
them.

1. **Menu bar item.** A separate helper process that is an IPC client
   (`huterm-tray`), not the daemon or the GUI. It manages every server
   side by side, each through its own socket: their state, sessions,
   start, stop, and windows.
2. **When the helper runs.** The GUI starts it in server mode ("Show
   server in menu bar", default on); "Start server at login" (default off)
   runs it at login and starts the configured server, restoring its saved
   sessions. `huterm server start` from a shell does not start it, but a
   running helper shows every server however it started.
3. **Supervision.** No supervisor restarts a crashed daemon. Clients show
   the stopped state with Restart Server, which restores the last
   checkpoint.
4. **Closing the last window of a session.** Prompt with Detach (default),
   Terminate Session, and Cancel, plus "Always detach when closing the
   last window".
5. **Stopping a server.** Stop is Quit for the server: confirm running
   jobs, save, end every terminal, and restore at the next start. An empty
   server stays up until stopped.
6. **Runtime policy on the server.** The daemon reads the same
   configuration file and owns spawn defaults, the environment base,
   launch directories, scrollback, session numbering, and `close_on_exit`;
   spawn requests carry intent.
7. **One operation, one request.** Compound desktop operations move into
   a shared host crate and become one wire request each, so both modes are
   atomic and share code.
8. **One server per GUI process.** Several servers in one GUI process and
   drags between GUI processes are follow-ups; moves by command already
   cross processes, and a second GUI launch forwards to the running one.
9. **Turning server mode on** applies at the next launch, and the first
   server start restores the embedded saved state.
10. **Linux tray binding.** `ksni` under a cargo-deny license exception
    scoped to that crate (it is `Unlicense`, which the allow list lacks),
    rather than a hand-written StatusNotifierItem and dbusmenu over `zbus`.
11. **Starting a running server fails.** `huterm server start` on a socket
    a server already serves fails with "already running" and exits 1.
    Clients that start a server on demand (the GUI, the helper) treat a
    running server as success.
12. **A server is chosen by name.** Side-by-side servers each take a name
    (`--server work`, or `[server] name` in the GUI's configuration), which
    gives each its own socket in the socket directory and its own state
    directory. Server commands take no arbitrary socket path, so the helper
    finds every server by watching one directory. An explicit `--socket`
    path, with the registration it would need, can be added later without
    breaking anything.

## Current state

Observed on `main` at `87c3e3bb`:

- `huterm-server` serves a `Mux` over the wire contract.
  `Server::new(mux, offer, config)` holds the shared runtime, and
  `Listener::bind(server, socket)` accepts on a Unix socket, checks each
  peer's user ID, and serves up to 64 connections. `Listener::shutdown`
  closes every connection and removes its socket file only while its
  device, inode, and change time still match the file it bound. Nothing
  hosts a `Server` outside tests and benchmarks.
- `huterm-client`'s `native::Client` runs the sans-IO `ClientSession` over
  a socket. Requests, terminal subscriptions, input, scroll, and host
  effects are async calls on `ClientHandle`; the hierarchy projection,
  viewer updates, and connection changes arrive as `ClientEvent`s.
  `ClientHandle::reconnect` takes a new stream; the transport never
  reconnects on its own. Nothing in the desktop uses it.
- `huterm-socket` resolves `<dir>/<name>` (explicit path,
  `HUTERM_SOCKET_DIR`, `$XDG_RUNTIME_DIR/huterm`, else
  `/tmp/huterm-<uid>`), checks that the directory is private, binds with
  mode `0600`, and checks peer credentials on both ends. `bind` fails on an
  existing socket file; stale-socket handling was left to #45.
- `Welcome` carries the server incarnation, a stable `ServerId`, the host
  name, the socket name, the build version, and the process ID. Spawn
  requests (`OpenTab`, `SplitPane`, `CreateWorkspaceWithTab`) carry a whole
  `TerminalCommand` that the client fills: program, arguments, working
  directory, environment, shell integration, grid, cell size, presentation,
  scrollback, and compression. No request stops a server or reports its
  status. `CloseRequest::Application` exists.
- Minor version 0 of the wire contract is unreleased until a server ships
  (core runtime guide, "The wire contract"), so #45 may still change its
  records without a minor version.
- [#350][issue-350] split the executables. `huterm` is a headless binary
  from the `huterm-cli` crate (clap 4 derive, no GPUI, `libSystem`-only
  linkage on macOS and C-runtime-only on Linux, all checked), and the
  desktop is `huterm-gui`, beside it in `Contents/MacOS/`, Linux `bin/`,
  and `target/<profile>/`. `huterm` with no arguments replaces itself with
  `huterm-gui`; the GUI parses no arguments. `huterm-cli` may link
  `huterm-client`, `huterm-server`, and `huterm-core`. A standalone CLI
  download per platform carries only `huterm`, `LICENSE`, and
  `licenses.json`.
- Core finds shell integration resources relative to its executable
  (`shell_integration::resources`): `Contents/Resources` on macOS, else
  `../share/huterm`, else a development `assets` directory.
- `huterm-state` keeps each socket scope's saved state under
  `$XDG_STATE_HOME/huterm/sockets/<name>/`: `lock` (held with `flock` for
  the process lifetime), `runtime.json`, `desktop.json`, and the
  `restore-attempt` marker. The [session restore plan](session-restore.md)
  reserves that lock for the daemon too, so an embedded desktop and a
  server for one name exclude each other, and gives a server-mode GUI a
  separate `desktop.lock`.
- The desktop owns persistence (`windows/persistence.rs`), checkpoint
  debouncing (`windows/checkpoints.rs`), and the restore bootstrap
  (`windows/restore.rs`), which spawns every saved terminal on a worker and
  calls `Mux::restore`. Spawn commands, scrollback, shell integration, and
  `close_on_exit` come from the desktop's configuration.
- `DesktopRuntime` (`crates/huterm-gpui/src/desktop/windows.rs:395`) holds
  the `Mux`, the process-wide host-effect budget, the teardown gate,
  persistence, and the restore worker. About 30 methods across
  `windows.rs` and seven `impl` blocks in `windows/` run on background
  workers, plus about 20 call sites that lock the `Mux` directly
  (`cross_window.rs`, `session_switch.rs`, `restore.rs`,
  `checkpoints.rs`, `hidden_workspaces.rs`, `session_control.rs`).
  `maybe_exit` captures under the `Mux` lock on the UI thread
  (`windows.rs:2685`); Quit's `terminate_with_windows` runs synchronously
  in `on_app_quit`.
- Several desktop operations run as one sequence under one `Mux` lock and
  roll back on failure: opening a new window's session, workspace, tab,
  and attachment (`open_tab_locked`); a session switch, its follow-up, and
  a fresh attach (`session_switch.rs`); tear-off and put-back
  (`cross_window.rs`); and spawn cleanup (`cleanup_spawn`). The wire has
  only their primitive steps.
- `TerminalView` (`desktop.rs:441`) holds a core `TerminalViewer` and
  calls it for polling, wakes, snapshots, selection, input, focus,
  geometry, presentation, history, and host effects. Input refused with
  `RuntimeError::Busy` retries on a timer (`input_queue.rs`).
- Wire gaps beyond those composites: the viewer-free status feed behind
  workspace status dots (`subscribe_status`, `terminal_statuses`,
  `exited_sessions`), a workspace's remembered directory, automatic
  session numbering, runtime capture and restore, and shutdown.
- Viewer gaps: [#207][issue-207]'s `set_sizing_policy`,
  `set_manual_size`, and `clear_manual_size`, and
  [#373][issue-373]'s tracked selections (`track_selection`,
  `request_tracked_selection`, and the placement each snapshot carries),
  have no wire form. The [runtime IPC plan](runtime-ipc.md) and the
  [selection reflow plan](selection-reflow.md) leave both to #45, so a
  remote view today clears its selection on output and cannot set a size.
- Spawn defaults come from one builder, `shell_command`
  (`desktop.rs:4948`): `$SHELL` with `-l` on macOS, `TERM` from
  `terminal.term` (`auto` by default since #484) and a `TERMINFO_DIRS`
  that points into the app bundle (`terminfo.rs`), locale for a packaged
  macOS app, shell integration, scrollback, the home directory on macOS or
  the current directory on Linux, and an inherited directory under
  `terminal.new_tab_directory`. `close_on_exit` is coordinated across
  windows by `windows/exit_closes.rs`.
- `huterm-config` rejects unknown keys and sections, so a build reading a
  newer build's configuration falls back to defaults and reports an error.
- macOS packaging builds `huterm-gui` (the bundle's main executable) and
  `huterm` into `Huterm.app` through cargo-packager with a minimum of
  macOS 14. Linux ships a tarball and an AppImage with the same `bin/`
  payload.

## Scope

In scope:

- The daemon: `huterm server start`, `stop`, `status`, and `list`, the
  `default` name, startup locking, stale sockets, concurrent starts,
  daemonizing, signals, logging, and explicit shutdown.
- Runtime policy owned by the server: spawn defaults, launch directories
  for server spawns, scrollback, and `close_on_exit`.
- Wire additions to minor version 0 that these need.
- The desktop's runtime operations behind one interface with an embedded
  and a remote implementation.
- Desktop server mode: the setting, attaching at launch, the New Window
  session picker, the close prompt, Quit that detaches, Stop Server,
  reconnect, and the disconnected state.
- Persistence in server mode: the daemon owns `runtime.json`; each GUI
  owns its layout; the three restore cases from the session restore plan.
- Moves across GUI processes on one server, and refusal across servers.
- The server half of #21.
- A menu bar helper on macOS and a tray helper on Linux desktops that show
  status notifier items.

Out of scope, with owners:

| Deferred | Owner |
| --- | --- |
| Live handover of PTYs to a newer server version | [#394][issue-394] |
| CLI commands beyond `huterm server`: output, queries, `attach` | [#46][issue-46] |
| Browser gateway | [#133][issue-133] |
| TUI client | [#48][issue-48] |
| Remote (other machine) attachment | [#19][issue-19], [#49][issue-49] |
| One GUI process showing windows from several servers | Follow-up (see decisions) |
| Drag and drop between windows of different GUI processes | Follow-up (see decisions) |

## Principles

- **One daemon, one code path.** However a server starts (the GUI, the
  helper at login, `huterm server start` in a shell, an ssh session), the
  same `huterm server run` process owns the PTYs. It has no UI.
- **Every interface is a client.** The desktop, the helper, and the CLI
  reach a server only through the wire contract and `huterm-client`.
  Nothing outside the daemon holds a `Mux`.
- **The server owns runtime policy; clients own views.** What a terminal
  runs, where it starts, how much history it keeps, and when an exited
  tab closes are decided once, by the server. Windows, presentation, and
  layout belong to each client.
- **Deterministic startup.** Locks, not timing, decide which of two
  concurrent starts serves a name, and a readiness pipe, not polling,
  tells a launcher when the server listens.
- **Embedded mode is unchanged.** It keeps its in-process calls, opens no
  listener, and stays the default.

## Shape

```text
   Huterm.app/Contents/MacOS, Linux bin/
   +----------------------+  +------------------------+  +-----------------+
   | GUI (huterm-gui)     |  | menu bar helper        |  | CLI (huterm)    |
   | huterm-gpui          |  | (huterm-tray)          |  | huterm server … |
   |  RuntimeBackend:     |  |  status, sessions,     |  |  start, stop,   |
   |   Embedded | Remote  |  |  open, detach, stop    |  |  status, list   |
   +----------+-----------+  +-----------+------------+  +--------+--------+
              |  huterm-client over huterm-socket (Unix socket, same uid)
              v                          v                        v
   +---------------------------------------------------------------------+
   | daemon: huterm server run --name <name>   (the headless CLI binary)  |
   |  huterm-daemon: locks, readiness, signals, log, persistence writer   |
   |  huterm-host:   Mux, spawn policy, restore, close_on_exit            |
   |  huterm-server: Listener, connections                                |
   +---------------------------------------------------------------------+
     $XDG_STATE_HOME/huterm/sockets/<name>/   runtime.json, desktop.json,
                                              lock, desktop.lock, server.log
     <socket dir>/<name>, <name>.lock
```

In embedded mode the GUI holds `huterm-host` in process and calls it
through the same `RuntimeBackend`, with no socket.

## Decisions

### Crates and binaries

- **`huterm-host`** (new) holds what owns a runtime, whichever process it
  lives in: the `Mux`, spawn policy from configuration, the restore
  bootstrap (spawn saved terminals off the lock, then `Mux::restore`),
  runtime capture for checkpoints, and runtime-owned `close_on_exit`. It
  moves these out of `huterm-gpui`, which today mixes them with window
  code. It depends on `huterm-core`, `huterm-protocol`, `huterm-config`,
  and `huterm-state`, and never on GPUI, which `mise run architecture`
  checks. The embedded desktop and the daemon both use it, so restore and
  spawn behave the same in both modes.
- **`huterm-daemon`** (new) is the server process: argument handling for
  `huterm server run`, scope and socket locks, the readiness pipe,
  daemonizing, signals, the log, the `runtime.json` writer, idle exit
  rules, and serving `huterm-host`'s `Mux` through `huterm-server`. No
  GPUI dependency, checked by the architecture gate.
- **The daemon is the headless `huterm` binary.** `huterm server run` is
  a hidden subcommand of #350's CLI, so the daemon is the same bytes inside
  the app, in the Linux packages, and in the standalone download, and a
  headless machine or an ssh session can host a server with no GUI
  installed. `huterm-cli` gains a dependency on `huterm-daemon`, which
  brings core and the Ghostty engine; both are statically linked, so the
  CLI's linkage checks (`libSystem` only on macOS, C runtime only on
  Linux) must keep passing, and slice 5 records the binary's new size and
  `huterm --version`'s startup time. `server run` calls
  `huterm_core::raise_open_file_limit()` first, as every binary that hosts
  terminals must. A separate `huterm-server` executable was rejected: it
  would be a third signed, notarized, and packaged binary with the same
  dependencies as the CLI.
- **`huterm-tray`** (new) is the menu bar and tray helper, its own
  executable, a client that depends on `huterm-client`, `huterm-socket`,
  and a platform status item binding, never on core or GPUI (architecture
  gate). It cannot be a CLI subcommand: AppKit would break the CLI's
  `libSystem`-only linkage, and a status item needs a desktop session. On
  macOS it is the executable of a nested helper bundle (see "Server
  control in the menu bar"); on Linux it is `bin/huterm-tray`, and
  `huterm tray` replaces itself with it as bare `huterm` does with
  `huterm-gui`, so an AppImage can start it as `$APPIMAGE tray`.
- **Finding siblings.** The GUI and the helper start servers with the
  `huterm` beside the GUI's canonicalized path (the helper bundle uses
  `../../../../MacOS/huterm`), or `$APPIMAGE` inside an AppImage, so a
  server always runs the build that shipped with them.

### Names, paths, and what a name owns

- A server name follows the socket grammar,
  `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`, and defaults to `default`. Every
  command takes `--server <name>`; `HUTERM_SERVER` sets the default for a
  shell.
- Each name owns one socket (`<socket dir>/<name>`), one state directory
  (`$XDG_STATE_HOME/huterm/sockets/<name>/`), and one process. Two names
  never share any of them, so two servers keep isolated processes and
  state.
- Terminals a server spawns get `HUTERM_SERVER=<name>` and
  `HUTERM_SOCKET=<path>`, so `huterm` run inside one of its terminals talks
  to the server that owns it, as `$TMUX` does for tmux. An embedded
  runtime sets neither.
- The daemon writes its log to `sockets/<name>/server.log`, truncated at
  start and capped at 1 MiB, with the previous run kept as
  `server.log.1`.

### Starting a server

`huterm server start [--server <name>] [--foreground]` and every client
that starts a server on demand (the GUI, the helper) run one routine,
`ensure_server(name)` in `huterm-daemon`'s small launcher module:

1. Connect and handshake. Success means the server runs; done.
2. Otherwise spawn `huterm server run --name <name> --ready-fd <n>`
   detached: a new session (`setsid`), standard input from `/dev/null`,
   output to the log, the working directory `$HOME`, and the write end of
   a pipe as the readiness descriptor. The launcher reaps nothing it does
   not wait for: the spawned process forks once more and its parent exits
   right after, so the daemon is never the GUI's child.
3. Read the pipe until it closes or the startup deadline (10 s, covering
   restore) passes. The daemon writes one line: `ready`, or
   `held <reason>` when another process owns the name, or `error <text>`.
   `ready` and `held` by a server both mean connect again; `held` by an
   embedded desktop and `error` are reported to the user.

The daemon claims a name in this order, and only the first step may wait:

1. Take `flock(LOCK_EX | LOCK_NB)` on `<socket dir>/<name>.lock`. Failure
   means another server owns this socket path: write `held server` and
   exit 0.
2. Take `flock(LOCK_EX | LOCK_NB)` on the state directory's `lock`.
   Failure means an embedded desktop or a server with another socket
   directory owns this state: read the owner record (below), write
   `held embedded <pid>` or `held server <pid>`, and exit with an error.
3. With both locks held, no live server can be listening at the path, so
   any socket file there is stale: remove it, then `bind` and listen. This
   is what makes stale sockets deterministic, and it also closes the
   window #44 left open, where a stopping listener's check-then-remove
   could race a successor.
4. Write the owner record, restore (see "Persistence and restore"), and
   only then write `ready`, so the first client sees restored sessions.

The owner record, `owner.json` in the state directory, holds the process
ID, its start time, the mode (`embedded` or `server`), the build version,
and the socket path. The lock holder writes it atomically after taking
the lock; embedded desktops write it too. Readers trust it only while
that process ID is alive with that start time. Readers never probe a lock
with `flock`, because a probe that takes the lock for an instant makes a
starting process fail to take it.

Two concurrent starts therefore give one server and one `held server`.
A start while the name is held by an embedded desktop fails with a clear
message (see "Embedded mode").

`ensure_server` treats a running server as success, so the GUI and the
helper can call it whenever they need a server, and two concurrent calls
both connect to the winner. `huterm server start` asks for a new server,
so when step 1 finds one listening, or the daemon reports `held server`,
it prints `huterm: server default is already running (pid 4242)` and
exits 1. Of two concurrent `huterm server start` commands for one name,
one succeeds and the other reports the server already running.

`--foreground` runs the same `huterm server run` in the calling terminal
without detaching, logging to standard error, for debugging and service
managers. When the socket lock is held it prints the same "already
running" message and exits 1.

Linux AppImages: a launcher running from an AppImage spawns `$APPIMAGE
server run …`, not the executable inside the mount, because the mount
disappears when the launching AppImage's runtime exits. The daemon then
has its own runtime and mount. The handover spike reached the same rule
for #394.

### The daemon process

- **Signals.** `SIGTERM` and `SIGINT` stop the server as `huterm server
  stop --force` does (below): no consent, a final save, then terminal
  shutdown. `SIGHUP` is ignored, because the daemon has no controlling
  terminal and a stray hangup must not end every shell. `SIGPIPE` is
  ignored, as writes report `EPIPE`.
- **No supervisor.** Nothing restarts a crashed daemon automatically.
  Checkpoints keep its last state, and the next `ensure_server`, from the
  GUI's Restart Server button, the helper, or the CLI, restores it. The
  `restore-attempt` marker stops a restore crash loop as it does in
  embedded mode. launchd agents and systemd user units are not used: a
  supervisor that restarts on crash would also have to tell a crash from
  `huterm server stop`, and on macOS the job would become the shells'
  responsible process for privacy prompts, which differs from launching
  Huterm.app (see "Risks").
- **Idle.** A running server with no sessions and no clients stays up
  until stopped. It costs no wakeups, and an empty server the user
  started on purpose disappearing would be surprising. `huterm server
  stop` and logging out end it.
- **Threads.** The daemon's main thread waits on the signal pipe and the
  listener; connection, worker, and terminal threads are as in #44.

### Stopping a server

Stopping is Quit for a server: it saves the restore set, then ends every
terminal and exits. The next start restores the sessions with fresh
shells when `restore_sessions` is on.

1. The client sends `PrepareClose(Application)` and gets a ticket with the
   job assessment across every session, viewed or not.
2. If the assessment needs consent, the client asks: the CLI lists the
   jobs and asks on a terminal, or refuses without `--force` when standard
   input is not a terminal; the GUI and the helper show a confirmation
   naming the jobs and the number of windows attached from other clients.
3. The client sends the new `StopServer { ticket }`. The server validates
   the ticket as `CommitClose` does (revision, evidence, age), so a job
   that started after the prompt makes it stale and the client asks again.
4. The server sends `ServerStopping` to every connection, takes the final
   capture and writes it, closes every terminal and reaps its children,
   shuts the listener down (removing its socket file), releases the locks,
   and exits 0.

`huterm server stop --force` skips steps 1 and 2 with a
`StopServer { ticket: None }` that the server accepts only from a
command-line client. A client that sees `ServerStopping` knows the
disconnect that follows was a stop, not a crash.

### Status and listing

- `huterm server status [--server <name>] [--json]` connects and prints
  the name, socket path, state directory, process ID, build and protocol
  versions, incarnation, uptime, sessions, terminals, connected clients by
  kind, persistence state, and the last configuration error. With no
  server it reports `stopped`, or `embedded (pid N)` from the owner
  record. It exits 0 when the server runs and 1 otherwise, printing the
  state to standard output either way, so scripts can test it. The values
  come from `Welcome` plus a new `ServerStatus` query.
- `huterm server list` lists every name that has a socket or a state
  directory, with its state: running, stopped with saved sessions,
  stopped, or embedded. It never starts a server.
- Commands follow the conventions #350 set and `huterm ssh-cache` (#484)
  applied: a `Server(commands::server::Action)` variant marked
  `#[command(subcommand)]`, whose `Action` enum holds `Start`, `Stop`,
  `Status`, `List`, and the hidden `Run`, in
  `crates/huterm-cli/src/commands/server.rs` (with a `server/` directory
  for its submodules), dispatched from `run` to
  `commands::server::run(action)`. `server` is parsed by clap, not a raw
  wrapper like `ssh` and `sudo`. Help and `--version` go to standard
  output with status 0, usage errors from clap exit 2, and failures print
  `huterm: <message>` and exit 1. No server command starts the GUI.

### Embedded mode rejects external control

Embedded mode opens no socket and keeps the state lock. A client that
finds no socket reads the owner record and, when an embedded desktop owns
the name, says so: "Huterm is running this session set in embedded mode
(pid 4242). Turn on server mode in Settings, then restart Huterm, to
control it from other clients." `huterm server start` on that name fails
the same way. Nothing in embedded mode listens, so there is nothing else
to refuse.

### Runtime policy moves to the server

Configuration that decides what a terminal runs is runtime policy. With
several clients, each with its own configuration and version, only the
server can apply it consistently.

- **Spawn requests carry intent, not a command.** Minor version 0's
  `OpenTab`, `SplitPane`, and `CreateWorkspaceWithTab` change from a
  whole `TerminalCommand` to a `Launch`: an optional program with
  arguments and environment overrides (for explicit launches), a
  directory (`Default`, `Path`, or `Inherit(TerminalId)`), and the view
  facts only a client knows: grid, cell size, and initial presentation.
  The server fills the rest from its configuration and environment: the
  shell and its arguments, shell integration and its feature bits
  (including #484's `ssh_env`, `ssh_terminfo`, and `sudo`), `TERM` and
  `TERMINFO_DIRS` from `terminal.term` (`auto` picks `xterm-huterm` when
  an entry exists in the system directories or the server's own bundle),
  the packaged-macOS locale, scrollback, and compression.
  `shell_command`'s runtime half moves into `huterm-host`; its view half
  (grid, cell size, presentation) stays in the desktop.
- **Launch directories.** `Inherit(terminal)` resolves on the server from
  that terminal's directory candidates under `terminal.new_tab_directory`,
  as the desktop does today, falling back to the workspace's remembered
  directory when the workspace shows no tab, and
  `usable_launch_directory` checks the server's file system, falling back
  to the home directory. The server reports a fallback in the spawn's
  result so the client can show its notice. This is the "directory
  fill-in for server spawns" the restore plan left to #45, and it keeps
  remote clients ([#49][issue-49]) correct later, because only the server
  can see its file system.
- **The environment.** The server's own environment is the base for every
  terminal it spawns, as tmux's global environment is. A server started
  by the GUI inherits the GUI's environment, so in the common case nothing
  changes. Importing variables from attaching clients, as tmux's
  `update-environment` does, is not part of #45.
- **`close_on_exit`.** The server applies it: when a root shell exits and
  the policy is on, `huterm-host` closes the tab itself, as one actor, under
  the same revision check as any close, so a client's confirmation that
  shows over that tab goes stale instead of committing against a missing
  tab. This satisfies the constraint #22 set and the session close plan
  recorded. Embedded mode moves to the same host path, which removes the
  desktop's per-window exit-close coordination (`windows/exit_closes.rs`).
- **Resources.** The daemon finds terminfo and shell integration beside
  its own executable, as core already does: `Contents/Resources` in the
  app, `share/huterm` in the Linux packages. The standalone CLI download
  has neither. A server it hosts runs shells without integration, so the
  `ssh` and `sudo` wrappers are absent too, and under `term = "auto"` it
  uses `xterm-huterm` only when the system terminfo directories have the
  entry, else `xterm-256color`. It reports both through `ServerStatus`.
  Shipping those resources in the standalone archives is a follow-up.
- **Session numbering.** `[general] session_numbering` becomes the
  server's setting; the desktop stops calling `set_automatic_numbering`
  in server mode.
- **Scrollback.** The server applies the configured limit and compression
  to new terminals and, on a configuration reload, to existing ones, as
  the desktop does today. In server mode the desktop stops sending
  `SetScrollback` on reload. The request stays for explicit per-terminal
  changes.

### Configuration in the daemon

The daemon reads the same configuration file as the GUI and watches it
when `watch_config` is on. It reads only the sections it owns
(`[terminal]` launch, history, `new_tab_directory`, and `close_on_exit`
settings, `[shell_integration]`, and `[general]` `restore_sessions`,
`session_numbering`, and `watch_config`) and ignores every other section
and key, so an older daemon keeps working with a configuration a newer GUI
wrote. An
invalid value in a section it owns keeps the last good settings, is logged,
and is reported through `ServerStatus`, which the GUI shows as a notice and
the helper as a warning.

### Wire additions in minor version 0

| Addition | Kind | Purpose |
| --- | --- | --- |
| `Launch` in place of `TerminalCommand` in spawn requests | Changed records | Server-owned spawn policy |
| Spawn results gain the directory fallback | Appended field | Fallback notice |
| `ErrorCode::SpawnFailed`, for core's `Spawn` and `Pty` errors, which now map to `Internal` | New error code | Tell a shell that could not start from a server fault |
| `ServerStatus` | Query | `huterm server status`, helper, GUI notices |
| `StopServer { ticket: Option<CloseTicketId> }` | Mutation | Explicit stop |
| `ServerStopping` | Server message, control lane | Tell a stop from a crash |
| `OpenWindow { session: Option<SessionId> }` | Mutation | Route "open a window" to a desktop client (see below) |
| `OpenWindowRequested { request, session }` and its result | Server message and client answer | The routed half of `OpenWindow` |
| `RegisterWindowHost` | Mutation | A desktop connection offers to open windows |
| One request per compound desktop operation (open a window's session, switch session, follow-up, attach fresh, tear-off, put-back, spawn cleanup) | Mutations | Atomic in both modes (see "The desktop's runtime interface") |
| `SubscribeStatus` and `StatusChanged` | Query and server message | Viewer-free status: workspace dots, exited sessions, the helper |
| `DetachAll { client_kind }` | Mutation | The helper's Detach All Windows |
| `SetSizingPolicy`, `SetManualSize`, `ClearManualSize` | Viewer requests | [#207][issue-207]'s sizing for remote views |
| `TrackSelection` and `RequestTrackedSelection`, and the selection placement appended to terminal updates | Viewer requests and appended field | [#373][issue-373]'s selections that follow their text |

Each lands with golden vectors and the codec's usual exhaustive
destructuring. Because minor 0 has not shipped, the existing vectors for
spawn requests change once, in the slice that changes them.

`OpenWindow` lets the helper, a second GUI launch, and later the CLI ask
the GUI already attached to a server to open a window, on both platforms,
without a URL scheme or D-Bus activation. The server forwards it to the
most recently active connection that registered as a window host, which
opens a window on that session (or the session picker for `None`) and
answers. A request may wait up to a deadline for a window host to
register, so a caller that just launched the GUI can send it at once;
past the deadline the result is `NoWindowHost`. The GUI parses no
arguments ([#350][issue-350]), so a caller that launches it for a server
other than the configured one sets `HUTERM_SERVER` in its environment
(`open -n --env` on macOS) and then sends `OpenWindow`.

### The desktop's runtime interface

The desktop reaches a runtime through three handles, each an enum with an
`Embedded` and a `Remote` variant. Window code holds the handles and never
names `Mux`, `TerminalViewer`, or `ClientHandle`.

| Handle | Embedded | Remote | Replaces |
| --- | --- | --- | --- |
| `RuntimeBackend` | `Arc<Host>`; each operation runs on a background worker under the `Mux` lock | `ClientHandle`; each operation is one `request` | `DesktopRuntime`'s `Mux` and every direct `lock()` |
| `ViewerHandle` | `TerminalViewer` | A remote viewer over `subscribe_terminal`, `send_input`, `scroll`, `view`, and the effect queue | `TerminalView`'s `TerminalViewer` |
| `RuntimeFeeds` | `HierarchySubscription` and the status feed | `ClientEvent::Hierarchy` and a new status feed | `projection.rs`'s subscription and `start_status_feed` |

An enum, not a trait object, because there are exactly two
implementations, both in this repository, and the async operations would
otherwise need boxed futures. A third implementation, such as a browser
presentation layer, is [#132][issue-132]'s to design.

**One desktop operation, one runtime operation.** Every compound sequence
the desktop now runs under one lock (opening a window, switching
sessions and its follow-up, a fresh attach, tear-off and put-back, spawn
cleanup, renaming a workspace's session) moves into `huterm-host` as one
operation over `&mut Mux`, and the wire gains one request per operation,
which the server runs through the same host function. Both modes are then
atomic, run the same code, and roll back in one place, and a disconnect
can only leave an operation done or not done. The contract harness covers
each new request in process and over IPC.

Rejected: keeping the wire primitive and having the remote backend issue
each step as its own request with client-driven rollback. Another client
could interleave between steps, a disconnect mid-sequence would leave an
orphaned empty session or attachment that only cleanup work removes, and
the embedded and remote paths would differ in exactly the code that races
with Quit. Also rejected: running embedded mode through an in-process
server over a socket pair, which #44 settled against (embedded mode never
serializes) and which doubles keystroke-echo latency (36 us to 71 us in
`bench:ipc`).

**Errors.** Both backends report failures as the wire's `ErrorCode` plus
the committed position, which the embedded backend derives through the
same mapping the server uses (`runtime::error_code`, which moves into
`huterm-host`). Window code matches on one vocabulary (`StaleClose`,
`ConfirmationRequired`, `StaleTarget`, `Busy`, `OutcomeUnknown`,
`Disconnected`, and the rest), and `Disconnected` and `OutcomeUnknown`
simply never occur in embedded mode.

**Viewers.** The remote viewer adapts `huterm-client`'s per-viewer events
to what `TerminalView` consumes today: a wake when an update or status
arrives, the current view instead of a requested snapshot, status
baselines for exits and bells, and the effect queue. Input uses the
client's input window rather than the `Busy` retry timer, which the
embedded variant keeps. Close-requested versus stopped-on-its-own comes
from `ViewerStopped`'s reason. A terminal whose runtime stopped on a
failure before it saw its child exit still reports `Running`, with the
failure only in `failures`; the remote viewer, the status feed, and the
helper treat running-with-failures as stopped, as the embedded desktop
must too, so such a pane shows as dead rather than live. Sizing controls
and tracked selections go through the new viewer requests, so a remote
view keeps its selection on its text through output and reflow, as an
embedded one does.

**Feeds.** A new `SubscribeStatus` request and `StatusChanged` server
message carry the viewer-free status summaries that workspace dots,
`exited_sessions`, and the helper's menu use, coalesced like core's feed:
one pending summary per terminal, sent when the connection has room.

**What stays desktop-only.** Window records, layout history slots,
persistence of `desktop.json`, presentation, and host-effect execution.
Quit's capture inside `commit_close_with` and the restore bootstrap stay
embedded-only paths of `RuntimeBackend`; in server mode the daemon does
both.

**Test seam.** The window tests (tier 2) build their desktop on a backend
chosen by the harness. A representative set (spawn, split, close with
consent, switch, tear-off, moves, `close_on_exit`, restore, sizing,
selection through output) runs on both
backends, the remote one served by an in-process `huterm-server` over a
socket pair, so the remote path is tested through the same interface the
windows use.

### Desktop server mode

**The setting.** `[server] enabled = false` (default) and `[server] name
= "default"`, in Settings > General as "Keep sessions running in the
background" with the name under it. A change applies at the next launch,
and the row says so; switching a running embedded runtime into a server
would need descriptor passing, which is #394's work. `HUTERM_SERVER` in
the GUI's environment turns server mode on with that name for the launch,
so `huterm` run with no arguments in a server's terminal opens a GUI on
that server.

**Launch.** In server mode the GUI calls `ensure_server(name)` off the UI
thread, connects as a `Desktop` client, registers as a window host,
subscribes the hierarchy, takes `desktop.lock`, and opens windows:

1. With a `desktop.json` whose `scope_id` matches the server's
   `ServerId`, it reopens the saved windows attached to their sessions,
   validating every ID against the live hierarchy. Nothing spawns.
2. With no usable layout and a server that has sessions, it opens one
   window showing the session picker.
3. With a server that has no session, it opens a window with a fresh
   session, as embedded mode does.

While it connects, the first window shows a connecting state; if
`ensure_server` fails, the window shows the error with Retry and Quit.

**New Window.** Shows the session picker the
[session switching plan](session-switching.md#server-mode-new-window-design-only)
designed: the server's sessions (name, tabs, windows viewing it) plus
Create Session as the default, Enter to accept, Escape to close the
window. It reuses the session list's rows. When the server has no
session, New Window creates one without showing the picker.

**Closing a window.** The runtime still decides under its lock whether
the close detaches (another attachment views the session) or would end
the session (this is the last one). When it would end the session, the
prompt offers Detach (default), Terminate Session, and Cancel:

- Detach detaches the attachment; nothing stops, and the session stays
  reachable from the picker, the session list, and the helper.
- Terminate Session runs the existing assessment and job confirmation
  for the session and says what it affects: "Terminate Session ends 3
  terminals, including those shown in 1 window of another Huterm
  client." Cancel keeps the window.
- A checkbox, "Always detach when closing the last window", sets
  `[server] close_last_window = "detach"`; the default is `"ask"`.

Closing a window whose session another attachment views detaches without
a prompt, as in embedded mode. Close Session and Terminate Session
commands keep their explicit-termination meaning in both modes.

**Quit.** Quit detaches every window and exits; it terminates nothing, so
it asks nothing. It writes `desktop.json` first, so the next launch
reopens the same windows. The app menu gains Stop Server…, which runs
the stop sequence above and then quits the GUI. On macOS the app keeps
running with no windows, as today; on Linux, closing the last window quits
the GUI (rule Q1 of the session switching plan) and the sessions stay in
the server.

**Quake windows.** A Quake profile's session lives in the server. Hiding
keeps its attachment as before; Quit detaches it, and the next launch
reattaches it from the layout.

**Disconnected.** When the connection ends without `ServerStopping`, the
desktop tries to reconnect with backoff (immediately, then 0.25 s doubling
to 4 s) for up to 30 s. Meanwhile every window keeps its last frames,
dimmed, with a banner "Reconnecting to server default…"; input and
structural commands are disabled, and the session switcher shows the
disconnected state the switching plan designed. The outcomes:

- Same incarnation: resubscribe and reattach (restore case 2 below).
- New incarnation (the server restarted and restored): rebind windows to
  the restored sessions (restore case 3).
- Still nothing after 30 s, or `ServerStopping` received: the banner
  reads "The server stopped" or "The server stopped unexpectedly", with
  Restart Server and Close Window. Restart Server runs `ensure_server`,
  which restores from the last checkpoint.

**Status in the GUI.** Settings > General shows the server's name,
process ID, build, and state under the server row, and a configuration
error the server reports appears as a notice in the active window.

### Persistence and restore in server mode

The daemon owns `runtime.json`; each GUI owns `desktop.json`.

- **The daemon's writer.** `huterm-host` checkpoints the runtime 1 s after
  the last committed hierarchy change or terminal directory change (from
  core's status feed, which needs no viewer), and writes a final capture
  on stop and on `SIGTERM`. It holds the state `lock`, so an embedded
  desktop cannot write the same files. A capture never includes a session
  with no tab, so a tear-off in flight is never saved.
- **The GUI's writer.** The server-mode desktop takes `desktop.lock` and
  writes only `desktop.json`, bound to the server's `scope_id` (its
  `ServerId`) and not to a generation, as the restore plan set: it
  validates every ID against the live hierarchy at load instead. A second
  GUI process on the same server cannot take `desktop.lock`; it runs, but
  does not save its layout, and says so once.
- **`ServerId` is the scope ID.** The daemon advertises `runtime.json`'s
  `scope_id` as its `ServerId`, generating and saving one at first start,
  so a layout names the same server across restarts.
- **Switching modes.** The files do not change shape. A first server start
  after embedded use restores the embedded runtime file (fresh shells, the
  saved IDs), and the first server-mode GUI launch reopens the embedded
  layout against it, since the `scope_id` matches.

The three cases the restore plan set:

| Case | Terminals | What happens |
| --- | --- | --- |
| GUI layout restore | Live in the daemon | GUI launch: connect, read `desktop.json`, match `scope_id`, attach each saved window to its session by numeric ID, apply focus and navigation memory. Nothing spawns. Saved windows whose session is gone are skipped; sessions no saved window names stay detached. |
| Live reattachment | Live, same incarnation | After a dropped connection: the client keeps its ID mapping, resubscribes, and each window attaches again (its old attachment ended with the connection) and resubscribes its viewers. Scroll positions survive, because the viewport is the terminal's. Undo history is lost, as #44 specified. |
| Daemon restart | Lost; new incarnation | The daemon restores `runtime.json` with fresh shells, the saved numeric IDs, and the same `scope_id`. A running GUI sees a new incarnation, drops every view, and rebinds each window to the session with the same numeric ID through the layout-restore path; a launching GUI simply takes case 1. |

**Saved history ([#43][issue-43]).** Restoring scrollback after a restart
is #43's, and this plan does not design it. The two meet in three places:

- In server mode the daemon is the only process that can read a
  terminal's history, so #43's capture, its save format, and its restore
  belong in core, `huterm-state`, and `huterm-host`'s persistence (slice
  4), not in the desktop. The embedded desktop calls the same host code.
- Live reattachment restores nothing: the terminals and their history are
  still in the daemon. Only a daemon restart, or an embedded relaunch,
  takes #43's path.
- A restart boundary drawn in restored history is snapshot content, so it
  needs a wire form. Before the release that ships slice 6 it can join
  minor version 0; after it, it is an additive minor version.

### Moves across GUI processes and servers

- Moves by command (Move Tab to Workspace…, Move Workspace to Session…,
  and the rest) name runtime targets, so they already work across GUI
  processes on one server: the destination process installs the moved
  views when reconcile sees them, as for any other client's change.
- Drags stay within one GUI process. A tab released outside every window
  of its process tears off into a new window, as today, even over another
  process's window. Routing a drop to another process's window needs a
  cross-process drag protocol (hit testing, spring-loading, cues) and is a
  follow-up.
- A second GUI launch on a server that already has a window host asks it
  to open a window through `OpenWindow` and exits, so on Linux, as on
  macOS, a user normally has one GUI process per server.
- A GUI process attaches to one server. The cross-window guard that
  refuses a destination window with another runtime stays, and becomes
  live only when one process can hold several servers.

### Server control in the menu bar

A separate helper process, `huterm-tray`, shows a menu bar item on macOS
and a status notifier item on Linux. It is an ordinary IPC client, so a
crash in it or a stall on AppKit's main thread cannot touch a PTY, and it
shows servers however they started.

Alternatives considered:

- **The daemon owns the item.** Rejected: AppKit needs the process's main
  thread and an Aqua session, so a server started over ssh could not show
  one; a UI crash would end every terminal; and the daemon would stop
  being headless.
- **The GUI owns the item.** Rejected: the item would vanish on Quit,
  exactly when sessions keep running without windows, and starting at
  login would mean launching the whole GUI hidden.

**What it shows.** One item manages every server side by side. Each
server has its own submenu, and every action in it goes to that server's
socket, so a server started from a shell under another name sits next to
the GUI's. `default` comes first, then the rest by name. Opening the item
builds the menu from live data:

```text
Huterm
  default — 3 sessions, 2 windows
    api-server              2 tabs  ● viewed      → Open in New Window
    scratch                 1 tab                 → Open in New Window
    New Session in New Window
    Detach All Windows
    Stop Server…
  work — stopped, 2 saved sessions
    Start Server
  ─────────
  Open Huterm
  Settings…
  Quit Menu Bar Item
```

- Servers come from `huterm server list`'s sources: socket files and state
  directories, watched with kqueue on macOS and inotify on Linux, so a
  server started from a shell appears without polling.
- Running servers show their sessions from a hierarchy subscription the
  helper keeps while the menu is open, and a status summary otherwise.
- Open in New Window and New Session in New Window use `OpenWindow`; with
  no window host the helper launches the GUI and sends `OpenWindow` with a
  wait for the host.
- Detach All Windows detaches every desktop attachment on that server
  (a new `DetachAll` mutation), closing those windows without stopping
  anything.
- Stop Server… runs the stop sequence with a confirmation dialog when jobs
  run. Start Server runs `ensure_server`.
- A server whose name an embedded desktop holds shows "embedded" and
  offers nothing.
- The icon is a template image with one badge state, a warning dot, when
  a server reports a configuration error or a restore failure.

**When it runs.**

- The GUI starts it in server mode when Settings' "Show server in menu
  bar" is on (default on in server mode), and never in embedded mode.
- At login when "Start server at login" is on (default off). At login it
  also runs `ensure_server` for the configured name, which restores saved
  sessions with fresh shells before any window opens.
- `huterm server start` from a shell does not start it: a shell or ssh
  session may have no desktop session to show it in. A helper that is
  already running shows that server anyway.
- One instance per user: it takes `flock` on
  `$XDG_STATE_HOME/huterm/tray.lock` and exits if held.

**Quitting.** Quitting the GUI leaves the helper and every server
running. Quitting the helper hides the item until the next GUI launch or
login; servers keep running. Stopping a server leaves the helper and the
GUI running; the GUI's windows show the stopped state.

**macOS packaging.** `Huterm.app/Contents/Library/LoginItems/Huterm
Server.app`, an `LSUIElement` bundle whose executable is `huterm-tray`,
signed inside out before `Huterm.app` and covered by the release checks
for every Mach-O. The main app registers it with
`SMAppService.loginItem(identifier:)` when "Start server at login" turns
on, and unregisters it when it turns off; macOS 14 has the API, and the
user sees it in System Settings > Login Items. The helper finds the main
executable at `../../../../MacOS/huterm` to start servers, so it always
starts the server build that shipped with it. AppKit bindings come from
`objc2-app-kit`, already in the dependency tree.

**Linux.** `huterm-tray` implements the StatusNotifierItem and
`com.canonical.dbusmenu` interfaces over D-Bus. KDE Plasma, Cinnamon,
XFCE, and others show it; GNOME shows it only with the AppIndicator
extension. With no `org.kde.StatusNotifierWatcher` on the session bus the
helper exits quietly, and Settings says "Your desktop does not show tray
icons". "Start server at login" writes
`$XDG_CONFIG_HOME/autostart/huterm-server.desktop` with
`Exec=<path> tray --login`, using `$APPIMAGE` when set. The binding is
`ksni`, if its license is accepted (see decisions), else a small
implementation over `zbus`, which the dependency tree already has through
GPUI's Linux platform.

### Sizing

Server mode does not change how a terminal's size is chosen, but it needs
[#207][issue-207]'s controls on the wire. The arbiter in core already
weighs viewers of every connection, so `latest`, `smallest`, `largest`,
and `manual` behave the same for remote views once `SetSizingPolicy`,
`SetManualSize`, and `ClearManualSize` exist. The policy stays what #207
made it: the desktop sends its configured policy when a view starts and
on reload, and the latest report from any viewer applies. It is not a
server setting. A manual size is still not saved, so a server restart or
restore drops it. A detached session's terminals keep their last size
until a viewer reports geometry.

### Security

The daemon's only endpoint is the Unix socket #44 secured: a private
directory, mode `0600`, and same-user peer checks on both ends. The
helper and the GUI add no listener. `OpenWindow` and `DetachAll` are
ordinary requests from same-user peers. A browser gateway ([#133][issue-133])
will connect as a client; no network listener goes into the daemon.

## Lifecycle in server mode

| Event | Runtime effect | Windows | Prompt |
| --- | --- | --- | --- |
| Close a window, session viewed elsewhere | `DetachSession` | Window removed | Never |
| Close the last window of a session, Detach | `DetachSession` | Window removed | Close prompt (unless "always detach") |
| Close the last window of a session, Terminate | `CommitClose(Session)` | Window removed; other clients' windows on that session close as for any session closed elsewhere | Close prompt, then job confirmation |
| Close Session command | As Terminate | As Terminate | Job confirmation |
| Root shell exits, `close_on_exit = true` | Server closes the tab | Tab removed in every client | Never |
| GUI Quit | Every attachment detached | All windows removed | Never |
| GUI killed or crashed | Disconnect detaches its attachments | Gone | Never |
| Stop Server (GUI, helper, CLI) | Final save, every terminal ended, process exits | Every client shows the stopped state | Job confirmation |
| `SIGTERM` to the daemon | As `stop --force` | As Stop Server | Never |
| Daemon crash | Terminals lost | Clients reconnect, then show the stopped state with Restart | Never |
| Helper quits | None | None | Never |

## Interleavings

Each row gets a test driven by explicit ordering (worker hooks, sequence
waits, readiness pipes), never by timing.

| Overlap | Rule | Evidence |
| --- | --- | --- |
| Two `ensure_server` calls for one name | Socket lock decides; the loser writes `held server`; both connect | Daemon test with two launchers and a held lock |
| Start while an embedded desktop holds the name | State lock fails; `held embedded`; clear error | Daemon test with a lock-holding child process |
| Stale socket file from a killed server | Removed under both locks, then bound | Daemon test with a planted socket file |
| Two names started at once | Independent locks, sockets, and state | Daemon test asserting separate processes and files |
| Close prompt showing while another client terminates the session | The window's session closes elsewhere; the prompt is dismissed and the window removed, as session close specifies | Tier 2 test with a second client |
| Terminate chosen while another client detaches the last other window | Revision check: the ticket goes stale and the close assesses again | Tier 2 test |
| Two GUI processes close the last two windows of one session | Each `PrepareClose(Window)` resolves Detach first; the second commit goes stale, reassesses as last, and prompts | Tier 2 test with two clients |
| Stop Server while a client's close prompt shows | `ServerStopping` dismisses prompts; windows show the stopped state | Tier 2 test |
| Stop consent goes stale (job started after the prompt) | `StopServer` refuses the ticket; client asks again | Server test |
| `close_on_exit` close while a client confirms closing that tab | The client's commit goes stale; the tab is already gone | Host test |
| Disconnect during a spawn | Mutation resolves `OutcomeUnknown`; reconcile shows the tab if it committed | Remote backend test |
| GUI Quit while reconnecting | Quit writes the layout it has and exits; nothing to detach | Tier 2 test |
| Daemon restarts while the GUI is connected | New incarnation; windows rebind by numeric ID | Daemon plus remote backend test |
| `OpenWindow` routed to a GUI that is quitting | The GUI answers `NoWindowHost`; the caller launches the GUI | Remote backend test |
| SIGTERM during restore | Restore stops before its next spawn and closes what it spawned; nothing written; marker removed | Daemon test with a spawn hook |

## Failure paths

| Failure | Handling |
| --- | --- |
| Socket directory not private, or path too long | `ensure_server` and `start` fail with #44's error; the GUI shows it with Retry |
| Daemon fails to start (bad binary, exec error) | The readiness pipe closes without `ready`; the launcher reports the log's last lines |
| Name held by an embedded desktop | Clear message naming the process |
| Restore fails | Same table and notices as the restore plan, reported through `ServerStatus` and shown by the GUI and the helper |
| Configuration invalid in a section the daemon owns | Last good settings kept, error logged and reported |
| Server of an incompatible major version | `Reject { IncompatibleMajor }`; the GUI says "The running server is from an incompatible Huterm version. Stop it to continue." with Stop Server |
| Client older than the server within the major | Works; commands needing newer requests are disabled with a reason, as #44 specified |
| `desktop.json` corrupt or for another `scope_id` | Ignored with the restore plan's notice; the picker opens |
| Helper on a Linux desktop without a status notifier host | Exits; Settings explains |
| Login item registration refused by the user | Settings shows the system state and a link to Login Items |
| A spawn fails or times out (since #493, `spawn_in` returns `RuntimeError::Pty` after 10 s when macOS `openpty` hangs at PTY exhaustion, and later spawns fail at once while that call stays stuck) | The host spawns off the `Mux` lock and off the connection's read loop, so other requests and clients keep running while it waits. The request fails with `SpawnFailed` and its message, nothing is committed, and the GUI shows the notice it shows in embedded mode. During restore the terminal counts as a failed restore, reported through `ServerStatus`. A stuck `openpty` never returns, so a long-lived daemon cannot create terminals again until it restarts: `ServerStatus` reports the stuck PTY creation, the helper shows its warning badge, and the notice offers Stop Server, which saves and restores as any stop does |
| A terminal's runtime stops on a failure before it observes the child's exit | Its lifecycle stays `Running` with an entry in `failures`; every client treats that as stopped (see "Viewers") |

## Delivery

Eight pull requests, each mergeable on its own and each leaving embedded
mode working. Slices 1 to 4 change no user-visible behavior except
`close_on_exit`'s owner; slice 5 is usable from the CLI; slice 6 turns on
server mode in the GUI. The helper slices need slice 6. Minor version 0 of
the wire contract freezes with the release that ships slice 6, so slices 1
to 6 hold every wire change.

### Slice 1: `huterm-host` and server-owned spawn policy

- New crate `huterm-host` with its architecture rule (no GPUI). It owns a
  `Mux` and spawn policy: `shell_command`'s runtime half and the `TERM`
  resolution in `huterm-gpui/src/terminfo.rs`, launch directory
  resolution with `usable_launch_directory`, `new_tab_directory`, and the
  workspace's remembered directory.
- `Launch` replaces `TerminalCommand` in the wire's spawn requests, with
  new vectors; `huterm-server` resolves launches through the host.
- The desktop builds a `Launch` and asks the host to resolve it.

Acceptance: a new tab, split, and workspace start the same program,
environment, and directory as before on macOS and Linux; an inherited
directory that disappeared falls back and reports it; a spawn that fails
returns `SpawnFailed` and commits nothing, while other requests on the
server proceed during a slow spawn; the same scenarios
match in process and over IPC in the contract harness.

Verification: host unit tests for each directory rule; PTY tests that a
spawned shell reports the expected `TERM`, `TERMINFO_DIRS`, and directory;
contract scenarios; existing window tests and `smoke:macos-integration`
and `smoke:linux-integration` unchanged.

### Slice 2: compound operations, status feed, and runtime-owned close on exit

- Each compound desktop operation becomes a host operation and a wire
  request; the desktop calls the host operations.
- `SubscribeStatus` and `StatusChanged`.
- `close_on_exit` and session numbering move into the host;
  `windows/exit_closes.rs` goes away.

Acceptance: each compound operation is atomic under one lock and rolls
back on failure in process and over IPC; a root shell exit with
`close_on_exit` on closes its tab once with two windows on the session; a
confirmation showing over that tab goes stale; workspace status dots and
exited-session tags work from the status feed.

Verification: contract scenarios per new request, including a failure in
each step; host tests for the exit-close race; the existing window tests
for switch, tear-off, and close; the interleaving rows for `close_on_exit`.

### Slice 3: the desktop runtime interface

- `RuntimeBackend`, `ViewerHandle`, and `RuntimeFeeds` with both
  variants. Window code calls only them; `DesktopRuntime` keeps
  persistence and the restore worker and loses its `Mux`.
- The remote variants exist but only the test harness constructs them.
- The sizing and tracked-selection viewer requests and the placement
  field, with vectors, digest words, and `huterm-server` handling, so the
  remote `ViewerHandle` has the embedded one's surface.

Acceptance: no window code names `Mux`, `TerminalViewer`, or
`ClientHandle` (checked by `mise run architecture` against a module
allowlist); the representative window tests pass on both backends,
including a manual size, a `smallest` policy across two views, and a
selection that follows its text through output.

Verification: the window test matrix over both backends; contract
scenarios for the new viewer requests; `bench:wire` inside its gate;
`bench:idle`,
`bench:output-latency`, and the scroll benchmark unchanged in embedded mode.

### Slice 4: daemon-side persistence in the host

- The runtime half of persistence and restore moves into the host:
  runtime capture, checkpoint debouncing on hierarchy and directory
  changes, the `runtime.json` writer, and the restore bootstrap (spawn off
  the lock, `Mux::restore`). The embedded desktop keeps its single
  `Persistence` writing both files with one generation, calling the
  host's capture and restore.
- The owner record, written by every lock holder.

Acceptance: embedded restore behaves exactly as before
(`smoke:macos-restore`, `smoke:linux-restore`); a host with its own writer
restores and checkpoints with no desktop.

Verification: the restore plan's tests move with the code and still pass;
host tests for checkpoints driven by the status feed on a controllable
clock.

### Slice 5: the daemon and `huterm server`

Depends on #350's `huterm-cli` crate.

- `huterm-daemon`: `server run`, `ensure_server`, the two locks, stale
  socket removal, the readiness pipe, detaching, the log, signals, idle
  behavior, the daemon's configuration reader, and serving the host.
- `huterm server start`, `stop`, `status`, `list`; `ServerStatus`,
  `StopServer`, `ServerStopping`.
- `HUTERM_SERVER` and `HUTERM_SOCKET` in spawned terminals.
- Embedded rejection messages.
- Docs: `huterm server` usage, the CLI guide's dependency and linkage
  rules now that the CLI links core, the core runtime guide's daemon
  section, and the development guide's socket isolation for harnesses.
- Every harness and `mise run dev` set `HUTERM_SOCKET_DIR` to a private
  temporary or worktree-local directory, as they do `HUTERM_STATE_DIR`.

Acceptance (#45's first, second, and fourth criteria for the server side):

- Two named servers run as separate processes with separate sockets and
  state; stopping one leaves the other's children alive.
- Two concurrent `ensure_server` calls for one name give one server and
  two connected launchers; of two `huterm server start` commands, one
  succeeds and the other exits 1 saying the server is already running; a
  planted stale socket is replaced; a start against an embedded holder
  fails with the message above.
- `stop` with an idle shell stops without a prompt and reaps every child;
  with a running job it refuses without `--force` when not on a terminal;
  a job that starts after consent makes the ticket stale.
- `SIGTERM` saves and reaps; `SIGHUP` changes nothing; a crash leaves the
  last checkpoint, and the next start restores it with fresh shells and
  the saved IDs.
- `status` and `list` report each state, including embedded.

Verification: integration tests in the root package drive the real binary
in `crates/huterm-cli/tests/` in temporary socket and state directories,
with `DISPLAY` and `WAYLAND_DISPLAY` removed,
synchronizing on the readiness pipe and process exit, never sleeps; PTY
assertions that child process IDs survive or are reaped; the second-user
check stays #44's. Manual check of the macOS privacy attribution per start
path, recorded in the PR.

### Slice 6: desktop server mode and the server half of #21

- The setting and Settings row; `HUTERM_SERVER`; launch with `ensure_server`,
  connecting, the picker, and the three layout outcomes; `desktop.lock`.
- New Window picker; the close prompt with "Always detach"; Quit that
  detaches; Stop Server…; Settings' server status.
- `RegisterWindowHost`, `OpenWindow`, and second-launch forwarding.
- Disconnected state, reconnect, and the three restore cases.
- Docs: README lifecycle, configuration, the desktop and core runtime
  guides, GLOSSARY (server mode, window host), and the session close and
  session switching plans' server-mode rows marked delivered.

Acceptance (#45's second, third, and fifth criteria; #21's remaining
criteria):

- Quitting the GUI keeps every session and child process; relaunching
  reopens the same windows on the same terminals with their history.
- Closing the last window offers Detach, Terminate Session, and Cancel;
  Detach keeps the children; Terminate reaps them and closes the session's
  windows in another GUI process.
- Killing the daemon shows the stopped state; Restart Server brings the
  layout back with fresh shells; a dropped connection to a live server
  reconnects with the same terminals.
- The CLI, the helper, and a test client attach through the same
  requests as the desktop; none holds a `Mux`.

Verification: the window test matrix in server mode; the interleaving
table's tier 2 rows; new `smoke:macos-server` and `smoke:linux-server`
tasks: launch in server mode with private directories, open two windows
with a split and a `cd`, record child PIDs and a history marker, Quit,
assert the daemon and children live, relaunch, assert the same PIDs,
marker, windows, and focus; close a window with Detach and then with
Terminate and assert the children; stop the server and assert every child
reaped and the socket gone; kill the daemon and assert the stopped state
and a restore with new PIDs. UX review of the picker, close prompt,
disconnected state, and Settings rows.

### Slice 7: the macOS menu bar helper

- `huterm-tray` with its architecture rule, the menu model as a pure
  function of server states, and the AppKit status item.
- `Huterm Server.app` in `Contents/Library/LoginItems`, packaging,
  inside-out signing, and the release checks; `SMAppService` registration
  from Settings.
- Discovery by watching the socket and state directories.

Acceptance: a server started from a shell appears in the menu without
polling; with two servers running, each submenu's actions reach only its
own server; Open in New Window opens a window in the running GUI and launches
the GUI when none runs; Detach All, Stop Server…, and Start Server act on
the right server; quitting the GUI leaves the helper and server; "Start
server at login" survives a logout and restores sessions.

Verification: unit tests of the menu model across running, stopped,
embedded, error, and many-session states; a smoke that launches the helper
with private directories and reads its status item through the
accessibility probe (`scripts/ax-probe.swift`); `package:macos` verifies
the nested bundle's signature; login behavior checked manually in a VM
account and recorded.

### Slice 8: the Linux tray helper

- `huterm-tray` over StatusNotifierItem and dbusmenu, `huterm tray`, the
  Linux package contract's third executable, the autostart entry,
  `$APPIMAGE` handling, and the no-host fallback.

Acceptance: on KDE Plasma the item shows and acts as on macOS; with no
watcher on the bus the helper exits and Settings explains why; the
autostart entry starts it from the tarball and from the AppImage.

Docs: `docs/configuration.md` for the helper settings, the README's
server mode section, and the releases guide for the nested bundle (slice
7) and the Linux autostart entry (slice 8).

Verification: a Docker test with a private session bus and a stub
`StatusNotifierWatcher` that registers the item and calls its menu
methods; manual QA in the GNOME VM with the AppIndicator extension and a
KDE session.

## Verification

| Concern | Evidence |
| --- | --- |
| Isolated named servers | Slice 5 two-server integration test |
| Deterministic concurrent start and stale sockets | Slice 5 lock and readiness tests |
| Detach keeps children; termination reaps them, siblings spared | Slice 5 and 6 PTY assertions; `smoke:*-server` |
| GUI Quit leaves the daemon and its terminals | `smoke:*-server` |
| Reconnect keeps live history; restart restores fresh shells with saved IDs | Slice 6 remote backend tests; `smoke:*-server` kill step |
| Embedded mode opens no listener and explains itself | Slice 5 test: an embedded holder, no socket file, the CLI's message |
| Client-agnostic attach | Slice 6 test attaching a command-line client and a desktop client to one server through the same requests |
| Embedded and remote backends agree | Slice 3 window test matrix; contract scenarios for every new request |
| Compound operations stay atomic | Slice 2 contract scenarios with a failure injected at each step |
| `close_on_exit` has one owner | Slice 2 host tests; two-client tier 2 test |
| Close, Quit, and stop interleavings | One test per row of "Interleavings" |
| No regression in embedded mode | Existing suites and smokes; `bench:idle`, `bench:output-latency`, scroll benchmark |
| Helper behavior | Slice 7 and 8 model tests, smokes, and manual QA |
| Wire stability | Golden vectors for every new or changed record before minor 0 ships |

## Risks

- **macOS privacy attribution.** macOS attributes a process's privacy
  prompts and grants (such as Full Disk Access) to its responsible
  process. Shells under a daemon that `huterm-gui` started should keep
  Huterm.app as responsible; a daemon started from Terminal.app, or by the
  helper at login, may not, and the `huterm` executable carries its own
  signing identifier (`app.huterm.dev.cli`). The daemon slice measures
  which app each start path gets, by reading a protected folder from a
  shell, and documents it.
- **Bundle resources after an update.** A Sparkle update replaces
  Huterm.app while an older daemon runs from it. New shells then read the
  newer bundle's shell integration and terminfo. These are compatible
  within a release line; the daemon must not keep paths into the bundle
  open, and `server status` shows when the GUI and server builds differ.
- **Minor version 0 freezes when #45 ships.** Every wire change this plan
  needs must land before the release that first ships a server.
- **Thread count.** Each GUI and helper connection costs three server
  threads, within #44's budget of 64 connections.

- **Responsiveness over IPC.** Keystroke echo over a socket costs about
  twice the in-process time (71 us against 36 us in `bench:ipc`), well
  under a frame. Slice 6 reruns `bench:output-latency` in server mode and records
  it.

## Non-goals

- Live handover to a new server version ([#394][issue-394]).
- A launchd agent or systemd user unit for the daemon.
- Keeping servers alive across logout (`loginctl enable-linger` and the
  like work, but are not set up).
- Importing environment variables from attaching clients.
- Scrollback that survives a daemon restart ([#43][issue-43]); see
  "Saved history" for where it meets this plan.
- Windows from several servers in one GUI process; drags between GUI
  processes.

## Open questions

None. The decisions at the top are settled.

[issue-18]: https://github.com/jimeh/huterm/issues/18
[issue-19]: https://github.com/jimeh/huterm/issues/19
[issue-21]: https://github.com/jimeh/huterm/issues/21
[issue-43]: https://github.com/jimeh/huterm/issues/43
[issue-44]: https://github.com/jimeh/huterm/issues/44
[issue-45]: https://github.com/jimeh/huterm/issues/45
[issue-46]: https://github.com/jimeh/huterm/issues/46
[issue-48]: https://github.com/jimeh/huterm/issues/48
[issue-49]: https://github.com/jimeh/huterm/issues/49
[issue-132]: https://github.com/jimeh/huterm/issues/132
[issue-133]: https://github.com/jimeh/huterm/issues/133
[issue-207]: https://github.com/jimeh/huterm/issues/207
[issue-373]: https://github.com/jimeh/huterm/issues/373
[issue-350]: https://github.com/jimeh/huterm/issues/350
[issue-394]: https://github.com/jimeh/huterm/issues/394
