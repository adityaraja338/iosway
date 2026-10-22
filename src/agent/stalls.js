// Logs when the agent's event loop was blocked: a timer that should fire every
// `intervalMs` notices how late it is. While blocked, the agent answers no
// heartbeats, so a PC gives up on it ("Lost the connection to the Mac"); this
// line in the log says for how long, and what the agent was doing.
const defaultLog = (msg) => console.log(`[${new Date().toISOString()}] stall: ${msg}`);

// Returns stop(). `during()` names the work in progress ('' for none).
export function watchStalls({ intervalMs = 1000, thresholdMs = 2000, log = defaultLog, during = () => '' } = {}) {
  let last = Date.now();
  const timer = setInterval(() => {
    const now = Date.now();
    const late = now - last - intervalMs;
    last = now;
    if (late < thresholdMs) return;
    const what = during();
    log(`the agent was blocked for ${(late / 1000).toFixed(1)} s${what ? ` (${what})` : ''}`);
  }, intervalMs);
  timer.unref();
  return () => clearInterval(timer);
}
