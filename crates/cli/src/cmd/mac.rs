//! `agent`, `install-agent`, `uninstall-agent` and `token`: the Mac agent's
//! commands, which live in `devbridge-host` (npm) since 0.5. devbridge.exe
//! never forwards them (decision Q2): it says where they went and exits 1.

use devbridge_core::Result;

use crate::out;

/// Prints, in red on stderr:
/// `"devbridge {cmd}" runs on the Mac. Install devbridge-host there with: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash`
/// and returns exit code 1. The arguments are ignored.
pub fn run(cmd: &str, _args: &[String]) -> Result<i32> {
    eprintln!(
        "{}",
        out::red(format!("\"devbridge {cmd}\" runs on the Mac. Install devbridge-host there with: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash"))
    );
    Ok(1)
}
