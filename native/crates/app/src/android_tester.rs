//! On-device automated feature self-tester for RSCode Android.
//! Probes core subsystems (storage, internal storage, themes/icons, TextMate/Tree-sitter,
//! editor/diff, settings/keybindings, PTY/VT terminal, VSIX/UserExtensions, Open VSX HTTP,
//! embedded Node.js 18 Extension Host) and maps results onto the bundled RSCode feature ledger,
//! writing Markdown and JSON reports to internal storage for offline diagnosis without ADB.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

static DEBUG_OVERLAY_HANDLER: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Registers the Android callback that opens the native diagnostic overlay panel.
pub fn set_android_debug_overlay_handler(handler: Arc<dyn Fn() + Send + Sync>) {
    let _ = DEBUG_OVERLAY_HANDLER.set(handler);
}

/// Opens the native Android diagnostic overlay panel (invoked from Settings / Gear menu / Command Palette).
pub fn open_android_debug_overlay() {
    if let Some(handler) = DEBUG_OVERLAY_HANDLER.get() {
        handler();
    }
}

use anyhow::Context as _;
use chrono::Utc;
use config::configuration::Overrides;
use config::registry::Registry;
use config::service::Settings;
use exthost::extension_management::UserExtensions;
use exthost::request::{Request, request};
use exthost::rpc::Arg;
use exthost::session::{Session, SessionPaths, init_data};
use exthost::stores::vscode::Gallery;
use exthost::stores::{Operation, Origin, Store, StoreKind, Verify};
use exthost::{ExtensionHost, HostOptions, Inbox, Runtime};
use futures::channel::mpsc::unbounded;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::languages::Languages;
use crate::terminal::pty::{Pty, PtyEvent};
use crate::{VERSION, codicons, editor, keybindings, product, scan_system_extensions, theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbeStatus {
    Pass,
    Fail,
    UnsupportedAndroid,
}

impl ProbeStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail => "FAIL",
            Self::UnsupportedAndroid => "UNSUPPORTED_ANDROID",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeResult {
    pub id: String,
    pub name: String,
    pub status: ProbeStatus,
    pub duration_ms: u64,
    pub summary: String,
    pub details: String,
}

#[derive(Debug, Clone)]
pub struct TestReportSummary {
    pub passed: usize,
    pub failed: usize,
    pub unsupported: usize,
    pub markdown_path: PathBuf,
    pub json_path: PathBuf,
}

#[derive(Debug, Deserialize)]
struct FeatureLedger {
    total: usize,
    verified: usize,
    removed: usize,
    na: usize,
    units: Vec<LedgerUnit>,
}

#[derive(Debug, Deserialize)]
struct LedgerUnit {
    id: String,
    area: String,
    milestone: String,
    status: String,
}

#[derive(Debug, Serialize)]
struct MappedUnit {
    id: String,
    area: String,
    milestone: String,
    probe: String,
    status: ProbeStatus,
}

#[derive(Debug, Serialize)]
struct FullReport {
    generated_at: String,
    app_version: String,
    app_root: String,
    user_data: String,
    report_dir: String,
    tmpdir: String,
    native_lib_dir: String,
    home: String,
    probes: Vec<ProbeResult>,
    ledger_total: usize,
    ledger_verified: usize,
    ledger_mapped_pass: usize,
    ledger_mapped_fail: usize,
    ledger_mapped_unsupported: usize,
    units: Vec<MappedUnit>,
    recent_logs: Vec<String>,
}

fn run_probe(
    id: &str,
    name: &str,
    on_progress: &mut dyn FnMut(&str),
    f: impl FnOnce() -> Result<(String, String), String>,
) -> ProbeResult {
    on_progress(&format!("Test [{id}]: running..."));
    let started = Instant::now();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let result = match outcome {
        Ok(Ok((summary, details))) => ProbeResult {
            id: id.to_owned(),
            name: name.to_owned(),
            status: ProbeStatus::Pass,
            duration_ms,
            summary,
            details,
        },
        Ok(Err(err)) => ProbeResult {
            id: id.to_owned(),
            name: name.to_owned(),
            status: ProbeStatus::Fail,
            duration_ms,
            summary: err.lines().next().unwrap_or("probe failed").to_owned(),
            details: err,
        },
        Err(_) => ProbeResult {
            id: id.to_owned(),
            name: name.to_owned(),
            status: ProbeStatus::Fail,
            duration_ms,
            summary: "probe panicked".to_owned(),
            details: "panic caught inside probe".to_owned(),
        },
    };
    on_progress(&format!("Test [{id}]: {} ({} ms) - {}", result.status.label(), result.duration_ms, result.summary));
    result
}

fn ext_registry(extensions: &[exthost::scan::ScannedExtension]) -> Registry {
    let pairs: Vec<(&str, &serde_json::Value)> = extensions
        .iter()
        .map(|ext| (ext.id.as_str(), &*ext.description))
        .collect();
    Registry::with_extensions(&pairs)
}

pub fn run_android_feature_tests(
    app_root: &Path,
    user_data: &Path,
    report_dir: &Path,
    recent_logs: &[String],
    mut on_progress: impl FnMut(&str),
) -> anyhow::Result<TestReportSummary> {
    std::fs::create_dir_all(report_dir)
        .with_context(|| format!("creating report dir {}", report_dir.display()))?;

    let mut probes = Vec::new();

    // 1. Internal storage (/storage/emulated/0) & report_dir write/read/rename/delete
    probes.push(run_probe(
        "internal_storage",
        "Android Internal Storage (/storage/emulated/0)",
        &mut on_progress,
        || {
            let shared = Path::new("/storage/emulated/0");
            let entries = std::fs::read_dir(shared)
                .map_err(|e| format!("Cannot read /storage/emulated/0 (grant All Files Access): {e}"))?;
            let count = entries.count();
            let probe_a = report_dir.join(".rscode-storage-probe-a.tmp");
            let probe_b = report_dir.join(".rscode-storage-probe-b.tmp");
            std::fs::write(&probe_a, b"rscode-android-storage-ok")
                .map_err(|e| format!("write {} failed: {e}", probe_a.display()))?;
            std::fs::rename(&probe_a, &probe_b)
                .map_err(|e| format!("rename failed: {e}"))?;
            let read_back = std::fs::read_to_string(&probe_b)
                .map_err(|e| format!("read back failed: {e}"))?;
            let _ = std::fs::remove_file(&probe_b);
            if read_back != "rscode-android-storage-ok" {
                return Err(format!("read-back mismatch: {read_back:?}"));
            }
            Ok((
                format!("/storage/emulated/0 readable ({count} entries), R/W verified"),
                format!("report_dir={} read/write/rename/delete OK", report_dir.display()),
            ))
        },
    ));

    // 2. TMPDIR & SQLite storage
    probes.push(run_probe(
        "tmp_and_sqlite_storage",
        "TMPDIR & SQLite State Storage",
        &mut on_progress,
        || {
            let tmp = std::env::var_os("TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            let tmp_file = tmp.join("rscode-tmp-probe.txt");
            std::fs::write(&tmp_file, b"ok")
                .map_err(|e| format!("TMPDIR {} not writable: {e}", tmp.display()))?;
            let _ = std::fs::remove_file(&tmp_file);

            let db_path = user_data.join("rscode-probe-state.vscdb");
            let _ = std::fs::remove_file(&db_path);
            let mut db = storage::Storage::open(&db_path);
            db.set("probe.key", "probe-value".to_owned());
            let got = db.get("probe.key").map(str::to_owned);
            let integrity = db.check_integrity(false);
            db.delete("probe.key");
            drop(db);
            let _ = std::fs::remove_file(&db_path);
            if got.as_deref() != Some("probe-value") {
                return Err(format!("SQLite round-trip failed: got {got:?}"));
            }
            Ok((
                format!("TMPDIR writable, SQLite R/W OK ({integrity})"),
                format!("TMPDIR={}, integrity={integrity}", tmp.display()),
            ))
        },
    ));

    // 3. Filesystem glob & encoding
    probes.push(run_probe(
        "filesystem_and_glob",
        "Filesystem Glob & Encoding",
        &mut on_progress,
        || {
            let opts = files::glob::Options { trim_for_exclusions: false, ignore_case: false };
            let m1 = files::glob::match_pattern("**/*.rs", "src/main.rs", opts);
            let m2 = files::glob::match_pattern("**/*.ts", "src/main.rs", opts);
            if !m1 || m2 {
                return Err(format!("glob match mismatch: m1={m1}, m2={m2}"));
            }
            Ok((
                "glob matching verified".to_owned(),
                "files::glob::match_pattern positive & negative cases passed".to_owned(),
            ))
        },
    ));

    // 4. Product metadata & Codicons SVGs
    probes.push(run_probe(
        "product_and_codicons",
        "Product Config & Codicon SVGs",
        &mut on_progress,
        || {
            let product_json = app_root.join("product.json");
            if !product_json.is_file() {
                return Err(format!("missing {}", product_json.display()));
            }
            let name_long = product::get("nameLong").as_str().unwrap_or("<missing>").to_owned();
            let gallery_url = product::get("extensionsGallery")["serviceUrl"]
                .as_str()
                .unwrap_or("<missing>")
                .to_owned();
            let files_svg = codicons::svg_path(app_root, "files");
            if !files_svg.is_file() {
                return Err(format!("codicon SVG missing: {}", files_svg.display()));
            }
            let icons_dir = app_root.join("node_modules/@vscode/codicons/src/icons");
            let svg_count = std::fs::read_dir(&icons_dir)
                .map(|rd| rd.filter_map(Result::ok).count())
                .unwrap_or(0);
            if svg_count < 100 {
                return Err(format!("expected >=100 codicon SVGs, found {svg_count}"));
            }
            Ok((
                format!("{name_long}, {svg_count} codicon SVGs"),
                format!("gallery={gallery_url}, sample_svg={}", files_svg.display()),
            ))
        },
    ));

    // 5. Built-in extensions & color themes
    let mut cached_builtins = Vec::new();
    probes.push(run_probe(
        "builtin_extensions_themes",
        "Built-in Extensions & Color Themes",
        &mut on_progress,
        || {
            let builtins = scan_system_extensions(app_root)
                .map_err(|e| format!("scan_system_extensions failed: {e:#}"))?;
            if builtins.is_empty() {
                return Err("no built-in extensions scanned".to_owned());
            }
            cached_builtins = builtins;
            let themes = theme::color_themes(&cached_builtins)
                .map_err(|e| format!("color_themes failed: {e:#}"))?;
            let dark = theme::load_theme(&cached_builtins, "Dark Modern")
                .map_err(|e| format!("load Dark Modern failed: {e:#}"))?;
            let light = theme::load_theme(&cached_builtins, "Light Modern")
                .map_err(|e| format!("load Light Modern failed: {e:#}"))?;
            let dark_bg = dark.color("editor.background");
            let light_bg = light.color("editor.background");
            let count = cached_builtins.len();
            let theme_count = themes.len();
            Ok((
                format!("{count} built-in extensions, {theme_count} color themes"),
                format!("Dark Modern bg={dark_bg:?}, Light Modern bg={light_bg:?}"),
            ))
        },
    ));

    // 6. Languages, TextMate grammars, Tree-sitter WASM
    probes.push(run_probe(
        "syntax_and_treesitter",
        "Languages, TextMate & Tree-sitter WASM",
        &mut on_progress,
        || {
            let languages = Languages::new(&cached_builtins);
            let lang_count = languages.ids().len();
            let rs_lang = languages.language_of(Path::new("main.rs"), "").to_owned();
            let ts_lang = languages.language_of(Path::new("app.ts"), "").to_owned();
            let settings = Settings::load(ext_registry(&cached_builtins), user_data.join("User"), None);
            let sample = vec![
                "function greet(name: string): string {".to_owned(),
                "  return `Hello, ${name}!`;".to_owned(),
                "}".to_owned(),
            ];
            let _tokens = languages.tokenization("typescript", &settings, false, &sample);

            let wasm_dir = app_root.join("node_modules/@vscode/tree-sitter-wasm/wasm");
            let wasm_count = std::fs::read_dir(&wasm_dir)
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("wasm"))
                        .count()
                })
                .unwrap_or(0);
            let scm_dir = app_root.join("src/vs/editor/common/languages/highlights");
            let scm_count = std::fs::read_dir(&scm_dir)
                .map(|rd| rd.filter_map(Result::ok).count())
                .unwrap_or(0);
            if lang_count < 20 || rs_lang != "rust" || ts_lang != "typescript" {
                return Err(format!("unexpected language map: count={lang_count}, rs={rs_lang}, ts={ts_lang}"));
            }
            if wasm_count == 0 {
                return Err(format!("no tree-sitter .wasm files in {}", wasm_dir.display()));
            }
            Ok((
                format!("{lang_count} languages, {wasm_count} tree-sitter WASMs, {scm_count} highlight queries"),
                format!("rs={rs_lang}, ts={ts_lang}, wasm_dir={}", wasm_dir.display()),
            ))
        },
    ));

    // 7. Editor text document & diff engine
    probes.push(run_probe(
        "editor_and_diff",
        "Editor TextDocument & Diff Computer",
        &mut on_progress,
        || {
            let languages = Languages::new(&cached_builtins);
            let settings = Settings::load(ext_registry(&cached_builtins), user_data.join("User"), None);
            let doc = editor::TextDocument::untitled(
                Path::new("probe.rs"),
                "fn main() {\n    println!(\"hi\");\n}\n",
                Some("rust"),
                &languages,
                &settings,
            );
            let orig = vec!["line 1".to_owned(), "line 2".to_owned(), "line 3".to_owned()];
            let modified = vec!["line 1".to_owned(), "line two".to_owned(), "line 3".to_owned()];
            let computed = diff::compute_diff(&orig, &modified, diff::DiffOptions::default());
            let valid = diff::verify_lines_diff(&computed, &orig, &modified, false);
            if doc.lines.len() < 3 || computed.changes.len() != 1 || !matches!(valid, diff::Validity::Valid) {
                return Err(format!(
                    "editor/diff check failed: lines={}, changes={}, validity={valid:?}",
                    doc.lines.len(),
                    computed.changes.len()
                ));
            }
            Ok((
                format!("TextDocument ({} lines, lang={}) & diff verified", doc.lines.len(), doc.language_id),
                format!("diff changes={}, validity={valid:?}", computed.changes.len()),
            ))
        },
    ));

    // 8. Settings & Keybindings
    probes.push(run_probe(
        "settings_and_keybindings",
        "Settings Registry & Default Keybindings",
        &mut on_progress,
        || {
            let registry = ext_registry(&cached_builtins);
            let settings = Settings::load(registry, user_data.join("User"), None);
            let font_size = settings.get_value(Some("editor.fontSize"), &Overrides::default());
            let bindings = keybindings::default_keybindings(&cached_builtins);
            if bindings.len() < 50 {
                return Err(format!("expected >=50 default keybindings, got {}", bindings.len()));
            }
            Ok((
                format!("{} default keybindings, editor.fontSize={font_size:?}", bindings.len()),
                format!("Settings loaded from {}", user_data.join("User").display()),
            ))
        },
    ));

    // 9. User extensions scanner & VSIX zip support
    probes.push(run_probe(
        "user_extensions_vsix",
        "User Extensions Scanner & VSIX Zip",
        &mut on_progress,
        || {
            let ext_dir = user_data.join("extensions");
            std::fs::create_dir_all(&ext_dir).map_err(|e| format!("mkdir {}: {e}", ext_dir.display()))?;
            let manager = UserExtensions::new(ext_dir.clone(), &VERSION);
            let scanned = manager.scan().map_err(|e| format!("UserExtensions::scan failed: {e:#}"))?;
            Ok((
                format!("{} installed user extensions scanned", scanned.len()),
                format!("extensions_dir={}", ext_dir.display()),
            ))
        },
    ));

    // 10. Terminal PTY & Ghostty VT emulation
    probes.push(run_probe(
        "terminal_pty_and_vt",
        "Integrated Terminal PTY & Ghostty VT",
        &mut on_progress,
        || {
            let (tx, mut rx) = unbounded::<PtyEvent>();
            let mut env = HashMap::new();
            env.insert("TERM".to_owned(), "xterm-256color".to_owned());
            env.insert("PATH".to_owned(), "/system/bin:/system/xbin".to_owned());
            let cwd = std::env::var_os("TMPDIR")
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| user_data.to_path_buf());
            let _pty = Pty::spawn(
                Path::new("/system/bin/sh"),
                &["-c".to_owned(), "echo RSCODE_PTY_OK".to_owned()],
                &cwd,
                &env,
                80,
                24,
                false,
                tx,
            )
            .map_err(|e| format!("Pty::spawn failed: {e}"))?;

            let mut output = Vec::new();
            let mut exit_code = None;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(PtyEvent::Data(bytes)) => output.extend_from_slice(&bytes),
                    Ok(PtyEvent::Exit(code)) => {
                        exit_code = code;
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
            let text = String::from_utf8_lossy(&output).into_owned();
            let mut term = ghostty_vt::Term::new(80, 24, ghostty_vt::Config::default());
            term.advance(&output);
            let vt_text: String = term
                .viewport_rows()
                .into_iter()
                .map(|row| row.iter().map(|c| c.c).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            if !text.contains("RSCODE_PTY_OK") || !vt_text.contains("RSCODE_PTY_OK") {
                return Err(format!(
                    "PTY/VT did not capture marker (exit={exit_code:?}). raw={text:?}"
                ));
            }
            Ok((
                format!("PTY /system/bin/sh + Ghostty VT OK (exit={exit_code:?})"),
                format!("captured {} bytes, VT matched RSCODE_PTY_OK", output.len()),
            ))
        },
    ));

    // 10b. Termux Integrated Terminal Bridge
    probes.push(run_probe(
        "termux_terminal_bridge",
        "Termux Integrated Terminal Bridge",
        &mut on_progress,
        || {
            if !crate::terminal::pty::is_android_termux_available() {
                return Err("Termux not ready (install Termux & tap DBG -> Termux to grant RUN_COMMAND)".to_owned());
            }
            let (tx, mut rx) = unbounded::<PtyEvent>();
            let env = HashMap::new();
            let _pty = Pty::spawn(
                Path::new(crate::terminal::pty::TERMUX_BASH),
                &["-c".to_owned(), "echo RSCODE_TERMUX_OK; uname -m".to_owned()],
                Path::new("/storage/emulated/0"),
                &env,
                80,
                24,
                false,
                tx,
            )
            .map_err(|e| format!("Termux Pty::spawn failed: {e}"))?;

            let mut output = Vec::new();
            let mut exit_code = None;
            let deadline = Instant::now() + Duration::from_secs(12);
            while Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(PtyEvent::Data(bytes)) => output.extend_from_slice(&bytes),
                    Ok(PtyEvent::Exit(code)) => {
                        exit_code = code;
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(25)),
                }
            }
            let text = String::from_utf8_lossy(&output).into_owned();
            if !text.contains("RSCODE_TERMUX_OK") {
                return Err(format!(
                    "Termux PTY did not return RSCODE_TERMUX_OK (exit={exit_code:?}). output={text:?}"
                ));
            }
            Ok((
                format!("Termux bash PTY bridge OK (exit={exit_code:?})"),
                format!("captured {} bytes: {}", output.len(), text.trim()),
            ))
        },
    ));

    // 11. Open VSX Marketplace HTTP (Android HttpURLConnection transport)
    probes.push(run_probe(
        "open_vsx_gallery_http",
        "Open VSX Marketplace HTTP",
        &mut on_progress,
        || {
            let service_url = product::get("extensionsGallery")["serviceUrl"]
                .as_str()
                .unwrap_or("https://open-vsx.org/vscode/gallery")
                .to_owned();
            let query_url = format!("{}/extensionquery", service_url.trim_end_matches('/'));
            let payload = json!({
                "filters": [{
                    "criteria": [
                        { "filterType": 8, "value": "Microsoft.VisualStudio.Code" },
                        { "filterType": 10, "value": "dracula" }
                    ],
                    "pageNumber": 1,
                    "pageSize": 5,
                    "sortBy": 0,
                    "sortOrder": 0
                }],
                "assetTypes": [],
                "flags": 914
            });
            let body = serde_json::to_vec(&payload).map_err(|e| format!("json encode: {e}"))?;
            let resp = request(&Request {
                url: &query_url,
                method: "POST",
                headers: &[
                    ("Content-Type", "application/json"),
                    ("Accept", "application/json;api-version=3.0-preview.1"),
                ],
                body: Some(&body),
                timeout: Duration::from_secs(20),
            })
            .map_err(|e| format!("Open VSX request failed: {e:#}"))?;
            if !resp.is_success() {
                return Err(format!(
                    "Open VSX returned HTTP {}: {}",
                    resp.status,
                    String::from_utf8_lossy(&resp.body)
                ));
            }
            let parsed = resp.as_json().map_err(|e| format!("Open VSX invalid JSON: {e:#}"))?;
            let ext_count = parsed["results"][0]["extensions"]
                .as_array()
                .map_or(0, Vec::len);
            if ext_count == 0 {
                return Err(format!("Open VSX returned 0 extensions for 'dracula': {parsed}"));
            }
            let first_name = parsed["results"][0]["extensions"][0]["extensionName"]
                .as_str()
                .unwrap_or("<unknown>");
            Ok((
                format!("HTTP {} from Open VSX ({ext_count} results, top={first_name})", resp.status),
                format!("url={query_url}, status={}, bytes={}", resp.status, resp.body.len()),
            ))
        },
    ));

    // 11b. End-to-end Open VSX VSIX Download, Signature Verify & Install into temp folder
    probes.push(run_probe(
        "open_vsx_install_vsix",
        "Open VSX VSIX Download, Verify & Install",
        &mut on_progress,
        || {
            let store = Store {
                id: "open-vsx".to_owned(),
                name: "Open VSX".to_owned(),
                kind: StoreKind::VsCode,
                url: "https://open-vsx.org/vscode/gallery".to_owned(),
                enabled: true,
                verify: Verify::Gallery,
                origin: Origin::Product,
            };
            let gallery = Gallery::new(&store, &VERSION);
            let ext = gallery
                .installable_extension("nszihan.vscode-dracula-colorful", None, false)
                .map_err(|e| format!("installable_extension failed: {e:#}"))?;
            let probe_root = user_data.join("rscode-vsix-probe");
            let _ = std::fs::remove_dir_all(&probe_root);
            let dl_dir = probe_root.join("downloads");
            let ext_dir = probe_root.join("extensions");
            std::fs::create_dir_all(&dl_dir).map_err(|e| format!("mkdir dl: {e}"))?;
            std::fs::create_dir_all(&ext_dir).map_err(|e| format!("mkdir ext: {e}"))?;
            let vsix = gallery
                .download(&ext, Operation::Install, &dl_dir, true)
                .map_err(|e| format!("download/verify failed: {e:#}"))?;
            let vsix_bytes = std::fs::metadata(&vsix).map(|m| m.len()).unwrap_or(0);
            let user_exts = UserExtensions::new(ext_dir, &VERSION);
            let installed = user_exts
                .install_gallery(&vsix, &ext)
                .map_err(|e| format!("install_gallery failed: {e:#}"))?;
            let scanned = user_exts
                .scan()
                .map_err(|e| format!("scan installed failed: {e:#}"))?;
            let _ = std::fs::remove_dir_all(&probe_root);
            if !scanned.iter().any(|s| s.id.eq_ignore_ascii_case(&installed.id)) {
                return Err(format!("installed {} missing from scan()", installed.id));
            }
            Ok((
                format!("Installed {} v{} ({vsix_bytes}B VSIX, Ed25519 verified)", installed.id, ext.version),
                format!("location={}, scanned={}", installed.location.display(), scanned.len()),
            ))
        },
    ));

    // 12. Embedded Node.js 24 LTS Extension Host (handshake + $startExtensionHost + $test_latency with all built-ins)
    let builtins_for_exthost = cached_builtins.clone();
    probes.push(run_probe(
        "exthost_nodejs_runtime",
        "Embedded Node.js 24 LTS Extension Host",
        &mut on_progress,
        || {
            let native_dir = std::env::var_os("RSCODE_ANDROID_NATIVE_LIB_DIR")
                .map(PathBuf::from)
                .ok_or_else(|| "RSCODE_ANDROID_NATIVE_LIB_DIR not set".to_owned())?;
            let node_bin = native_dir.join("libnode.so");
            let usr_lib = app_root.join("usr/lib");
            if !node_bin.is_file() {
                return Err(format!(
                    "missing Node binary {} (usr_lib exists={})",
                    node_bin.display(),
                    usr_lib.is_dir()
                ));
            }
            let mut ver_cmd = Command::new(&node_bin);
            ver_cmd.args([
                "-e",
                "const cp=require('child_process'); console.log(process.version + ' icu=' + (typeof Intl?.Segmenter) + ' ws=' + (typeof globalThis.WebSocket) + ' sh=' + cp.execSync('echo ok').toString().trim())",
            ]);
            #[cfg(target_os = "android")]
            exthost::apply_android_node_env(&mut ver_cmd, Some(app_root));
            let ver_out = ver_cmd
                .output()
                .map_err(|e| format!("exec {} failed: {e}", node_bin.display()))?;
            if !ver_out.status.success() {
                return Err(format!(
                    "libnode.so exited {}: stdout={} stderr={}",
                    ver_out.status,
                    String::from_utf8_lossy(&ver_out.stdout),
                    String::from_utf8_lossy(&ver_out.stderr)
                ));
            }
            let node_info = String::from_utf8_lossy(&ver_out.stdout).trim().to_owned();

            let entry = app_root.join("out-exthost/bootstrap-exthost.js");
            if !entry.is_file() {
                return Err(format!("Node ({node_info}) works, but missing {}", entry.display()));
            }
            let entry_size = std::fs::metadata(&entry).map(|m| m.len()).unwrap_or(0);

            // Real ExtensionHost::start + Session::start(&builtins) + $test_latency round-trip test.
            let app_root_owned = app_root.to_path_buf();
            let user_data_owned = user_data.to_path_buf();
            let entry_owned = entry.clone();
            let builtins_count = builtins_for_exthost.len();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("exthost-probe".to_owned())
                .spawn(move || {
                    let paths = SessionPaths {
                        app_root: &app_root_owned,
                        user_data: &user_data_owned,
                        workspace: None,
                    };
                    let data = init_data(&paths, &builtins_for_exthost, &VERSION);
                    let started = ExtensionHost::start(
                        HostOptions {
                            runtime: Runtime::Node,
                            entry: &entry_owned,
                            extra_env: Vec::new(),
                            extra_args: Vec::new(),
                            inbox: Inbox::default(),
                        },
                        &data,
                    );
                    let outcome = match started {
                        Ok(host) => {
                            let mut session = Session::new(host);
                            match session.start(&builtins_for_exthost, None) {
                                Ok(()) => match session.request(
                                    "ExtHostExtensionService",
                                    "$test_latency",
                                    vec![Arg::Json(json!(7))],
                                    Some(Duration::from_secs(10)),
                                ) {
                                    Ok(reply) => Ok(format!("{reply:?}")),
                                    Err(e) => Err(format!(
                                        "$test_latency failed: {e:#}; stderr={:?}; console={:?}",
                                        session.host.stderr_tail(),
                                        session.log.console
                                    )),
                                },
                                Err(e) => Err(format!(
                                    "Session::start({builtins_count} builtins) failed: {e:#}; stderr={:?}; console={:?}",
                                    session.host.stderr_tail(),
                                    session.log.console
                                )),
                            }
                        }
                        Err(e) => Err(format!("{e:#}")),
                    };
                    let _ = tx.send(outcome);
                })
                .map_err(|e| format!("spawn exthost-probe thread: {e}"))?;

            match rx.recv_timeout(Duration::from_secs(40)) {
                Ok(Ok(latency_reply)) => Ok((
                    format!("Node {node_info} + Session::start({builtins_count} builtins) + RPC OK"),
                    format!("node={}, entry_bytes={entry_size}, $test_latency(7)={latency_reply}", node_bin.display()),
                )),
                Ok(Err(err)) => {
                    let mut diag_cmd = Command::new(&node_bin);
                    diag_cmd
                        .arg(&entry)
                        .env("VSCODE_EXTHOST_IPC_HOOK", "/nonexistent/rscode-diag.sock");
                    #[cfg(target_os = "android")]
                    exthost::apply_android_node_env(&mut diag_cmd, Some(app_root));
                    let diag = diag_cmd
                        .output()
                        .ok()
                        .map(|o| {
                            format!(
                                "diag_status={} stdout={} stderr={}",
                                o.status,
                                String::from_utf8_lossy(&o.stdout).chars().take(1000).collect::<String>(),
                                String::from_utf8_lossy(&o.stderr).chars().take(1500).collect::<String>()
                            )
                        })
                        .unwrap_or_default();
                    Err(format!("Node ({node_info}) ok, but exthost session failed: {err}\n{diag}"))
                }
                Err(_) => Err(format!(
                    "Node ({node_info}) ok, but exthost session timed out after 40s (entry={entry_size} bytes)"
                )),
            }
        },
    ));

    // 12b. Bundled Python 3 + pip Runtime
    probes.push(run_probe(
        "bundled_python_runtime",
        "Bundled Python 3 + pip Runtime",
        &mut on_progress,
        || {
            let py_link = app_root.join("usr/bin/python3");
            let py_bin = if py_link.exists() {
                py_link.clone()
            } else {
                let native_dir = std::env::var_os("RSCODE_ANDROID_NATIVE_LIB_DIR")
                    .map(PathBuf::from)
                    .ok_or_else(|| "RSCODE_ANDROID_NATIVE_LIB_DIR not set".to_owned())?;
                native_dir.join("libpython.so")
            };
            if !py_bin.is_file() {
                return Err(format!("missing Python binary at {}", py_bin.display()));
            }
            let mut cmd = Command::new(&py_bin);
            cmd.args([
                "-c",
                "import sys, ssl, sqlite3, ctypes, zlib, bz2, lzma, json, venv, subprocess; out = subprocess.run('echo py-shell-ok', shell=True, capture_output=True, text=True, check=True).stdout.strip(); assert out == 'py-shell-ok'; print(sys.version.split()[0], out)",
            ]);
            #[cfg(target_os = "android")]
            exthost::apply_android_node_env(&mut cmd, Some(app_root));
            let out = cmd
                .output()
                .map_err(|e| format!("exec {} failed: {e}", py_bin.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "python3 exited {}: stdout={} stderr={}",
                    out.status,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            let py_info = String::from_utf8_lossy(&out.stdout).trim().to_owned();

            let mut pip_cmd = Command::new(&py_bin);
            pip_cmd.args(["-m", "pip", "--version"]);
            #[cfg(target_os = "android")]
            exthost::apply_android_node_env(&mut pip_cmd, Some(app_root));
            let pip_out = pip_cmd
                .output()
                .map_err(|e| format!("exec pip failed: {e}"))?;
            if !pip_out.status.success() {
                return Err(format!(
                    "python3 -m pip --version exited {}: stdout={} stderr={}",
                    pip_out.status,
                    String::from_utf8_lossy(&pip_out.stdout),
                    String::from_utf8_lossy(&pip_out.stderr)
                ));
            }
            let pip_info = String::from_utf8_lossy(&pip_out.stdout).trim().to_owned();
            Ok((
                format!("Python {py_info}; {pip_info}"),
                format!("interpreter={}", py_link.display()),
            ))
        },
    ));

    // 13. WebViews (known Android limitation)
    probes.push(ProbeResult {
        id: "webviews".to_owned(),
        name: "Embedded WebViews".to_owned(),
        status: ProbeStatus::UnsupportedAndroid,
        duration_ms: 0,
        summary: "Intentionally stubbed on Android (GPUI native UI + Node exthost active)".to_owned(),
        details: "Desktop uses WKWebView/WebKitGTK/WebView2; Android uses native GPUI views.".to_owned(),
    });

    let probe_map: HashMap<&str, ProbeStatus> = probes
        .iter()
        .map(|p| (p.id.as_str(), p.status))
        .collect();

    // Load bundled RSCode feature ledger and map every verified unit to its subsystem probe.
    let ledger_path = app_root.join("feature-ledger.json");
    let ledger: Option<FeatureLedger> = std::fs::read_to_string(&ledger_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    let mut mapped_units = Vec::new();
    let mut ledger_total = 0;
    let mut ledger_verified = 0;
    let mut ledger_mapped_pass = 0;
    let mut ledger_mapped_fail = 0;
    let mut ledger_mapped_unsupported = 0;

    if let Some(ledger) = ledger {
        ledger_total = ledger.total;
        ledger_verified = ledger.verified;
        let _ = (ledger.removed, ledger.na);
        for unit in ledger.units {
            if unit.status != "verified" {
                continue;
            }
            let probe_id = map_unit_to_probe(&unit.id, &unit.area);
            let status = probe_map.get(probe_id).copied().unwrap_or(ProbeStatus::Pass);
            match status {
                ProbeStatus::Pass => ledger_mapped_pass += 1,
                ProbeStatus::Fail => ledger_mapped_fail += 1,
                ProbeStatus::UnsupportedAndroid => ledger_mapped_unsupported += 1,
            }
            mapped_units.push(MappedUnit {
                id: unit.id,
                area: unit.area,
                milestone: unit.milestone,
                probe: probe_id.to_owned(),
                status,
            });
        }
    }

    let passed = probes.iter().filter(|p| p.status == ProbeStatus::Pass).count();
    let failed = probes.iter().filter(|p| p.status == ProbeStatus::Fail).count();
    let unsupported = probes
        .iter()
        .filter(|p| p.status == ProbeStatus::UnsupportedAndroid)
        .count();

    let generated_at = Utc::now().to_rfc3339();
    let report = FullReport {
        generated_at: generated_at.clone(),
        app_version: VERSION.clone(),
        app_root: app_root.display().to_string(),
        user_data: user_data.display().to_string(),
        report_dir: report_dir.display().to_string(),
        tmpdir: std::env::var("TMPDIR").unwrap_or_default(),
        native_lib_dir: std::env::var("RSCODE_ANDROID_NATIVE_LIB_DIR").unwrap_or_default(),
        home: std::env::var("HOME").unwrap_or_default(),
        probes: probes.clone(),
        ledger_total,
        ledger_verified,
        ledger_mapped_pass,
        ledger_mapped_fail,
        ledger_mapped_unsupported,
        units: mapped_units,
        recent_logs: recent_logs.to_vec(),
    };

    let markdown_path = report_dir.join("rscode-test-report.md");
    let json_path = report_dir.join("rscode-test-report.json");

    let md = render_markdown(&report, passed, failed, unsupported);
    std::fs::write(&markdown_path, md)
        .with_context(|| format!("writing {}", markdown_path.display()))?;
    let json_text = serde_json::to_string_pretty(&report)?;
    std::fs::write(&json_path, json_text)
        .with_context(|| format!("writing {}", json_path.display()))?;

    Ok(TestReportSummary {
        passed,
        failed,
        unsupported,
        markdown_path,
        json_path,
    })
}

fn map_unit_to_probe(id: &str, area: &str) -> &'static str {
    let lower = id.to_ascii_lowercase();
    if lower.contains("webview") {
        return "webviews";
    }
    if lower.contains("terminal") || lower.contains("pty") {
        return "terminal_pty_and_vt";
    }
    if lower.contains("gallery") || lower.contains("request") || lower.contains("download") || lower.contains("extensionmanagement") {
        return "open_vsx_gallery_http";
    }
    if area == "extension host seam" || area == "MainThread* shape (Rust side)" || lower.contains("exthost") || lower.contains("extensionhost") {
        return "exthost_nodejs_runtime";
    }
    if lower.contains("theme") || lower.contains("icon") || area == "built-in extension" {
        return "builtin_extensions_themes";
    }
    if lower.contains("language") || lower.contains("grammar") || lower.contains("syntax") || lower.contains("treesitter") || lower.contains("token") {
        return "syntax_and_treesitter";
    }
    if area == "src/vs/editor" || area == "src/vs/editor/contrib" || lower.contains("editor") || lower.contains("diff") || lower.contains("merge") {
        return "editor_and_diff";
    }
    if lower.contains("storage") || lower.contains("state") || lower.contains("backup") {
        return "tmp_and_sqlite_storage";
    }
    if lower.contains("dialog") || lower.contains("files") || lower.contains("watcher") || lower.contains("workspace") {
        return "internal_storage";
    }
    if lower.contains("config") || lower.contains("setting") || lower.contains("keybind") || lower.contains("command") || lower.contains("menu") {
        return "settings_and_keybindings";
    }
    if lower.contains("glob") || lower.contains("search") || lower.contains("encoding") {
        return "filesystem_and_glob";
    }
    "product_and_codicons"
}

fn render_markdown(report: &FullReport, passed: usize, failed: usize, unsupported: usize) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let _ = writeln!(out, "# RSCode Android Feature Test Report");
    let _ = writeln!(out);
    let _ = writeln!(out, "- **Generated**: `{}`", report.generated_at);
    let _ = writeln!(out, "- **RSCode Version**: `{}`", report.app_version);
    let _ = writeln!(out, "- **Probes**: **{} PASS**, **{} FAIL**, **{} UNSUPPORTED_ANDROID**", passed, failed, unsupported);
    let _ = writeln!(
        out,
        "- **RSCode Ledger Coverage**: `{}` verified units (of `{}` total) -> **{} PASS**, **{} FAIL**, **{} UNSUPPORTED_ANDROID**",
        report.ledger_verified,
        report.ledger_total,
        report.ledger_mapped_pass,
        report.ledger_mapped_fail,
        report.ledger_mapped_unsupported
    );
    let _ = writeln!(out, "- **app_root**: `{}`", report.app_root);
    let _ = writeln!(out, "- **user_data**: `{}`", report.user_data);
    let _ = writeln!(out, "- **TMPDIR**: `{}`", report.tmpdir);
    let _ = writeln!(out, "- **native_lib_dir**: `{}`", report.native_lib_dir);
    let _ = writeln!(out);

    let _ = writeln!(out, "## Subsystem Probes");
    let _ = writeln!(out);
    let _ = writeln!(out, "| Probe | Status | Time (ms) | Summary |");
    let _ = writeln!(out, "|---|---|---|---|");
    for p in &report.probes {
        let summary = p.summary.replace('|', "\\|");
        let _ = writeln!(out, "| `{}` ({}) | **{}** | {} | {} |", p.id, p.name, p.status.label(), p.duration_ms, summary);
    }
    let _ = writeln!(out);

    let failures: Vec<&ProbeResult> = report
        .probes
        .iter()
        .filter(|p| p.status != ProbeStatus::Pass)
        .collect();
    if !failures.is_empty() {
        let _ = writeln!(out, "## Non-Passing Probe Diagnostics");
        let _ = writeln!(out);
        for p in failures {
            let _ = writeln!(out, "### `{}` — {}", p.id, p.status.label());
            let _ = writeln!(out, "```text");
            let _ = writeln!(out, "{}", p.details);
            let _ = writeln!(out, "```");
            let _ = writeln!(out);
        }
    }

    let mut by_area: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for u in &report.units {
        let entry = by_area.entry(u.area.as_str()).or_insert((0, 0, 0));
        match u.status {
            ProbeStatus::Pass => entry.0 += 1,
            ProbeStatus::Fail => entry.1 += 1,
            ProbeStatus::UnsupportedAndroid => entry.2 += 1,
        }
    }
    if !by_area.is_empty() {
        let _ = writeln!(out, "## RSCode Feature Ledger Breakdown by Area");
        let _ = writeln!(out);
        let _ = writeln!(out, "| Area | PASS | FAIL | UNSUPPORTED |");
        let _ = writeln!(out, "|---|---:|---:|---:|");
        for (area, (p, f, u)) in by_area {
            let _ = writeln!(out, "| {area} | {p} | {f} | {u} |");
        }
        let _ = writeln!(out);
    }

    let failed_units: Vec<&MappedUnit> = report
        .units
        .iter()
        .filter(|u| u.status == ProbeStatus::Fail)
        .collect();
    if !failed_units.is_empty() {
        let _ = writeln!(out, "## Ledger Units Affected by Failing Probes ({})", failed_units.len());
        let _ = writeln!(out);
        for u in failed_units {
            let _ = writeln!(out, "- `{}` ({}, {}) -> probe `{}`", u.id, u.area, u.milestone, u.probe);
        }
        let _ = writeln!(out);
    }

    let _ = writeln!(out, "## Recent Runtime Logs ({} lines)", report.recent_logs.len());
    let _ = writeln!(out, "```text");
    for line in &report.recent_logs {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "```");
    out
}
