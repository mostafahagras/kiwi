use std::fs;
use std::process::Command;

#[test]
fn check_rejects_binding_conflicts_after_parsing() {
    let path = std::env::temp_dir().join(format!("kiwi-check-{}.toml", std::process::id()));
    let config = r#"
[binds]
"cmd+e" = "reload"

[layer.nav]
activate = "cmd+e"
"j" = "reload"
"#;
    fs::write(&path, config).expect("write config fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_kiwi"))
        .args(["check", "--config"])
        .arg(&path)
        .output()
        .expect("run kiwi check");
    fs::remove_file(&path).expect("remove config fixture");
    assert!(
        !output.status.success(),
        "conflicting bindings must fail check"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("key conflict"),
        "unexpected diagnostic: {stderr}"
    );
}
