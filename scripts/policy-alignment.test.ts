import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { nextestArgs } from "./test-rust.ts";

const repoRoot = join(import.meta.dir, "..");
const read = (file: string) => readFileSync(join(repoRoot, file), "utf8");
const toml = (file: string) => Bun.TOML.parse(read(file)) as Record<string, any>;
const yaml = (file: string) => Bun.YAML.parse(read(file)) as Record<string, any>;

test("every dependency cooldown uses the same release age in days", () => {
  // Dependabot counts calendar days, so it uses one more day than the policy to
  // avoid opening pull requests that pinact's 72-hour check rejects.
  const mise = toml("mise.toml");
  const dependabot = yaml(".github/dependabot.yml") as { updates: { "package-ecosystem": string; cooldown?: { "default-days"?: number } }[] };
  const days: Record<string, unknown> = {
    "mise.toml settings.minimum_release_age": Number(/^(\d+)d$/.exec(mise.settings.minimum_release_age)?.[1]),
    "mise.toml tools:update --minimum-release-age": Number(/--minimum-release-age (\d+)d\b/.exec(mise.tasks["tools:update"].run)?.[1]),
    "bunfig.toml install.minimumReleaseAge": toml("bunfig.toml").install.minimumReleaseAge / 86_400,
    ".pinact.yaml min_age.value": yaml(".pinact.yaml").min_age.value,
    "zizmor.yml dependabot-cooldown days": yaml("zizmor.yml").rules["dependabot-cooldown"].config.days,
  };
  for (const update of dependabot.updates) {
    const cooldown = update.cooldown?.["default-days"];
    days[`.github/dependabot.yml ${update["package-ecosystem"]} cooldown - 1`] = cooldown === undefined ? undefined : cooldown - 1;
  }
  const expected = days["mise.toml settings.minimum_release_age"];
  expect(Number.isInteger(expected)).toBe(true);
  expect(days).toEqual(Object.fromEntries(Object.keys(days).map((key) => [key, expected])));
});

test("Mise pins the same Rust toolchain as rust-toolchain.toml", () => {
  const toolchain = toml("rust-toolchain.toml").toolchain as { channel: string; components: string[]; profile: string; targets: string[] };
  const rust = toml("mise.toml").tools.rust as { version: string; components: string[]; profile: string; targets: string[] };
  const locked = (toml("mise.lock").tools.rust as { version: string }[]).map(({ version }) => version);
  expect({ version: rust.version, components: [...rust.components].sort(), profile: rust.profile, targets: [...rust.targets].sort() })
    .toEqual({ version: toolchain.channel, components: [...toolchain.components].sort(), profile: toolchain.profile, targets: [...toolchain.targets].sort() });
  expect(locked).toEqual([toolchain.channel]);
});

test("the Rust lint, type-check, and test tasks build the GPUI view tests", () => {
  // Those tests compile only with this feature, so a task without it would
  // skip them and still pass.
  const tasks = toml("mise.toml").tasks;
  const commands: Record<string, string | undefined> = {
    lint: tasks.lint.run,
    typecheck: tasks.typecheck.run,
    // test:rust runs nextest through the wrapper, which owns its arguments.
    "test:rust": tasks["test:rust"].run === "bun scripts/test-rust.ts workspace" ? nextestArgs("workspace").join(" ") : undefined,
  };
  const enabled = Object.fromEntries(Object.entries(commands).map(([name, command]) =>
    [name, /--features (\S+,)?huterm-gpui\/test-support(,|\s)/.test(command ?? "")]));
  expect(enabled).toEqual({ lint: true, typecheck: true, "test:rust": true });
});

test("no source sets a Metal layer's display sync", async () => {
  // Presenting to external displays without sync matches a macOS kernel panic;
  // see "macOS frame pacing" in docs/agents/window-presentation.md.
  const offenders: string[] = [];
  for (const root of ["crates", "third-party/vendor"]) {
    for await (const file of new Bun.Glob("**/*.{rs,m,mm,swift}").scan(join(repoRoot, root))) {
      const source = read(join(root, file));
      // Sync is on by default, so nothing needs to set it at all.
      if (/setDisplaySyncEnabled|displaySyncEnabled\s*=(?!=)/.test(source)) offenders.push(join(root, file));
    }
  }
  expect(offenders).toEqual([]);
});
