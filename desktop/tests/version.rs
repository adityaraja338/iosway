use std::process::Command;

#[test]
fn version_prints_and_exits() {
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_iosway-agent"))
            .arg(flag)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            format!("iosway-agent {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
