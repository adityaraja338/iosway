// Stub of the devbridge-agent CLI: only --version and --help. Replaced by the
// real command set (serve, setup, doctor, ...) in a later change.
import { VERSION } from '../common.js';

const HELP = `devbridge-agent ${VERSION}: the Mac side of devbridge

Usage: devbridge-agent <command> [options]

Options:
  --help       Show this help
  --version    Print the version
`;

export async function main(argv) {
  if (argv.includes('--version') || argv[0] === 'version') {
    console.log(VERSION);
    return 0;
  }
  if (argv.length === 0 || argv.includes('--help') || argv.includes('-h') || argv[0] === 'help') {
    process.stdout.write(HELP);
    return 0;
  }
  console.error(`devbridge-agent ${argv[0]}: not implemented yet`);
  return 64;
}
