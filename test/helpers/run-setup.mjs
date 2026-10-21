// Runs `devbridge-agent setup|doctor` from src/agent/setup.js in a fresh process,
// so the env the test sets is what the modules read at import.
//   node run-setup.mjs <setup|doctor> '<args as a JSON array>'
// DEVBRIDGE_TEST_UID=<n> makes process.getuid() answer n (paths.uid() reads it),
// so the root refusal can be tested on any OS.
if (process.env.DEVBRIDGE_TEST_UID) {
  const id = Number(process.env.DEVBRIDGE_TEST_UID);
  process.getuid = () => id;
}

const [cmd, json = '[]'] = process.argv.slice(2);
const setup = await import('../../src/agent/setup.js');
const fn = { setup: setup.setupCmd, doctor: setup.doctorCmd }[cmd];
if (!fn) {
  console.error(`run-setup: unknown command ${cmd}`);
  process.exit(64);
}
process.exitCode = await fn(JSON.parse(json));
