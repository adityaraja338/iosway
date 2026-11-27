// Fake `gem install --user-install <gem>`: cocoapods sets podInstalled, like the fake brew.
import { fail, start, writeState } from './_lib.js';

const args = start('gem');
if (args[0] !== 'install') fail(`unsupported gem ${args.join(' ')}`);
for (const name of args.slice(1).filter((a) => !a.startsWith('-'))) {
  console.log(`Successfully installed ${name}-1.16.2`);
  if (name === 'cocoapods') writeState({ podInstalled: true });
}
