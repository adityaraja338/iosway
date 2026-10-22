// Logs when the agent's event loop was blocked: a timer that should fire every
// `intervalMs` notices how late it is. While blocked, the agent answers no
// heartbeats, so a PC gives up on it ("Lost the connection to the Mac"); this
// line in the log says for how long, and what the agent was doing.
// The CPU time tells the two causes apart: code blocking the loop keeps the CPU
// busy for about the whole gap, while a Mac that stalled (or never scheduled the
// agent) leaves it near zero.
const defaultLog = (msg) => console.log(`[${new Date().toISOString()}] stall: ${msg}`);

const cpuMs = () => {
  const { user, system } = process.cpuUsage();
  return (user + system) / 1000;
};

// Returns stop(). `during()` names the work in progress ('' for none).
export function watchStalls({ intervalMs = 1000, thresholdMs = 2000, log = defaultLog, during = () => '' } = {}) {
  let last = Date.now();
  let lastCpu = cpuMs();
  const timer = setInterval(() => {
    const now = Date.now();
    const cpu = cpuMs();
    const late = now - last - intervalMs;
    const used = cpu - lastCpu;
    last = now;
    lastCpu = cpu;
    if (late < thresholdMs) return;
    const what = during();
    log(`the agent was blocked for ${(late / 1000).toFixed(1)} s${what ? ` (${what})` : ''}; it used ${(used / 1000).toFixed(1)} s of CPU meanwhile`);
  }, intervalMs);
  timer.unref();
  return () => clearInterval(timer);
}
