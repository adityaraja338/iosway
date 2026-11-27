// `devbridge-host setup` (check, then fix what it can) and `doctor` (check only).
// The checks themselves live in checks.js.
import readline from 'node:readline';
import { parseArgs } from 'node:util';
import { VERSION, color } from '../common.js';
import { CHECKS, checkById, newContext, publicResult, runCheck, runChecks, selectChecks, unknownIds } from './checks.js';
import { runInteractive } from './exec.js';
import { uid } from './paths.js';

const USAGE = 'Usage: devbridge-host setup [--check] [--yes] [--download] [--only ids] [--skip ids] [--json]';
const DOCTOR_USAGE = 'Usage: devbridge-host doctor [--json]';
const ROOT_REFUSAL = "Don't run setup with sudo; it asks when it needs to.";

const SYMBOL = {
  ok: () => color.green('✓'),
  warn: () => color.yellow('!'),
  fail: () => color.red('✗'),
  skipped: () => color.dim('-'),
};

const quote = (s) => (/^[\w@%+=:,./-]+$/.test(s) ? s : `'${String(s).replace(/'/g, "'\\''")}'`);
const commandText = (cmd, sudo) => (cmd.text ?? `${sudo ? 'sudo ' : ''}${cmd.map(quote).join(' ')}`);

function usage(msg, text = USAGE) {
  console.error(color.red(`✗ ${msg}`));
  console.error(text);
  return 64;
}

function parse(args, options, text) {
  try {
    return { values: parseArgs({ args, options, strict: true, allowPositionals: false }).values };
  } catch (err) {
    return { error: usage(err.message, text) };
  }
}

const isInteractive = () => process.env.DEVBRIDGE_ASSUME_TTY === '1' || Boolean(process.stdin.isTTY && process.stdout.isTTY);

// ---- output ---------------------------------------------------------------------

// hints: also show a fix's commands under the line (doctor, which runs none).
function printResult(r, width, { hints = false } = {}) {
  const detail = r.status === 'ok' ? color.dim(r.detail) : r.detail;
  const pad = `  ${' '.repeat(width)}  `;
  console.log(`${SYMBOL[r.status]()} ${r.title.padEnd(width)}  ${detail}`);
  if (r.manual) console.log(`${pad}${color.cyan(r.manual)}`);
  else if (hints && r.status !== 'skipped' && r.fix?.commands) {
    console.log(`${pad}${color.cyan(`Fix: ${r.fix.commands.map((c) => commandText(c, r.fix.sudo)).join(' && ')}`)}`);
  }
}

function printResults(results, opts) {
  const width = Math.max(...results.map((r) => r.title.length));
  for (const r of results) printResult(r, width, opts);
}

function fixLine(r) {
  const fix = checkById(r.id).fix;
  const tags = [fix.sudo && 'admin password', fix.slow && 'slow'].filter(Boolean);
  const head = `${fix.what}${tags.length ? color.yellow(` (${tags.join(', ')})`) : ''}`;
  const cmds = r.fix.commands
    ? r.fix.commands.map((c) => commandText(c, fix.sudo)).join(' && ')
    : `worked out once ${r.detail.replace(/^Waiting for: /, '')} is done`;
  return `${head}\n       ${color.dim(cmds)}`;
}

function printJson(results) {
  const ok = results.every((r) => r.status === 'ok');
  console.log(JSON.stringify({ version: VERSION, ok, checks: results.map(publicResult) }, null, 2));
}

// ---- prompts --------------------------------------------------------------------

// Answers come from stdin one line each, so tests can pipe them in. EOF answers ''.
function prompter() {
  const lines = [];
  const waiting = [];
  let ended = false;
  const rl = readline.createInterface({ input: process.stdin, terminal: false });
  rl.on('line', (line) => (waiting.length ? waiting.shift()(line) : lines.push(line)));
  rl.on('close', () => {
    ended = true;
    while (waiting.length) waiting.shift()('');
  });
  return {
    async ask(question, defaultYes) {
      process.stdout.write(`${question} ${defaultYes ? '[Y/n]' : '[y/N]'} `);
      const answer = lines.length ? lines.shift() : ended ? '' : await new Promise((resolve) => waiting.push(resolve));
      if (!process.stdin.isTTY) process.stdout.write(`${answer}\n`);
      const a = answer.trim().toLowerCase();
      return a ? a === 'y' || a === 'yes' : defaultYes;
    },
    close() {
      rl.close();
      process.stdin.pause();
    },
  };
}

