//! The window's configuration, checked as data. These are the settings that
//! keep the webview away from the network and the window out of
//! screenshots, and a change to any of them should fail a test first.

use serde_json::Value;

fn json(path: &str) -> Value {
    let text = std::fs::read_to_string(format!("{}/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn the_window_may_only_listen_for_events() {
    let capabilities = std::fs::read_dir(format!("{}/capabilities", env!("CARGO_MANIFEST_DIR")))
        .unwrap()
        .count();
    assert_eq!(capabilities, 1, "a second capability file showed up");
    let main = json("capabilities/main.json");
    assert_eq!(
        main["permissions"],
        serde_json::json!(["core:event:allow-listen", "core:event:allow-unlisten"])
    );
    assert_eq!(main["windows"], serde_json::json!(["main"]));
    assert!(
        main.get("remote").is_none(),
        "a remote URL may call commands"
    );
}

#[test]
fn the_page_can_only_talk_to_the_app() {
    let conf = json("tauri.conf.json");
    // All of it, on purpose: a looser policy should be a visible decision.
    // `connect-src` allows the IPC channel and nothing else.
    assert_eq!(
        conf["app"]["security"]["csp"],
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
         connect-src ipc: http://ipc.localhost"
    );
    assert_eq!(conf["app"]["withGlobalTauri"], false);
    assert!(conf.get("plugins").is_none(), "plugins are configured");
}

#[test]
fn webview2_gets_its_own_network_features_switched_off() {
    let conf = json("tauri.conf.json");
    // Windows only. The first three are what wry passes when nothing is set
    // (the mini menu, the PDF menu, SmartScreen). The two OneAuth features
    // make WebView2 call substrate.office.com at start when the Windows
    // user has a Microsoft account. It takes both: with either one still
    // on, the call happens. --no-proxy-server stops the WPAD lookup.
    assert_eq!(
        conf["app"]["windows"][0]["additionalBrowserArgs"],
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,msOneAuthWAM,\
         msForceOneAuthWAM --no-proxy-server"
    );
}

#[test]
fn the_window_starts_out_of_screenshots() {
    let conf = json("tauri.conf.json");
    let windows = conf["app"]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0]["contentProtected"], true);
}
