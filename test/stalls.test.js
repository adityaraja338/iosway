// The stall watchdog: a blocked event loop is logged with how long it lasted
// and what was running; normal timer jitter isn't.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { watchStalls } from '../src/agent/stalls.js';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const block = (ms) => {
  const end = Date.now() + ms;
  while (Date.now() < end);
};

test('a blocked event loop is logged with its length and the work in progress', async () => {
  const lines = [];
  const stop = watchStalls({ intervalMs: 50, thresholdMs: 300, log: (m) => lines.push(m), during: () => 'run step "Launching"' });
  try {
    await sleep(120);
    block(600);
    await sleep(150);
  } finally {
    stop();
  }
  assert.equal(lines.length, 1, lines.join('\n'));
  // A busy loop: the CPU was in use for about the whole gap.
  assert.match(lines[0], /^the agent was blocked for 0\.[5-9] s \(run step "Launching"\); it used 0\.[4-9] s of CPU meanwhile$/);
});

test('short delays and an idle agent log nothing', async () => {
  const lines = [];
  const stop = watchStalls({ intervalMs: 50, thresholdMs: 300, log: (m) => lines.push(m) });
  try {
    await sleep(100);
    block(100);
    await sleep(150);
  } finally {
    stop();
  }
  assert.deepEqual(lines, []);
});