// ---- setup ----------------------------------------------------------------------

export async function setupCmd(args = []) {
  const { values: opts, error } = parse(args, {
    check: { type: 'boolean' },
    yes: { type: 'boolean', short: 'y' },
    download: { type: 'boolean' },
    only: { type: 'string', multiple: true },
    skip: { type: 'string', multiple: true },
    json: { type: 'boolean' },
  });
  if (error) return error;
  if (opts.json && !opts.check) return usage('--json only works with --check (setup asks questions and runs commands otherwise).');
  const unknown = unknownIds(opts.only, opts.skip);
  if (unknown.length) return usage(`Unknown check: ${unknown.join(', ')}. Checks: ${CHECKS.map((c) => c.id).join(', ')}`);
  if (uid() === 0) {
    console.error(color.red(`✗ ${ROOT_REFUSAL}`));
    return 1;
  }

  const tty = isInteractive();
  const checkOnly = opts.check || (!tty && !opts.yes);
  const ctx = newContext();
  const results = await runChecks({ scope: 'setup', only: opts.only, skip: opts.skip, ctx });
  const pending = (list) => list.filter((r) => r.status !== 'ok');

  if (opts.json) {
    printJson(results);
    return pending(results).length ? 2 : 0;
  }
  console.log(color.bold(`devbridge-host setup ${VERSION}\n`));
  printResults(results);

  const fixable = results.filter((r) => r.status !== 'ok' && r.fix);
  if (!pending(results).length) {
    console.log(color.green('\nAll set.'));
    return 0;
  }
  if (!fixable.length) {
    console.log(color.yellow('\nNothing here can be fixed automatically; see the notes above.'));
    return 2;
  }

  console.log(`\nSetup can fix ${fixable.length === 1 ? 'this' : 'these'}:`);
  fixable.forEach((r, i) => console.log(`  ${String(i + 1).padStart(2)}. ${fixLine(r)}`));
  if (checkOnly) {
    if (!opts.check) console.log(color.dim('\n(No terminal to ask in, so nothing was changed.)'));
    console.log(`\nRun ${color.cyan('devbridge-host setup')} to apply them${fixable.some((r) => checkById(r.id).fix.slow) ? `, or ${color.cyan('devbridge-host setup --yes --download')} to apply them all without asking` : ''}.`);
    return 2;
  }

  // Which fixes to run: one question for the ordinary ones, one each for the
  // slow (download) and confirm-flagged ones. --yes answers all but the slow
  // ones, which need --download (or a yes in a terminal).
  const approved = new Set();
  let ordinaryApproved = false;
  const fixOf = (r) => checkById(r.id).fix;
  const ordinary = fixable.filter((r) => !fixOf(r).slow && !fixOf(r).confirm);
  const special = fixable.filter((r) => !ordinary.includes(r));
  const prompts = tty && (!opts.yes || special.some((r) => fixOf(r).slow && !opts.download)) ? prompter() : null;
  try {
    console.log('');
    if (ordinary.length) {
      const except = special.length ? ` (${special.map((r) => fixOf(r).what.toLowerCase()).join('; ')}: asked next)` : '';
      if (opts.yes || await prompts.ask(`Apply ${special.length ? 'the other fixes' : 'these fixes'}${except}?`, true)) {
        for (const r of ordinary) approved.add(r.id);
        ordinaryApproved = true;
      }
    }
    for (const r of special) {
      const fix = fixOf(r);
      const yes = fix.slow
        ? opts.download || (prompts ? await prompts.ask(`${fix.what}? It can take a while.`, false) : false)
        : opts.yes || await prompts.ask(`${fix.what}?`, true);
      if (yes) approved.add(r.id);
    }
  } finally {
    prompts?.close();
  }

  if (!approved.size) {
    console.log(color.yellow('Nothing changed.'));
    return 2;
  }

  // One password prompt up front; the sudo fixes after it reuse it.
  let sudoOk = true;
  if (fixable.some((r) => approved.has(r.id) && fixOf(r).sudo)) {
    console.log(color.dim('Some fixes need your admin password.'));
    sudoOk = (await runInteractive('sudo', ['-v'])) === 0;
    if (!sudoOk) console.log(color.red('✗ sudo did not accept the password; the fixes that need it were not run.'));
  }

  // Run the approved fixes in check order. Once a fix has run, the checks after
  // it are run again first: it may have unblocked or already fixed them.
  let failed = !sudoOk;
  let changed = false;
  const width = Math.max(...results.map((r) => r.title.length));
  const final = [];
  for (const check of selectChecks({ scope: 'setup', only: opts.only, skip: opts.skip })) {
    const before = ctx.results[check.id];
    let r = changed ? await runCheck(check, ctx) : before;
    const fix = check.fix;
    // An earlier fix can break a check that passed (removing the old LaunchAgent
    // stops the agent that answered), so its fix goes with the ordinary ones.
    if (before.status === 'ok' && r.status !== 'ok' && ordinaryApproved && fix && !fix.slow && !fix.confirm) {
      approved.add(check.id);
    }
    if (r.status === 'ok' || r.status === 'skipped' || !approved.has(check.id) || !r.fix?.commands || (fix.sudo && !sudoOk)) {
      final.push(r);
      continue;
    }
    console.log(color.bold(`\n→ ${fix.what}`));
    let code = 0;
    for (const cmd of r.fix.commands) {
      console.log(color.dim(`  $ ${commandText(cmd, fix.sudo)}`));
      if (cmd.run) code = await cmd.run();
      else code = fix.sudo ? await runInteractive('sudo', cmd) : await runInteractive(cmd[0], cmd.slice(1));
      if (code !== 0) break;
    }
    changed = true;
    r = await runCheck(check, ctx);
    // A wall-clock deadline: each re-check can itself take a while (a /health timeout).
    const deadline = Date.now() + (fix.settleMs || 0);
    if (code === 0 && r.status !== 'ok' && Date.now() < deadline) console.log(color.dim('  waiting for the agent to answer…'));
    while (code === 0 && r.status !== 'ok' && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, Math.min(500, Math.max(0, deadline - Date.now()))));
      r = await runCheck(check, ctx);
    }
    if (code !== 0 || r.status !== 'ok') {
      failed = true;
      if (code !== 0) r.detail = `${r.detail} (the fix exited with code ${code})`;
    }
    printResult(r, width);
    final.push(r);
  }

  const left = pending(final);
  console.log('');
  if (failed) {
    console.log(color.red('✗ Some fixes did not work; see above.'));
    printResults(left);
    return 1;
  }
  if (left.length) {
    console.log(color.yellow('Still to do:'));
    printResults(left);
    if (left.some((r) => r.id === 'ios-runtime') && !approved.has('ios-runtime')) {
      console.log(`\nTo download the iOS runtime: ${color.cyan('devbridge-host setup --yes --download')}`);
    }
    return 2;
  }
  console.log(color.green('✓ All set.'));
  return 0;
}

