// Fake `defaults read|write|delete <domain> <key> [value]`. The loginwindow
// autoLoginUser key maps to state autoLogin; other keys live in state.defaults.
// Reading a missing key exits 1 with the real message.
import { fail, readState, start, writeState } from './_lib.js';

const args = start('defaults');
const [verb, domain, key] = args;
const value = args[args.length - 1]; // `write d k [-string|-int|...] v`
const isAutoLogin = /^\/Library\/Preferences\/com\.apple\.loginwindow(\.plist)?$/.test(domain || '') && key === 'autoLoginUser';
const setKey = (v) => writeState((s) => ({ defaults: { ...s.defaults, [domain]: { ...s.defaults[domain], [key]: v } } }));

if (verb === 'read' && domain && key) {
  const state = readState();
  const v = isAutoLogin ? state.autoLogin : state.defaults[domain]?.[key];
  if (v == null) {
    console.error(`\nThe domain/default pair of (${domain}, ${key}) does not exist`);
    process.exit(1);
  }
  console.log(v);
} else if (verb === 'write' && domain && key && args.length >= 4) {
  if (isAutoLogin) writeState({ autoLogin: value });
  else setKey(value);
} else if (verb === 'delete' && domain && key) {
  if (isAutoLogin) writeState({ autoLogin: null });
  else setKey(undefined);
} else if (verb !== 'read' && verb !== 'write') {
  // A whole-domain read or write is logged and does nothing else.
  fail(`unsupported defaults ${args.join(' ')}`);
}
