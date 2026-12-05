// iosway-host clean: the plan, what --yes deletes, the opt-ins, busy refusal
// and the path-safety guard. Each run is a child process (test/helpers/run-clean.mjs)
// because agentHome and the home folder are read at import time.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const runner = path.join(testDir, 'helpers', 'run-clean.mjs');
const fakesDir = path.join(testDir, 'fakes');
const DAY = 24 * 60 * 60 * 1000;
const temps = [];

after(() => {
  for (const t of temps) fs.rmSync(t, { recursive: true, force: true, maxRetries: 5 });
});

function writeFile(file, bytes) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, Buffer.alloc(bytes, 1));
}

function setTime(p, t) {
  fs.utimesSync(p, new Date(t), new Date(t));
}

// Two projects: "active" (run yesterday) and "idle" (run 30 days ago), each with
// builds of different ages and DerivedData; plus Xcode's own DerivedData and
// `unavailable` unavailable simulators in the fake state.
function seed({ unavailable = 3, status } = {}) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'iosway-clean-'));
  temps.push(tmp);
  const home = path.join(tmp, 'agent');
  const userHome = path.join(tmp, 'home');
  const now = Date.now();
  const project = (id, lastRunAt, builds) => {
    const base = path.join(home, 'projects', id);
    writeFile(path.join(base, 'src', 'app.json'), 10);
    writeFile(path.join(base, 'DerivedData', 'Build', 'Products', 'big.o'), 50_000);
    builds.forEach(([hash, ageDays]) => {
      const dir = path.join(base, 'builds', hash);
      writeFile(path.join(dir, 'App.app', 'App'), 20_000);
      setTime(dir, now - ageDays * DAY);
    });
    fs.writeFileSync(path.join(base, 'state.json'), JSON.stringify({ manifest: {}, pending: [], lockHash: null, lastRun: { udid: 'U', bundleId: 'b', executable: 'App', at: lastRunAt } }));
  };
  project('active', now - DAY, [['a-new', 0], ['a-mid', 2], ['a-old', 5]]);
  project('idle', now - 30 * DAY, [['i-new', 30], ['i-old', 40]]);
  writeFile(path.join(userHome, 'Library', 'Developer', 'Xcode', 'DerivedData', 'Other-xyz', 'Build', 'x.o'), 30_000);
  if (status) fs.writeFileSync(path.join(home, 'agent-status.json'), JSON.stringify(status));
  const stateFile = path.join(tmp, 'fake-state.json');
  fs.writeFileSync(stateFile, JSON.stringify({ unavailableDevices: unavailable, diskFreeKB: 200_000_000 }));
  const fakeLog = path.join(tmp, 'fake-calls.jsonl');
  fs.writeFileSync(fakeLog, '');

  const env = { ...process.env, IOSWAY_HOME: home, HOME: userHome, USERPROFILE: userHome, IOSWAY_FAKE_TOOLS: fakesDir, IOSWAY_FAKE_STATE: stateFile, IOSWAY_FAKE_LOG: fakeLog, NO_COLOR: '1' };
  for (const k of ['IOSWAY_FAKE_FAIL', 'IOSWAY_ASSUME_TTY', 'IOSWAY_LOG_FILE', 'CLEAN_GUARD', 'CLEAN_BUSY_AT']) delete env[k];
  const projectDir = (id, ...rest) => path.join(home, 'projects', id, ...rest);
  return {
    tmp,
    home,
    userHome,
    projectDir,
    xcodeDD: path.join(userHome, 'Library', 'Developer', 'Xcode', 'DerivedData'),
    clean(args = [], { input, extraEnv = {} } = {}) {
      const r = spawnSync(process.execPath, [runner, ...args], { env: { ...env, ...extraEnv }, input: input ?? '', encoding: 'utf8' });
      return { code: r.status, stdout: r.stdout, stderr: r.stderr };
    },
    json(args = []) {
      const r = this.clean([...args, '--json']);
      assert.equal(r.code, 0, r.stderr);
      return JSON.parse(r.stdout);
    },
    calls() {
      return fs.readFileSync(fakeLog, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    },
  };
}

const exists = (p) => fs.existsSync(p);
const summary = (items) => items.map((i) => `${i.kind}:${i.project || ''}:${i.path ? path.basename(i.path) : i.command.join(' ')}`).sort();

