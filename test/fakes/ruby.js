// Fake `ruby -e 'print Gem.user_dir'`: prints state.gemUserDir (default a Ruby 2.6 user gem folder).
import { fail, readState, start } from './_lib.js';

const args = start('ruby');
if (args[0] !== '-e' || !/Gem\.user_dir/.test(args[1] || '')) fail(`unsupported ruby ${args.join(' ')}`);
process.stdout.write(readState().gemUserDir || '/Users/adi/.gem/ruby/2.6.0');
