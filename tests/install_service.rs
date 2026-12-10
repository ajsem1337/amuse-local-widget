//! systemd/install-service.sh works for a checkout in any directory.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x86-64",
        "aarch64" => "arm64",
        other => panic!("unsupported test architecture {other}"),
    }
}

fn executable(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A copy of the repository's install files in a directory named `name`.
fn checkout(base: &Path, name: &str, server: bool) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = base.join(name);
    fs::create_dir_all(repo.join("systemd")).unwrap();
    for file in ["systemd/amuse-widget.service", "systemd/install-service.sh"] {
        fs::copy(root.join(file), repo.join(file)).unwrap();
    }
    if server {
        executable(&repo.join("bin").join(arch()).join("amuse-widget"), "#!/bin/sh\n");
    }
    repo
}

fn run(base: &Path, repo: &Path) -> std::process::Output {
    let fake = base.join("fake-bin");
    executable(
        &fake.join("systemctl"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$SYSTEMCTL_LOG\"\n",
    );
    Command::new("sh")
        .arg(repo.join("systemd/install-service.sh"))
        .env("XDG_CONFIG_HOME", base.join("config"))
        .env("SYSTEMCTL_LOG", base.join("calls"))
        .env("PATH", format!("{}:{}", fake.display(), std::env::var("PATH").unwrap()))
        .output()
        .unwrap()
}

fn temp(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("amuse-install-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    base
}

#[test]
fn any_directory_name_reaches_the_server() {
    let base = temp("any");
    let repo = checkout(&base, r#"my "music" $HOME 10% \ widget"#, true);
    let output = run(&base, &repo);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let units = base.join("config/systemd/user");
    let dropin = fs::read_to_string(units.join("amuse-widget.service.d/location.conf")).unwrap();
    let directory = repo.canonicalize().unwrap().display().to_string().replace('%', "%%");
    let exec = format!("{directory}/bin/%a/amuse-widget")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "$$");
    assert_eq!(
        dropin,
        format!("[Service]\nWorkingDirectory={directory}\nExecStart=\nExecStart=\"{exec}\"\n")
    );
    let calls = fs::read_to_string(base.join("calls")).unwrap();
    assert_eq!(
        calls,
        "--user daemon-reload\n--user enable amuse-widget.service\n--user restart amuse-widget.service\n"
    );

    // systemd itself resolves the escaped path to the executable.
    if Command::new("systemd-analyze").arg("--version").output().is_ok() {
        let merged = base.join("merged.service");
        let unit = fs::read_to_string(units.join("amuse-widget.service")).unwrap();
        fs::write(&merged, unit + &dropin.replacen("[Service]\n", "", 1)).unwrap();
        let verify = Command::new("systemd-analyze")
            .args(["--user", "verify"])
            .arg(&merged)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&verify.stderr);
        assert!(
            !stderr.contains("not executable") && !stderr.contains("Ignoring"),
            "{stderr}"
        );
    }
}

#[test]
fn a_missing_server_installs_nothing() {
    let base = temp("missing");
    let repo = checkout(&base, "repo", false);
    let output = run(&base, &repo);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("amuse-widget"));
    assert!(!base.join("config/systemd").exists());
    assert!(!base.join("calls").exists());
}