// ---- doctor ---------------------------------------------------------------------

export async function doctorCmd(args = []) {
  const { values: opts, error } = parse(args, { json: { type: 'boolean' } }, DOCTOR_USAGE);
  if (error) return error;
  const results = await runChecks({ scope: 'doctor' });
  const code = results.some((r) => r.status === 'fail') ? 1 : 0;
  if (opts.json) {
    printJson(results);
    return code;
  }
  console.log(color.bold(`devbridge-host doctor ${VERSION}\n`));
  printResults(results, { hints: true });
  const fails = results.filter((r) => r.status === 'fail').length;
  const warns = results.filter((r) => r.status === 'warn').length;
  console.log('');
  if (fails) {
    const fixable = results.some((r) => r.status !== 'ok' && r.fix && checkById(r.id).in.includes('setup'));
    console.log(color.red(`✗ ${fails} problem${fails === 1 ? '' : 's'}${warns ? ` and ${warns} warning${warns === 1 ? '' : 's'}` : ''}.${fixable ? ' Run devbridge-host setup to fix what it can.' : ''}`));
  } else if (warns) {
    console.log(color.yellow(`! Working, with ${warns} warning${warns === 1 ? '' : 's'}.`));
  } else {
    console.log(color.green('✓ Everything looks good.'));
  }
  return code;
}

