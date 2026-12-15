# Dependencies and vendored crates

Read this before changing Rust dependencies, the toolchain, GPUI, or a vendored
crate. The release-age policy and license rules are in
[AGENTS.md](../../AGENTS.md#dependency-changes).

## Toolchain and platform requirements

Keep the Rust version, minimal profile, `clippy`/`rustfmt` components, and the
`wasm32-unknown-unknown` target in `mise.toml` aligned with
`rust-toolchain.toml`; CI installs only the named Mise
tools for each job. `mise.lock` also records the Rust version, so run
`mise install` and commit the lock after any toolchain bump; otherwise CI
fails to resolve the tool. `scripts/policy-alignment.test.ts` checks that the
three files agree.

Mise 2026.10.19 and newer default to `lockfile_mode = "generate"`, so
`mise install` downloads each platform in `mise.lock` that lacks a checksum,
Windows included, and fails when that platform's URL does not resolve. Make
each `http:` tool's URL template resolve on every locked platform, as
elvish's `os()`-selected archive extension does. CI never regenerates the lock:
the Mise action adds `--locked` whenever `mise.lock` exists, and every other CI
install passes it explicitly. Keep `--locked` on any new CI install.

cargo-nextest comes from its GitHub release archives through Mise's
`github:nextest-rs/nextest` backend, whose release tags carry a
`cargo-nextest-` prefix that `version_prefix` strips. It is not a `cargo:`
tool, so the Checks and ReleaseSafe jobs install it from their Mise action
step without compiling it. Bump it like any other Mise tool, after the
release-age cooldown.

The dependency graph needs Rust 1.100 or newer: `gpui-macros` 0.3.0 uses
`str::trim_prefix`, and libghostty-vt 0.2.1 requires 1.90. GPUI declares no
minimum and tracks the latest stable Rust, so a GPUI upgrade can raise the
workspace `rust-version` and the pinned toolchain together. Project tooling
pins Rust 1.100.1.

On macOS, GPUI shader compilation needs Xcode's optional Metal Toolchain;
`mise run doctor` checks it and reports the installation command.

On Ubuntu, GPUI's X11 backend needs both XKB development packages at link time
and a Vulkan device at runtime; CI uses Mesa's software Vulkan driver under
Xvfb.

## Fuzzing toolchain

`fuzz/` is a separate Cargo workspace with its own `Cargo.lock`, built by a
dated nightly that `fuzz/rust-toolchain.toml` pins. `scripts/fuzz-wire.sh`
reads that channel, overrides the stable `RUSTUP_TOOLCHAIN` Mise exports,
installs the nightly with rustup, and passes the host triple to cargo-fuzz,
whose prebuilt binary may target another one. cargo-fuzz is a task tool of
`fuzz:wire`, locked in `mise.lock`; CI installs it with
`mise install --locked cargo:cargo-fuzz`.

To bump the nightly, pick a date at least three days old, change the
channel, and run `mise run fuzz:wire` with a short `HUTERM_FUZZ_SECONDS`.
Check new crates in `fuzz/Cargo.lock` against the release-age cutoff below,
and prefer the versions the root `Cargo.lock` already holds. A broken nightly
fails only the scheduled `Fuzz` workflow, never a pull request.

## Cargo release age

Cargo has no release-age setting, so `cargo update` accepts releases inside
the three-day window. After updating, compare each changed version's
`created_at` from `https://crates.io/api/v1/crates/<name>/<version>` with a
72-hour cutoff, and roll back newer ones with
`cargo update -p <name> --precise <previous>`. Check the crates that a GPUI
release pulls in the same way.

## Bumps that change generated files

Some dependencies shape committed generated files, and Dependabot cannot
regenerate them. Their bump pull requests fail CI until a follow-up commit on
the same branch runs the generator:

- `bindgen`: `mise run ghostty:bindings`, checked by
  `ghostty:bindings:check` on macOS.
- The Ghostty pin and Zig: `mise run ghostty:zig-packages`, checked by the
  `huterm-ghostty` build, which fails when Zig downloads a package Huterm
  does not vendor. See
  [vendored Zig packages](terminal-engines.md#vendored-zig-packages).
- `schemars`: `mise run schema:generate`, checked by `schema:check`.
- `lucide-static`: `mise run ui-icons:generate`, checked by
  `ui-icons.test.ts`.
- Any Cargo crate that ships, and the Rust toolchain:
  `mise run licenses:generate`, checked by `licenses:check`. A toolchain bump
  also needs fresh `third-party/licenses/rust/` texts and provenance, and a
  crate that ships no license file needs a clarification; see
  [the notices README](../../third-party/licenses/README.md).

GPUI's crates (`gpui*`) are ignored by Dependabot and upgrade through
[the GPUI upgrade steps](#upgrading-gpui) below. So are the font crates
`huterm-gpui` pins to GPUI's versions: `zed-font-kit`, `core-foundation`,
`core-text`, and `fontdb`. A GPUI upgrade moves those pins to the versions it
resolves, along with the `gpui_platform_apple` and `gpui_renderer_wgpu`
dev-dependencies that the font registration tests use. Both are also vendored
for their `nerd-font-symbols` patches, so the upgrade moves their vendor
directories and Cargo overrides too. `fontdb` pins GPUI's Linux text database,
the copy `cosmic-text` uses; GPUI's SVG renderer brings a newer one of its
own.
Dependabot also ignores two version ranges. `accesskit_consumer` 0.39 and newer
need AccessKit 0.25, while GPUI and the vendored `accesskit_macos` use 0.24 and
the accessibility tests feed GPUI's tree into the consumer; it moves with a
GPUI upgrade. `skrifa` 0.45 and newer exceed swash's cap under GPUI's Linux
text stack, so a bump would stop sharing swash's copy and compile another;
move it when swash accepts the newer release. GPUI 0.3.0 already compiles
zbus 5 for AccessKit and ashpd and zbus 6 for oo7, so a `notify-rust` bump
to its zbus 6 line adds no third copy.
Dependabot ignores the vendored GPUI, `global-hotkey`, and
`portable-pty` crates entirely: a version bump would leave the
`[patch.crates-io]` override unused, which Cargo only warns about, and silently
drop the patches.
Dependabot opens one grouped pull request per ecosystem, so one bump that needs
a regeneration commit or a code change holds back the rest of its group.
A bump that changes lint behavior, such as `syn`, may also need code changes
before Clippy passes. AccessKit's macOS adapter, `accesskit_macos`, is vendored
at the version GPUI resolves with Huterm's terminal accessibility patches, so a
GPUI upgrade that moves AccessKit migrates those patches too.

## Bundled terminal font

DejaVu Sans Mono 2.37's four unmodified faces live in
`crates/huterm-gpui/assets/fonts/dejavu/`. To bump them, fetch the official
release archive, verify its origin and SHA-256, and copy the Book, Bold,
Oblique, and Bold Oblique TTFs without rewriting them. Refresh the upstream
`third-party/dejavu/LICENSE`, README, and every file hash and URL in
`provenance.json`, plus the component version in
`third-party/licenses/components.json`. The component records Bitstream Vera,
Arev, and the public-domain DejaVu changes; keep the full upstream notice.
Run `mise run licenses:generate`, `mise run licenses:check`, the
`terminal_font` tests (native registration and weights on both platforms),
`mise run smoke:renderer`, and the platform package checks. The notices ship
as resources; the fonts themselves are embedded and registered before lookup.

## Bundled symbols font

`SymbolsNerdFont-Regular.ttf`, the non-Mono face, from the Nerd Fonts 3.5.1
`NerdFontsSymbolsOnly.tar.xz` release lives unmodified in
`crates/huterm-gpui/assets/fonts/nerd-fonts/`. The renderer sizes its icons
with a constraint table generated from the same release's font-patcher. To
bump it:

1. Pick a release outside the three-day cooldown, verify the archive's SHA-256
   against the release asset digest, and copy `SymbolsNerdFont-Regular.ttf`
   and the archive's `LICENSE` without rewriting them.
2. Compare the archive README's icon-set table with
   `third-party/nerd-fonts/README.md`. For each set whose version or license
   changed, or that is new, fetch its license text at the matching tag or
   commit into `third-party/nerd-fonts/licenses/`, then update `NOTICE.txt`,
   the README table, and the set's entry in
   `third-party/licenses/components.json`. A set under a license that is not
   clearly redistributable needs the user's decision before it ships.
3. Refresh every URL and hash in `third-party/nerd-fonts/provenance.json` and
   the Linux notice list in `assets/linux/package-policy.json`.
4. Check that the family is still `Symbols Nerd Font` with PostScript name
   `SymbolsNF`, which the `nerd-font-symbols` vendor patches name.
5. In `scripts/nerd-font-constraints.py`, set `NF_VERSION`, the new
   `font-patcher` SHA-256, and the icon-set source fonts' SHA-256s. Check the
   script's evaluation context against the new `setup_patch_set` variables,
   and run `mise run nerd-fonts:constraints`.
   Review the regenerated `renderer/symbols/constraint/table.rs`; a test fails
   while its version differs from the bundled font's.
6. In `scripts/nerd-font-reference.py`, move the three families' archive and
   unpatched-font pins to the release, and run `mise run nerd-fonts:reference`.
   The `patched_reference` test then compares every icon's placement with
   the Nerd Fonts project's own patched "Nerd Font Mono" builds.

The generator runs through the pinned `uv` Mise tool with an exact `fonttools`
version, and downloads the font-patcher and icon-set source fonts into
`.native/nerd-fonts`. Bump `fonttools` in the task under the same cooldown.
Run `mise run licenses:generate`, `mise run licenses:check`, the
`renderer::symbols` tests, `mise run smoke:renderer` on macOS and in the Linux
container, and the platform package checks.

## GPUI and nix

GPUI comes from Zed's official `gpui` crates, released from
[zed-industries/gpui](https://github.com/zed-industries/gpui). Huterm depends
on `gpui` and on `gpui_platform` (`gpui_platform::application()`) for the
native `Application`; the platform backends (`gpui_platform_macos`,
`gpui_platform_linux`), the shared Apple crate (`gpui_platform_apple`), and the
wgpu renderer (`gpui_renderer_wgpu`) come through `gpui_platform`. GPUI is
pre-1.0 and a minor release can break its API. Its crates pin each other
exactly, so `gpui` and `gpui_platform` move together. Upstream's Linux
font-kit links fontconfig at build time; the direct `zed-font-kit` dependency
in `huterm-gpui` restores `source-fontconfig-dlopen` to avoid a build-time link
and packaged dependency on fontconfig. This feature does not itself load the
library. Never invoke font-kit's native Linux source: dlopening libfontconfig
also loads system FreeType, which package verification rejects. Linux font
queries for Settings use the pinned fontdb database. Glyph checks use
font-kit's statically linked FreeType loader.

GPUI 0.3.0 opens windows asynchronously: `App::open_window` returns a task.
The `open-window-sync` patch makes the synchronous `App::open_window_sync`
public, and Huterm opens every window through it, so the close, Quit, and
restore paths keep receiving the handle within the same update. Issue #516
tracks moving to asynchronous opens.

### Upgrading GPUI

1. Pick a release outside the cooldown. Read its notes in the repository's
   `RELEASE_NOTES.md` and the
   [migration guides](https://gpui.rs/docs/reference/release-notes/), then
   the commit log between the two release revisions, which each crate's
   `.cargo_vcs_info.json` records. The notes do not cover every behavior
   change.
2. Move the vendored crates through
   [the vendor upgrade steps](../../third-party/vendor/README.md#adding-a-patch-or-upgrading-a-crate).
   For each patch, check the new source: drop it when upstream supplies the
   behavior, carry it over through a session, or rework it, and record which.
   A `[patch.crates-io]` override that no longer matches the resolved version
   only warns, so check that each override's version matches `Cargo.lock`.
3. Move `gpui`, `gpui_platform`, the dev-dependencies, and the coupled pins
   above, then check every newly resolved crate's release age.
4. Raise the toolchain if GPUI needs a newer Rust, and fix new Clippy lints.
5. Run `mise run verify`, the host macOS smokes, the Linux smokes, and the
   benchmarks against `main`. Rendering, input, window, and accessibility
   regressions show up there rather than as compile errors.

Enable GPUI's `test-support` feature only through `huterm-gpui`'s own
`test-support` feature, never as a dev-dependency. Cargo builds examples with
dev-dependencies, and the smoke and benchmark binaries are examples, so a
dev-dependency would compile GPUI's leak detection into them. The feature adds
`proptest` to `Cargo.lock` and sets GPUI's `wayland` cfg on Linux; the Linux
container builds and runs it without extra packages. `huterm-ui` has its own
`test-support` feature, which `huterm-gpui`'s enables, so the workspace tasks
compile both crates' test-gated code through feature unification.

Keep direct `nix` on the newest 0.29.x release while `portable-pty`'s
`MasterPty` exposes only `as_raw_fd()`. Nix 0.30 and newer require `AsFd` for
`fcntl`; upgrading earlier would require an unsafe borrowed-descriptor
conversion in `huterm-core`, which denies unsafe code. Remove the matching
Dependabot ignore when a `portable-pty` release exposes a safe borrowed
descriptor.

## Vendored crates

Patched registry crates use ordered named patches in
`third-party/vendor/sources.json` against checksum-pinned release archives. Agents
own patch maintenance for authorized fixes; follow
`third-party/vendor/README.md` without asking the user to operate the workflow.
Run `vendor:status`, then `mise run vendor:start -- <crate> <patch>` before edits.
Edit and test the fully applied vendor tree normally, then run `vendor:finish`.
Resolve replay conflicts in the printed private workspace and use `vendor:continue`.
Use `vendor:reopen` for more build-tree edits after finish starts. Only explicitly
adopt pre-existing edits after reviewing their scope; never absorb unexplained
source drift or edit recipe files during an active session. Review patch ownership,
run `vendor:check` and the affected behavioral checks, and finish every session
before handoff or commit. Commit source and patches together when authorized.

The three `native-key-identity` GPUI patches retain native layout characters,
raw Shift, and physical US keys separately from binding equality for Kitty
keyboard input. Core GPUI carries the optional identity to interceptors;
macOS and Linux populate it before normalization. Drop them when a reviewed
release supplies equivalent native identity. The vendor README records the
platform derivation and required input-smoke checks.

The `gpui_platform_macos` `cv-display-link` patch paces every window with
`CVDisplayLink`, because GPUI's view `CADisplayLink` can stop firing while a
quake window shows or hides. It also adds demand pausing with a 30-tick grace
period, which GPUI's `CVDisplayLink` source lacks. Apple deprecated
`CVDisplayLink` in macOS 15, so the view link is the long-term source: drop
the patch when a reviewed release passes `smoke:macos-quake` on real hardware
and CI's macOS smokes with it, and keep `bench:idle`, `bench:scroll`, and
`bench:output-latency` within `main`'s range. The `gpui_platform_apple`
`no-display-sync` patch turns off the Metal layer's display sync, because
`nextDrawable` otherwise blocks the main thread for up to a frame under
`CVDisplayLink` pacing; drop it together with `cv-display-link`, or when a
release keeps `bench:scroll` within budget with display sync on.
[Window presentation](window-presentation.md) records the evidence.

The `gpui_platform_apple` and `gpui_renderer_wgpu` `nerd-font-symbols` patches
let the bundled Symbols Nerd Font load as a primary font. Both text systems skip
any face without an `m` glyph, because Zed measures fonts by it, and admit only
Segoe Fluent Icons as an exception; GPUI's fallback chain loads through the
same filter. The patches add the symbols face to that exception by full name on
macOS and PostScript name (`SymbolsNF`) on Linux. Drop them when a reviewed
release loads a face without `m` as a primary font, or offers an equivalent
explicit allowance; the native `renderer::symbols` test fails without them.

The archive remains the exact source baseline. Normal builds use the
vendored tree directly.

Private Git snapshots must force-add ignored package files and disable attributes
that transform bytes or omit archive entries; otherwise the patch recipe can lose
published files or alter line endings.

Disable automatic Git maintenance in private vendor session repositories. On
Git 2.55, detached maintenance recreated a deleted GPUI session directory after
finish, leaving metadata without state.json and blocking subsequent commands.

Set Git's discovery ceiling to the parent of each vendor command's working
directory. Scratch patch verification under `.native/vendor` otherwise discovers
Huterm's repository and `git apply` silently skips paths outside that subdirectory.
Private session repositories still resolve their own `.git` directory normally.

Read vendor regular files through one no-follow descriptor and compare its
identity with the tree entry before hashing. Archive extraction must consume the
same buffer that passed checksum verification; checking a path and reopening it
allows a concurrent replacement to bypass the checksum.

Preserve upstream formatting in vendored crates. The staged Rust formatter
excludes `third-party/vendor`; Cargo still compiles it as a dependency.

A path-imported vendor test module still gets traversed by cargo fmt even when
its crate is excluded from the workspace. Keep rustfmt::skip on that module
import so focused production-helper tests preserve upstream vendor formatting.