test('a dry run lists the plan with sizes and deletes nothing', () => {
  const s = seed();
  const r = s.clean(['--dry-run']);
  assert.equal(r.code, 0, r.stderr);
  assert.match(r.stdout, /Free disk: 200 GB/);
  assert.match(r.stdout, /Old builds \(keeping the newest 1 per project\):/);
  assert.match(r.stdout, /active {2}builds\/a-mid +\d/);
  assert.match(r.stdout, /active {2}builds\/a-old/);
  assert.match(r.stdout, /idle {4}builds\/i-old/);
  // 50 KB of files plus the folders' own sizes, which depend on the filesystem
  // (0 on NTFS, a few hundred bytes on APFS, 4 KB each on ext4).
  assert.match(r.stdout, /DerivedData of projects idle over 14 days:\n {2}idle {2}DerivedData +[5-6]\d\.\d KB/);
  assert.match(r.stdout, /Unavailable simulators:\n {2}3 devices \(xcrun simctl delete unavailable\)/);
  assert.match(r.stdout, /Total: /);
  assert.match(r.stdout, /Dry run: nothing was deleted/);
  assert.doesNotMatch(r.stdout, /Xcode's DerivedData/);
  for (const p of ['a-mid', 'a-old']) assert.ok(exists(s.projectDir('active', 'builds', p)));
  assert.ok(exists(s.projectDir('idle', 'DerivedData')));
  assert.ok(!s.calls().some((c) => c.cmd === 'xcrun' && c.args[1] === 'delete'));

  const plan = s.json(['--dry-run']);
  assert.equal(plan.dryRun, true);
  assert.equal(plan.freedBytes, 0);
  assert.deepEqual(summary(plan.items), [
    'derived-data:idle:DerivedData',
    'old-build:active:a-mid',
    'old-build:active:a-old',
    'old-build:idle:i-old',
    'unavailable-simulators::xcrun simctl delete unavailable',
  ]);
  const dd = plan.items.find((i) => i.kind === 'derived-data');
  assert.ok(dd.bytes >= 50_000, `DerivedData size ${dd.bytes}`);
  assert.ok(plan.items.filter((i) => i.kind === 'old-build').every((i) => i.bytes >= 20_000));
});

test('without a terminal and without --yes it is a dry run', () => {
  const s = seed();
  const r = s.clean([]);
  assert.equal(r.code, 0, r.stderr);
  assert.match(r.stdout, /Run with --yes to delete/);
  assert.ok(exists(s.projectDir('active', 'builds', 'a-old')));
});

test('--yes deletes exactly the plan and keeps the newest build and active DerivedData', () => {
  const s = seed();
  const plan = s.json(['--dry-run']);
  const res = s.json(['--yes']);
  assert.equal(res.dryRun, false);
  assert.deepEqual(summary(res.items), summary(plan.items));
  assert.equal(res.freedBytes, plan.items.reduce((n, i) => n + i.bytes, 0));
  for (const i of plan.items.filter((i) => i.path)) assert.ok(!exists(i.path), `${i.path} should be gone`);
  assert.ok(exists(s.projectDir('active', 'builds', 'a-new', 'App.app', 'App')));
  assert.ok(exists(s.projectDir('idle', 'builds', 'i-new')));
  assert.ok(exists(s.projectDir('active', 'DerivedData', 'Build', 'Products', 'big.o')));
  assert.ok(exists(s.projectDir('idle', 'src', 'app.json')));
  assert.ok(exists(path.join(s.xcodeDD, 'Other-xyz')));
  assert.ok(s.calls().some((c) => c.cmd === 'xcrun' && c.args.join(' ') === 'simctl delete unavailable'));

  const again = s.json(['--yes']);
  assert.deepEqual(again.items, []);
});

test('the plain output reports freed space and free disk before and after', () => {
  const s = seed();
  const r = s.clean(['--yes']);
  assert.equal(r.code, 0, r.stderr);
  assert.match(r.stdout, /Freed \d+(\.\d)? KB\./);
  assert.match(r.stdout, /Free disk: 200 GB \(was 200 GB\)/);
});

test('a terminal asks first: no keeps everything, y deletes', () => {
  const s = seed();
  const tty = { extraEnv: { IOSWAY_ASSUME_TTY: '1' } };
  const no = s.clean([], { ...tty, input: 'n\n' });
  assert.equal(no.code, 0, no.stderr);
  assert.match(no.stdout, /Delete these\? \[y\/N\]/);
  assert.match(no.stdout, /Nothing was deleted/);
  assert.ok(exists(s.projectDir('active', 'builds', 'a-old')));
  const yes = s.clean([], { ...tty, input: 'y\n' });
  assert.equal(yes.code, 0, yes.stderr);
  assert.ok(!exists(s.projectDir('active', 'builds', 'a-old')));
  // --dry-run never asks, even in a terminal.
  const dry = s.clean(['--dry-run'], tty);
  assert.doesNotMatch(dry.stdout, /\[y\/N\]/);
});

test('--keep-builds 2 keeps two builds per project', () => {
  const s = seed();
  const res = s.json(['--yes', '--keep-builds', '2']);
  assert.deepEqual(summary(res.items.filter((i) => i.kind === 'old-build')), ['old-build:active:a-old']);
  assert.ok(exists(s.projectDir('active', 'builds', 'a-mid')));
  assert.ok(!exists(s.projectDir('active', 'builds', 'a-old')));
  assert.ok(exists(s.projectDir('idle', 'builds', 'i-old')));
});

test('--idle-days moves the idle line', () => {
  const s = seed();
  const plan = s.json(['--dry-run', '--idle-days=60']);
  assert.ok(!plan.items.some((i) => i.kind === 'derived-data'));
});

test('--projects removes the idle project only', () => {
  const s = seed();
  const res = s.json(['--yes', '--projects']);
  const projects = res.items.filter((i) => i.kind === 'project');
  assert.deepEqual(projects.map((i) => i.project), ['idle']);
  // The whole project replaces its separate build and DerivedData items.
  assert.ok(!res.items.some((i) => i.project === 'idle' && i.kind !== 'project'));
  assert.ok(projects[0].bytes >= 50_000 + 2 * 20_000);
  assert.ok(!exists(s.projectDir('idle')));
  assert.ok(exists(s.projectDir('active', 'src', 'app.json')));
  assert.ok(exists(s.projectDir('active', 'builds', 'a-new')));
});

test("Xcode's DerivedData is left alone unless --xcode-derived-data", () => {
  const s = seed();
  const plain = s.json(['--yes']);
  assert.ok(!plain.items.some((i) => i.kind === 'xcode-derived-data'));
  assert.ok(exists(path.join(s.xcodeDD, 'Other-xyz')));
  const dry = s.clean(['--dry-run', '--xcode-derived-data']);
  assert.match(dry.stdout, /Xcode's DerivedData \(--xcode-derived-data\):\n {2}Other-xyz +\d/);
  const res = s.json(['--yes', '--xcode-derived-data']);
  assert.deepEqual(summary(res.items), ['xcode-derived-data::Other-xyz']);
  assert.ok(res.items[0].bytes >= 30_000);
  assert.ok(!exists(path.join(s.xcodeDD, 'Other-xyz')));
  assert.ok(exists(s.xcodeDD), 'the DerivedData folder itself stays');
});

test('unavailable simulators: listed with their count, deleted with simctl', () => {
  const s = seed({ unavailable: 4 });
  const plan = s.json(['--dry-run']);
  const sims = plan.items.find((i) => i.kind === 'unavailable-simulators');
  assert.equal(sims.count, 4);
  assert.equal(sims.bytes, 0);
  assert.ok(s.calls().some((c) => c.cmd === 'xcrun' && c.args.join(' ') === 'simctl list devices unavailable -j'));
  s.json(['--yes']);
  assert.ok(s.calls().some((c) => c.cmd === 'xcrun' && c.args.join(' ') === 'simctl delete unavailable'));
  const after = s.json(['--dry-run']);
  assert.ok(!after.items.some((i) => i.kind === 'unavailable-simulators'));

  const none = seed({ unavailable: 0 }).json(['--dry-run']);
  assert.ok(!none.items.some((i) => i.kind === 'unavailable-simulators'));
});

test('refuses while a run or sync is active, unless --force', () => {
  // The host writes what holds its locks: one label per session, joined.
  const s = seed({ status: { pid: process.pid, port: 7878, busy: 'app-a from PC-A, app-b from PC-B' } });
  const r = s.clean(['--yes']);
  assert.equal(r.code, 1);
  assert.match(r.stderr, /The host is busy \(app-a from PC-A, app-b from PC-B\)\. Try again when it finishes, or use --force\./);
  assert.ok(exists(s.projectDir('active', 'builds', 'a-old')));
  const forced = s.clean(['--yes', '--force']);
  assert.equal(forced.code, 0, forced.stderr);
  assert.ok(!exists(s.projectDir('active', 'builds', 'a-old')));
});

test('the agent becoming busy after the plan stops the clean before anything goes', () => {
  const s = seed();
  const r = s.clean(['--yes'], { extraEnv: { CLEAN_BUSY_AT: 'plan' } });
  assert.equal(r.code, 1);
  assert.match(r.stderr, /The host became busy, stopped; run clean again later\./);
  for (const p of ['a-mid', 'a-old']) assert.ok(exists(s.projectDir('active', 'builds', p)));
  assert.ok(exists(s.projectDir('idle', 'builds', 'i-old')));
  assert.ok(exists(s.projectDir('idle', 'DerivedData')));
  assert.ok(!s.calls().some((c) => c.cmd === 'xcrun' && c.args[1] === 'delete'));
});

test('the agent becoming busy between items stops after the current one', () => {
  const s = seed();
  const r = s.clean(['--yes'], { extraEnv: { CLEAN_BUSY_AT: 'item' } });
  assert.equal(r.code, 1);
  assert.match(r.stderr, /The host became busy, stopped; run clean again later\. Freed .* so far\./);
  const planned = [s.projectDir('active', 'builds', 'a-mid'), s.projectDir('active', 'builds', 'a-old'), s.projectDir('idle', 'builds', 'i-old'), s.projectDir('idle', 'DerivedData')];
  const deleted = planned.filter((p) => !exists(p)).length + (s.calls().some((c) => c.cmd === 'xcrun' && c.args[1] === 'delete') ? 1 : 0);
  assert.equal(deleted, 1, 'only the first item went');
});

test('--force cleans even when the agent becomes busy', () => {
  const s = seed();
  const r = s.clean(['--yes', '--force'], { extraEnv: { CLEAN_BUSY_AT: 'plan' } });
  assert.equal(r.code, 0, r.stderr);
  assert.ok(!exists(s.projectDir('active', 'builds', 'a-old')));
});

test('a busy flag from a dead agent does not block', () => {
  const dead = spawnSync(process.execPath, ['-e', 'process.stdout.write(String(process.pid))'], { encoding: 'utf8' });
  const s = seed({ status: { pid: Number(dead.stdout), busy: 'sync' } });
  assert.equal(s.clean(['--yes']).code, 0);
});

test('usage errors exit 64', () => {
  const s = seed();
  for (const args of [['--bogus'], ['--keep-builds'], ['--keep-builds', 'x'], ['--idle-days', '-1']]) {
    const r = s.clean(args);
    assert.equal(r.code, 64, `${args.join(' ')}: ${r.stderr}`);
    assert.match(r.stderr, /Usage: iosway-host clean/);
  }
});

test('nothing to clean exits 0', () => {
  const s = seed({ unavailable: 0 });
  fs.rmSync(path.join(s.home, 'projects'), { recursive: true });
  const r = s.clean(['--yes']);
  assert.equal(r.code, 0, r.stderr);
  assert.match(r.stdout, /Nothing to clean\./);
});

test('the path guard only allows paths strictly inside the allowed roots', () => {
  const s = seed();
  const roots = [path.join(s.home, 'projects'), s.xcodeDD];
  const projects = path.join(s.home, 'projects');
  const cases = [
    [s.projectDir('active', 'builds', 'a-old'), roots],
    [path.join(s.xcodeDD, 'Other-xyz'), roots],
    [s.projectDir('active', 'builds', 'a-old'), null], // default roots from the env
    [path.join(s.home, 'agent.json'), roots],
    [projects, roots],
    [path.join(projects, '..', 'agent-status.json'), roots],
    [path.join(s.tmp, 'elsewhere'), roots],
    [path.parse(s.tmp).root, roots],
    ['', roots],
  ];
  const r = s.clean([], { extraEnv: { CLEAN_GUARD: JSON.stringify(cases) } });
  assert.equal(r.code, 0, r.stderr);
  const out = r.stdout.trim().split('\n').map((l) => JSON.parse(l));
  assert.equal(out.length, cases.length);
  assert.deepEqual(out.slice(0, 3).map((o) => o.ok), [cases[0][0], cases[1][0], cases[2][0]].map((p) => path.resolve(p)));
  for (const o of out.slice(3)) assert.match(o.error || '', /^Refusing to delete/);
});

test('the path guard refuses a target reached through a symlinked folder', (t) => {
  const s = seed();
  const outside = path.join(s.tmp, 'outside');
  writeFile(path.join(outside, 'keep.txt'), 10);
  const link = s.projectDir('linked');
  try {
    fs.symlinkSync(outside, link, 'junction');
  } catch (err) {
    t.skip(`no symlinks here: ${err.code}`);
    return;
  }
  const r = s.clean([], { extraEnv: { CLEAN_GUARD: JSON.stringify([[path.join(link, 'keep.txt'), null]]) } });
  assert.match(JSON.parse(r.stdout.trim()).error, /is a symlink/);
  // A symlinked project folder is never planned or followed.
  const res = s.json(['--yes', '--projects', '--idle-days', '0']);
  assert.ok(!res.items.some((i) => i.project === 'linked'));
  assert.ok(exists(path.join(outside, 'keep.txt')));
});
