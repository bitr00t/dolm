//! The commands as the window calls them: by name, with JSON arguments,
//! through Tauri's IPC layer on its mock runtime. The mock engine stands in
//! for the model.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder, mock_context, noop_assets,
};
use tauri::webview::InvokeRequest;
use tauri::{WebviewWindow, WebviewWindowBuilder};

use dolm_app::state::{AppState, Paths};

struct App {
    _app: tauri::App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    dir: tempfile::TempDir,
}

fn app() -> App {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(Paths {
        settings: dir.path().join("settings.toml"),
        default_models: dir.path().join("models"),
        forced_models: None,
        mock: true,
    });
    let app = mock_builder()
        .manage(state)
        .invoke_handler(dolm_app::handlers())
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    App {
        _app: app,
        window,
        dir,
    }
}

/// Where the window's own page comes from. WebView2 can't serve custom
/// schemes, so Windows gets an http URL for the same thing.
const APP_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

fn call(app: &App, cmd: &str, args: Value) -> Result<Value, Value> {
    call_from(app, APP_ORIGIN, cmd, args)
}

fn call_from(app: &App, origin: &str, cmd: &str, args: Value) -> Result<Value, Value> {
    get_ipc_response(
        &app.window,
        InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: origin.parse().unwrap(),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map(|body| body.deserialize::<Value>().unwrap())
}

fn load_mock(app: &App) -> Value {
    call(app, "load_model", json!({ "id": "mock" })).unwrap()
}

#[test]
fn a_page_from_elsewhere_cant_call_anything() {
    let app = app();
    let err = call_from(&app, "https://example.com", "startup", json!({})).unwrap_err();
    assert!(err.as_str().unwrap().contains("not allowed"), "{err}");
}

#[test]
fn startup_describes_settings_models_and_status() {
    let app = app();
    let startup = call(&app, "startup", json!({})).unwrap();
    assert_eq!(startup["settings"]["from"], "en");
    assert_eq!(startup["settings"]["context-tokens"], 4096);
    assert_eq!(startup["models"][0]["id"], "mock");
    assert_eq!(startup["models"][0]["state"], "ready");
    assert!(startup["status"]["model"].is_null());
}

#[test]
fn load_model_reports_the_model_and_status_follows() {
    let app = app();
    let loaded = load_mock(&app);
    assert_eq!(loaded["id"], "mock");
    let status = call(&app, "status", json!({})).unwrap();
    assert_eq!(status["model"]["id"], "mock");
    assert!(status["loading"].is_null());
}

#[test]
fn an_unknown_model_is_an_error_not_a_crash() {
    let app = app();
    let err = call(&app, "load_model", json!({ "id": "no-such-model" })).unwrap_err();
    assert!(err.as_str().unwrap().contains("no-such-model"), "{err}");
}

#[test]
fn translate_runs_a_job_to_the_end() {
    let app = app();
    load_mock(&app);
    let job = call(
        &app,
        "translate",
        json!({
            "text": "The tenant may terminate the lease.",
            "from": "en",
            "to": "de",
            "markdown": false,
            "onEvent": "__CHANNEL__:7",
        }),
    )
    .unwrap();
    assert!(job.as_u64().is_some(), "{job}");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = call(&app, "status", json!({})).unwrap();
        if let Some(stats) = status["lastJob"].as_object() {
            assert_eq!(stats["units"], 1);
            assert!(status["job"].is_null());
            break;
        }
        assert!(Instant::now() < deadline, "the job never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn translate_refuses_a_bad_pair_and_empty_text() {
    let app = app();
    load_mock(&app);
    let args = |text: &str, from: &str, to: &str| json!({ "text": text, "from": from, "to": to, "markdown": false, "onEvent": "__CHANNEL__:1" });
    assert!(call(&app, "translate", args("Hallo", "de", "de")).is_err());
    assert!(call(&app, "translate", args("Hallo", "de", "fr")).is_err());
    assert!(call(&app, "translate", args("  \n", "de", "en")).is_err());
}

#[test]
fn a_glossary_gets_checked_and_read_for_every_job() {
    let app = app();
    load_mock(&app);
    let csv = app.dir.path().join("terms.csv");
    std::fs::write(&csv, "de;en\nMieter;tenant\nMiete;\n").unwrap();
    let info = call(&app, "check_glossary", json!({ "path": csv })).unwrap();
    assert_eq!(info, json!({ "entries": 1, "skipped": 1 }));
    let missing = app.dir.path().join("nope.csv");
    let err = call(&app, "check_glossary", json!({ "path": missing })).unwrap_err();
    assert!(err.as_str().unwrap().contains("nope.csv"), "{err}");

    let translate = |text: &str| {
        call(
            &app,
            "translate",
            json!({
                "text": text, "from": "de", "to": "en", "markdown": false,
                "onEvent": "__CHANNEL__:7",
            }),
        )
    };
    let retry = |pin: Value| {
        call(
            &app,
            "retry_unit",
            json!({
                "text": "Der Mieter zahlt.", "from": "de", "to": "en", "markdown": false,
                "start": 0, "end": 17, "pin": pin, "onEvent": "__CHANNEL__:8",
            }),
        )
    };
    // No glossary in the settings: nothing to pin from.
    assert!(
        retry(json!([0]))
            .unwrap_err()
            .as_str()
            .unwrap()
            .contains("no glossary")
    );

    let mut settings = call(&app, "startup", json!({})).unwrap()["settings"].clone();
    settings["glossary"] = json!(missing);
    call(&app, "save_settings", json!({ "settings": settings })).unwrap();
    let err = translate("Der Mieter zahlt.").unwrap_err();
    assert!(err.as_str().unwrap().contains("the glossary"), "{err}");

    settings["glossary"] = json!(csv);
    call(&app, "save_settings", json!({ "settings": settings })).unwrap();
    assert!(translate("Der Mieter zahlt.").is_ok());
    assert!(retry(json!([0])).is_ok());
}

#[test]
fn cancel_of_an_unknown_job_says_so() {
    let app = app();
    assert_eq!(call(&app, "cancel", json!({ "job": 999 })).unwrap(), false);
}

#[test]
fn detect_language_answers_with_a_code_or_nothing() {
    let app = app();
    let de = call(
        &app,
        "detect_language",
        json!({ "text": "Der Mieter kann den Vertrag mit einer Frist von drei Monaten kündigen." }),
    );
    assert_eq!(de.unwrap(), "de");
    assert!(
        call(&app, "detect_language", json!({ "text": "ok" }))
            .unwrap()
            .is_null()
    );
}

#[test]
fn save_settings_checks_before_it_writes() {
    let app = app();
    let mut settings = call(&app, "startup", json!({})).unwrap()["settings"].clone();
    settings["to"] = json!("en");
    assert!(
        call(
            &app,
            "save_settings",
            json!({ "settings": settings.clone() })
        )
        .is_err()
    );

    settings["to"] = json!("de");
    settings["theme"] = json!("dark");
    let startup = call(&app, "save_settings", json!({ "settings": settings })).unwrap();
    assert_eq!(startup["settings"]["theme"], "dark");
    let written = std::fs::read_to_string(app.dir.path().join("settings.toml")).unwrap();
    assert!(written.contains("theme = \"dark\""), "{written}");
}

#[test]
fn the_window_starts_private() {
    let app = app();
    let settings = call(&app, "startup", json!({})).unwrap()["settings"].clone();
    assert_eq!(settings["screen-capture"], false);
    assert_eq!(settings["clipboard-clear-seconds"], 30);
}

// On Windows this would replace what's on the real clipboard; the unit
// test in clipboard.rs covers it there, when asked for.
#[cfg(not(windows))]
#[test]
fn copy_text_leaves_it_to_the_webview_here() {
    let app = app();
    assert_eq!(
        call(&app, "copy_text", json!({ "text": "Kündigung" })).unwrap(),
        false
    );
}

#[test]
fn open_file_refuses_other_file_types() {
    let app = app();
    let dir = tempfile::tempdir().unwrap();
    let md = dir.path().join("note.md");
    std::fs::write(&md, "# Title\n").unwrap();
    let opened = call(&app, "open_file", json!({ "path": md })).unwrap();
    assert_eq!(opened, json!({ "text": "# Title\n", "markdown": true }));

    let exe = dir.path().join("tool.exe");
    std::fs::write(&exe, "MZ").unwrap();
    assert!(call(&app, "open_file", json!({ "path": exe })).is_err());
}

#[cfg(not(feature = "leak-drill"))]
#[test]
fn a_normal_build_has_no_drills_in_it() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_dolm-app")).unwrap();
    let needle = b"DOLM_LEAK_DRILL";
    assert!(
        !binary.windows(needle.len()).any(|w| w == needle),
        "the drill code is in a normal build"
    );
}

// The same check as in the CLI's leak test: llama.cpp's model downloader
// must not be linked in.
#[cfg(feature = "llama")]
#[test]
fn llama_cpp_s_downloader_isnt_linked_in() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_dolm-app")).unwrap();
    for needle in [&b"registry-1.docker.io"[..], b"HF_HUB_CACHE", b"HF_TOKEN"] {
        assert!(
            !binary.windows(needle.len()).any(|w| w == needle),
            "{} is in the binary",
            String::from_utf8_lossy(needle)
        );
    }
}
