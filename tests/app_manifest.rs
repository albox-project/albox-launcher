//! The app manifest that the image installs next to the launcher.

#[test]
fn app_manifest_matches_the_install_path() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../files/albox-ipc/app.toml")).unwrap();

    let mut keys: Vec<&str> = manifest.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["command", "env", "icon", "id", "name"]);
    assert_eq!(manifest["id"].as_str(), Some("com.albox.app.launcher"));
    assert_eq!(
        manifest["command"],
        toml::Value::from(vec!["/usr/apps/com.albox.app.launcher/albox-launcher"])
    );
    let env = toml::Table::from_iter([("WAYLAND_SOCKET".to_string(), "3".into())]);
    assert_eq!(manifest["env"].as_table(), Some(&env));
}
