//! What the carried tools say about their own version.

use std::process::Command;

/// garlic on its own offers `brew upgrade --cask garlic` or `cargo install
/// garlic-ward` here. Neither would change this binary.
#[test]
fn the_garlic_in_the_pot_offers_no_upgrade_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("version_cache.toml"),
        "checked_at = 9999999999.0\nlatest_version = \"99.0.0\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_stockpot"))
        .args(["garlic", "version"])
        .env("GARLIC_DIR", dir.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.starts_with("garlic "), "{stdout}");
}
