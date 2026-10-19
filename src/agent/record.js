// Screen recordings: an MP4 of a simulator's screen, made on the Mac and handed
// to the PC when it stops. Recorded by idb_companion (the same framebuffer the
// live view reads, so the two run side by side); `simctl io recordVideo` when the
// companion can't.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { agentEnv } from './exec.js';
import { companionFor } from './live.js';

const log = (msg) => console.log(`[${new Date().toISOString()}] record: ${msg}`);
// A recording nobody stops ends here, so a forgotten one can't fill the disk.
const MAX_MS = 15 * 60 * 1000;
// One that ended that way waits this long for the PC to collect it.
const KEEP_MS = 10 * 60 * 1000;

const recordings = new Map(); // udid -> { file, finish, capTimer, keepTimer }

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function within(promise, ms, what) {
  let timer;
  return Promise.race([promise, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${what} timed out`)), ms); })])
    .finally(() => clearTimeout(timer));
}
const hasData = (file) => { try { return fs.statSync(file).size > 0; } catch { return false; } };

// Starts the companion's record RPC; resolves to a function that stops it.
async function viaCompanion(udid, file) {
  const { client } = await companionFor(udid);
  const call = client.record();
  const chunks = [];
  const ended = new Promise((resolve, reject) => {
    call.on('data', (r) => { if (r.payload?.data?.length) chunks.push(r.payload.data); });
    call.on('error', reject);
    call.on('end', resolve);
  });
  ended.catch(() => {});
  call.write({ start: { file_path: file } });
  // A companion that can't record (too old, no disk) says so straight away.
  await Promise.race([ended.then(() => { throw new Error('the companion ended the recording at once'); }), sleep(800)]);
  return async () => {
    call.write({ stop: {} });
    call.end();
    await within(ended, 30000, 'Finishing the recording');
    // The companion writes to file_path; one that sends the video back instead
    // sends it gzipped unless it says otherwise.
    if (!hasData(file) && chunks.length) {
      const data = Buffer.concat(chunks);
      let video = data;
      try { video = zlib.gunzipSync(data); } catch { /* not compressed */ }
      fs.writeFileSync(file, video);
    }
  };
}

async function viaSimctl(udid, file) {
  const child = spawn('xcrun', ['simctl', 'io', udid, 'recordVideo', '--codec=h264', '--force', file], {
    env: agentEnv(), stdio: ['ignore', 'pipe', 'pipe'],
  });
  let out = '';
  const exited = new Promise((resolve) => {
    child.on('error', (e) => { out += e.message; resolve(-1); });
    child.on('close', resolve);
  });
  const started = new Promise((resolve) => {
    const watch = (d) => { out += d; if (/Recording started/i.test(out)) resolve(); };
    child.stdout.on('data', watch);
    child.stderr.on('data', watch);
  });
  await Promise.race([started, exited.then((code) => { throw new Error(`simctl couldn't record (code ${code}): ${out.trim().slice(-300)}`); }), sleep(5000)]);
  return async () => {
    // simctl finishes the file on Ctrl+C.
    child.kill('SIGINT');
    await within(exited, 30000, 'Finishing the recording');
  };
}

export async function startRecording(udid) {
  const old = recordings.get(udid);
  if (old && !old.finished) throw new Error('This simulator is already recording');
  if (old) discardRecording(udid);
  const file = path.join(os.tmpdir(), `devbridge-rec-${udid}-${Date.now()}.mp4`);
  let stop;
  try {
    stop = await viaCompanion(udid, file);
    log(`recording ${udid} through idb_companion`);
  } catch (err) {
    log(`idb_companion can't record ${udid} (${err.details || err.message}); using simctl`);
    stop = await viaSimctl(udid, file);
    log(`recording ${udid} through simctl`);
  }
  const rec = { file, finished: false, stopping: null, keepTimer: null };
  rec.finish = () => (rec.stopping ??= stop().finally(() => {
    rec.finished = true;
    clearTimeout(rec.capTimer);
  }));
  rec.capTimer = setTimeout(() => {
    log(`recording ${udid} reached ${MAX_MS / 60000} minutes; stopping it`);
    rec.finish().catch((e) => log(`stopping ${udid} failed: ${e.message}`));
    rec.keepTimer = setTimeout(() => discardRecording(udid), KEEP_MS);
  }, MAX_MS);
  recordings.set(udid, rec);
}

// Stops the recording and returns the MP4.
export async function stopRecording(udid) {
  const rec = recordings.get(udid);
  if (!rec) throw new Error("This simulator isn't recording");
  try {
    await rec.finish();
    if (!hasData(rec.file)) throw new Error('The recording came out empty');
    return fs.readFileSync(rec.file);
  } finally {
    discardRecording(udid);
  }
}

// Ends a recording without keeping it (its window went away).
export function discardRecording(udid) {
  const rec = recordings.get(udid);
  if (!rec) return;
  recordings.delete(udid);
  clearTimeout(rec.capTimer);
  clearTimeout(rec.keepTimer);
  rec.finish().catch(() => {}).finally(() => fs.rmSync(rec.file, { force: true }));
}

export function discardAllRecordings() {
  for (const udid of [...recordings.keys()]) discardRecording(udid);
}
