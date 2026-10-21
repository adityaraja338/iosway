// Bonjour advertising (docs/protocol.md, "Bonjour"): after listen, the agent
// runs
//   dns-sd -R "<macName>" _devbridge._tcp local <port> id=<agentId> name=<macName> proto=2 port=<port> ver=<VERSION>
// through spawnTool, logs "Name Registered" / "Name Conflict" and writes
// bonjour: { state, name } to the status file, restarts it with a backoff
// (1 s up to 30 s) if it exits, and kills it on SIGTERM, SIGINT and SIGHUP.
// Off with agent.json `bonjour: false` or DEVBRIDGE_BONJOUR=0.
//
// W0 skeleton: the final exports, doing nothing yet (state "off"). W2 writes it.

// Starts advertising. Safe to call once; a second call restarts with the new values.
export function start({ port, agentId, macName } = {}) {
  void port; void agentId; void macName;
}

// Stops advertising (kills dns-sd and cancels any restart).
export function stop() {}

// { state: "registered" | "failed" | "off", name }, for /info and the status file.
export function status() {
  return { state: 'off', name: null };
}
