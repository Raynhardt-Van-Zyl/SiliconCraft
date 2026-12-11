#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("siliconcraft-cli-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn cli(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_siliconcraft-cli"));
        command.current_dir(&self.0);
        command
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> &str {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    std::str::from_utf8(&output.stdout).unwrap()
}

fn stderr(output: &Output) -> &str {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    std::str::from_utf8(&output.stderr).unwrap()
}

fn summary(output: &Output) -> Value {
    serde_json::from_str(stdout(output)).unwrap()
}

#[test]
fn creates_and_reopens_a_project_with_json() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier", "--json"]).output().unwrap();
    assert!(sandbox.0.join("amplifier/project.toml").is_file());
    assert!(sandbox.0.join("amplifier/design.json").is_file());
    assert_eq!(summary(&created), json!({"name": "amplifier", "revision": 0, "technology": null, "libraries": []}));

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), summary(&created));
}

#[test]
fn adds_a_library_and_reports_the_saved_project_as_json() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier"]).output().unwrap();
    stdout(&created);

    let added = sandbox.cli().args(["add-library", "amplifier", "Analog input", "--json"]).output().unwrap();
    assert_eq!(summary(&added), json!({"name": "amplifier", "revision": 1, "technology": null, "libraries": ["Analog input"]}));

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), summary(&added));
}

#[test]
fn refuses_duplicate_and_invalid_library_names_without_saving() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "amplifier"]).output().unwrap();
    stdout(&created);
    let added = sandbox.cli().args(["add-library", "amplifier", "analog"]).output().unwrap();
    assert_eq!(stdout(&added), "Added library \"analog\" at revision 1\n");
    let design = sandbox.0.join("amplifier/design.json");
    let before = fs::read(&design).unwrap();

    let duplicate = sandbox.cli().args(["add-library", "amplifier", "analog", "--json"]).output().unwrap();
    assert!(stderr(&duplicate).contains("already exists"));
    let invalid = sandbox.cli().args(["add-library", "amplifier", " analog "]).output().unwrap();
    assert!(stderr(&invalid).contains("not a valid name"));
    assert_eq!(fs::read(design).unwrap(), before);

    let reopened = sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap();
    assert_eq!(summary(&reopened), json!({"name": "amplifier", "revision": 1, "technology": null, "libraries": ["analog"]}));
}

#[test]
fn shows_the_explicit_name_and_technology_lock() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", ".", "--name", "Analog input"]).output().unwrap();
    assert!(stdout(&created).contains("Analog input"));

    let lock = json!({
        "name": "test-process",
        "version": "1.0",
        "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    });
    let lock_path = sandbox.0.join("technology.lock");
    fs::write(&lock_path, format!("name = {}\nversion = {}\nsha256 = {}\n", lock["name"], lock["version"], lock["sha256"])).unwrap();

    let display = sandbox.cli().args(["info", "."]).output().unwrap();
    assert!(stdout(&display).contains("Technology test-process 1.0"));
    let json = sandbox.cli().args(["info", ".", "--json"]).output().unwrap();
    assert_eq!(summary(&json), json!({"name": "Analog input", "revision": 0, "technology": lock, "libraries": []}));
}

#[test]
fn refuses_to_overwrite_a_project_or_create_one_with_an_unavailable_pdk() {
    let sandbox = Sandbox::new();
    let created = sandbox.cli().args(["new", "existing"]).output().unwrap();
    stdout(&created);
    let manifest = sandbox.0.join("existing/project.toml");
    let before = fs::read(&manifest).unwrap();

    let duplicate = sandbox.cli().args(["new", "existing", "--name", "Different"]).output().unwrap();
    assert!(stderr(&duplicate).contains("not empty"));
    assert_eq!(fs::read(manifest).unwrap(), before);

    let unavailable = sandbox.cli().args(["new", "other", "--pdk", "process"]).output().unwrap();
    assert!(stderr(&unavailable).contains("loading an installed PDK is not available yet"));
    assert!(!sandbox.0.join("other").exists());
}

#[test]
fn shows_help_and_refuses_invalid_usage() {
    let sandbox = Sandbox::new();
    let help = sandbox.cli().args(["--help"]).output().unwrap();
    assert!(stdout(&help).contains("siliconcraft-cli new <dir>"));
    assert!(stdout(&help).contains("siliconcraft-cli info <dir>"));
    assert!(stdout(&help).contains("siliconcraft-cli add-library <dir> <name>"));

    let missing_path = sandbox.cli().args(["info", "--json"]).output().unwrap();
    assert!(stderr(&missing_path).contains("a project folder is required"));
    let missing_flag_value = sandbox.cli().args(["new", "test", "--name", "--json"]).output().unwrap();
    assert!(stderr(&missing_flag_value).contains("--name requires a value"));
    let missing_library_name = sandbox.cli().args(["add-library", "test", "--json"]).output().unwrap();
    assert!(stderr(&missing_library_name).contains("a library name is required"));
    let unknown = sandbox.cli().args(["info", "test", "--bogus"]).output().unwrap();
    assert!(stderr(&unknown).contains("unexpected option"));
    assert!(!sandbox.0.join("test").exists());
}

// The fixture uses arbitrary filename bytes, which APFS does not accept.
#[cfg(target_os = "linux")]
#[test]
fn accepts_a_project_path_with_non_utf8_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let sandbox = Sandbox::new();
    let dir = OsStr::from_bytes(b"design-\xff");
    let created = sandbox.cli().arg("new").arg(dir).args(["--name", "Design"]).output().unwrap();
    stdout(&created);
    let reopened = sandbox.cli().arg("info").arg(dir).arg("--json").output().unwrap();
    assert_eq!(summary(&reopened)["name"], "Design");
}
