#![cfg(all(feature = "arena", feature = "fonts"))]
use serde_json::Value;
use std::{env, fs, process::Command};

const PROGRAM: &str = env!("CARGO_BIN_EXE_centollo-arena");
const FILE: &str = "vendor/tests/pdfs/custom/text_with_rise.pdf";

// En una compilación cruzada Cargo aplica el runner al test, pero los
// procesos hijos que arranca el propio test también necesitan el emulador.
fn adapter() -> Command {
    if let Some(runner) = env::var_os("CENTOLLO_TEST_RUNNER") {
        let mut command = Command::new(runner);
        command.arg(PROGRAM);
        command
    } else {
        Command::new(PROGRAM)
    }
}

#[test]
fn reports_missing_page_and_writes_next_page_as_binary_ppm() {
    let dir = env::temp_dir().join(format!("centollo-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let result = adapter()
        .args([FILE, "256"])
        .arg(dir.join("prueba"))
        .args(["2", "1"])
        .output()
        .unwrap();
    let ppm = fs::read(dir.join("prueba_p1.ppm")).unwrap();
    fs::remove_file(dir.join("prueba_p1.ppm")).unwrap();
    fs::remove_dir(dir).unwrap();
    assert_eq!(result.status.code(), Some(1));
    let events: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0]["paso"], "motor");
    assert_eq!(events[0]["nombre"], "centollo-pdf");
    assert_eq!(events[0]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(events[1]["paginas"], 1);
    assert_eq!(events[2]["n"], 2);
    assert!(events[2]["error"].is_string());
    assert_eq!(events[3]["px"], serde_json::json!([198, 256]));
    assert_eq!(events[3]["n"], 1);
    assert!(events[3]["s"].is_number());
    let data = ppm.strip_prefix(b"P6\n198 256\n255\n").unwrap();
    assert_eq!(data.len(), 198 * 256 * 3);
    assert!(data.iter().any(|&v| v < 255));
}

#[test]
fn reports_open_error_and_rejects_bad_arguments() {
    let missing = adapter()
        .args(["missing-file.pdf", "128", "test", "1"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    let stdout = String::from_utf8(missing.stdout).unwrap();
    let last: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(last["paso"], "abrir");
    assert!(last["error"].is_string());
    let invalid = adapter().args([FILE, "0", "test", "1"]).output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
}
