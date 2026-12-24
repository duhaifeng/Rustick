#[test]
fn help_shows_default_bind_all_interfaces() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rustick-server"))
        .arg("--help")
        .output()
        .expect("run rustick-server --help");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--bind 0.0.0.0:8787"),
        "default bind should listen on all interfaces, got: {stderr}"
    );
}
