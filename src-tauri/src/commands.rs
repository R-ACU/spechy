//! Tauri commands. Names and argument names mirror `src/lib/ipc.ts` exactly;
//! Tauri maps the camelCase JS arguments to these snake_case parameters.

use tauri::{Emitter, Manager};

use crate::model::{
    new_id, now_ms, DictationMode, DictationState, DictionaryEntry, FailedDictation, HardwareProfile, HistoryEntry, HistoryPage,
    LocalModelFit, LocalServerStatus, MicDevice, ModelInfo, Settings, Snippet, Stats, Transform, EV_SETTINGS_CHANGED,
};

// ---------- Settings ----------

#[tauri::command]
pub fn suspend_hotkeys(suspended: bool) {
    crate::hotkey::set_suspended(suspended);
}

#[tauri::command]
pub fn get_settings() -> Settings {
    crate::settings::current()
}

// ---------- Pill (Settings > Pill) ----------

/// One style card: id, name, one line and the real renderer's picture as a PNG data URL.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PillStyleCard {
    id: &'static str,
    name: &'static str,
    line: &'static str,
    /// `data:image/png;base64,...`, empty where no offscreen renderer exists.
    image: String,
    /// Physical pixels of the picture and the device pixel ratio it was drawn for.
    width: u32,
    height: u32,
}

/// Every pill style for the settings cards, drawn for the page's device pixel ratio.
#[tauri::command]
pub async fn pill_styles(dpr: f32) -> Result<Vec<PillStyleCard>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use base64::Engine;
        crate::pill::PillStyle::ALL
            .into_iter()
            .map(|style| {
                let picture = crate::pill::style_card_png(style, dpr);
                let (width, height, image) = match picture {
                    Some((w, h, png)) => (
                        w,
                        h,
                        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)),
                    ),
                    None => (0, 0, String::new()),
                };
                PillStyleCard { id: style.id(), name: style.name(), line: style.line(), image, width, height }
            })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Shows the real pill for `hold_ms` (0 ends it now) with an unsaved size, style or
/// position (DIP above the work area bottom): the size and position sliders and the style
/// cards. Ignored while a dictation runs.
#[tauri::command]
pub fn pill_preview(hold_ms: u64, scale: Option<u32>, style: Option<String>, offset: Option<u32>) {
    if hold_ms == 0 {
        crate::pill::preview_end();
        return;
    }
    if crate::pipeline::dictation_running() {
        return;
    }
    if let Some(scale) = scale {
        crate::pill::set_scale(scale);
    }
    if let Some(style) = style {
        crate::pill::set_style(crate::pill::PillStyle::from_id(&style));
    }
    if let Some(offset) = offset {
        crate::pill::set_offset(Some(offset));
    }
    crate::pill::preview_show(hold_ms.min(30_000));
}

/// Range of the position slider in DIP for the primary monitor: from just above the taskbar
/// to the middle of the work area.
#[tauri::command]
pub fn pill_offset_range(app: tauri::AppHandle) -> PillOffsetRange {
    let height = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| m.work_area().size.height as f64 / m.scale_factor().max(0.5))
        .unwrap_or(720.0);
    PillOffsetRange { min: crate::pill::MIN_OFFSET_DIP, max: crate::pill::max_offset_dip(height) }
}

#[derive(serde::Serialize)]
pub struct PillOffsetRange {
    pub min: u32,
    pub max: u32,
}

#[tauri::command]
pub fn set_settings(app: tauri::AppHandle, settings: Settings) -> Result<Settings, String> {
    for (label, chord) in [
        ("Push to talk", &settings.hotkeys.push_to_talk),
        ("Hands free", &settings.hotkeys.hands_free),
        ("Command", &settings.hotkeys.command),
        ("Prompt forge", &settings.hotkeys.prompt),
        ("Paste last dictation", &settings.hotkeys.paste_last),
        ("Scratchpad", &settings.hotkeys.scratchpad),
    ] {
        crate::hotkey::parse_chord(chord)
            .map_err(|e| format!("{label} shortcut is not valid: {e}"))?;
    }
    let paste = crate::hotkey::parse_chord(&settings.hotkeys.paste_last)?;
    if !paste.iter().any(|key| !matches!(*key, 0x10 | 0x11 | 0x12 | 0x5B)) {
        return Err("Paste last dictation needs a letter, number or function key.".into());
    }
    for chord in [
        &settings.hotkeys.push_to_talk,
        &settings.hotkeys.hands_free,
        &settings.hotkeys.command,
        &settings.hotkeys.prompt,
        &settings.hotkeys.scratchpad,
    ] {
        let other = crate::hotkey::parse_chord(chord)?;
        if other.iter().all(|key| paste.contains(key)) || paste.iter().all(|key| other.contains(key)) {
            return Err("Paste last dictation must not overlap another shortcut.".into());
        }
    }
    // The backend counts the clipboard hint itself; a page with an older copy must not reset it.
    let mut settings = settings;
    settings.clipboard_hint_count = settings.clipboard_hint_count.max(crate::settings::current().clipboard_hint_count);
    // The close hint's counters belong to the backend (close_hint.rs): an older copy in the page
    // must never bring a used-up or ended hint back.
    settings.close_hint = crate::settings::current().close_hint;
    // Same for the star line after an update (star_ask.rs).
    let current = crate::settings::current();
    settings.star_ask = current.star_ask;
    settings.last_run_version = current.last_run_version;
    let stored = crate::settings::set(settings)?;
    let _ = app.emit(EV_SETTINGS_CHANGED, &stored);
    Ok(stored)
}

#[tauri::command]
pub fn list_microphones() -> Vec<MicDevice> {
    crate::audio::list_devices()
}

/// `provider` is "groq", "openrouter", "custom_stt" or "custom_polish"; the custom
/// ones take their base url from the stored settings.
#[tauri::command]
pub fn test_provider(provider: String, api_key: String) -> Result<String, String> {
    crate::stt::test_key(&provider, &api_key)
}

/// Check a Cloudflare account ID and API token as typed, before they are saved.
#[tauri::command]
pub fn test_cloudflare(account_id: String, api_key: String) -> Result<String, String> {
    crate::cloudflare::test(crate::cloudflare::API_BASE, &account_id, &api_key)
}

/// Models a provider offers, for the settings model picker. Cached for 10 minutes
/// unless `refresh` is true.
#[tauri::command]
pub fn list_models(provider: String, refresh: bool) -> Result<Vec<ModelInfo>, String> {
    crate::stt::list_models(&provider, refresh)
}

// ---------- Local model library ----------

/// RAM, CPU and GPU of this machine, used to score local models.
#[tauri::command]
pub fn local_hardware() -> HardwareProfile {
    crate::local_models::hardware()
}

/// The curated local model catalogue, scored for this PC, best pick first.
#[tauri::command]
pub fn list_local_models() -> Vec<LocalModelFit> {
    crate::local_models::library()
}

/// Download a curated model into the models folder. Progress is streamed to the UI.
#[tauri::command]
pub async fn download_local_model(
    id: String,
    on_progress: tauri::ipc::Channel<crate::local_models::Progress>,
) -> Result<LocalModelFit, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::local_models::download(&id, |value| {
            let _ = on_progress.send(value);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Delete a downloaded model and return the refreshed catalogue.
#[tauri::command]
pub fn remove_local_model(id: String) -> Result<Vec<LocalModelFit>, String> {
    crate::local_models::remove(&id)
}

/// Open the folder downloaded models live in, for use with a local server.
#[tauri::command]
pub fn open_models_dir() -> Result<(), String> {
    let dir = crate::local_models::models_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create the models folder: {e}"))?;
    std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" })
        .arg(dir.as_os_str())
        .spawn()
        .map_err(|e| format!("Could not open the folder: {e}"))?;
    Ok(())
}

// ---------- Microphone preview ----------

/// Start the level meter for `device` ("" = system default). Nothing is recorded,
/// transcribed or pasted: the preview only emits `spechy://mic-level`.
#[tauri::command]
pub fn start_mic_test(device: String) -> Result<(), String> {
    crate::mictest::start(&device)
}

#[tauri::command]
pub fn stop_mic_test() {
    crate::mictest::stop();
}

// ---------- Managed whisper.cpp server ----------

/// Providers of the fallback chain that are paused (rate limit, quota) and whether
/// the on-demand local server runs.
#[tauri::command]
pub fn chain_status() -> crate::chain::ChainStatus {
    crate::chain::status()
}

/// Whether the local server is unpacked and running, plus its log tail.
#[tauri::command]
pub fn local_server_status() -> LocalServerStatus {
    crate::local_server::status()
}

/// Download and unpack one whisper.cpp build ("cpu" or "cuda").
#[tauri::command]
pub async fn install_local_server(
    flavor: String,
    on_progress: tauri::ipc::Channel<crate::local_models::Progress>,
) -> Result<LocalServerStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::local_server::install(&flavor, |value| {
            let _ = on_progress.send(value);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Start the local server for a downloaded model. Waits until it answers.
#[tauri::command]
pub async fn start_local_server(model_id: String, port: u16) -> Result<LocalServerStatus, String> {
    tauri::async_runtime::spawn_blocking(move || crate::local_server::start(&model_id, port))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn stop_local_server() -> LocalServerStatus {
    crate::local_server::stop()
}

/// Whether a server answers at `url` (about a second at most): the status of a custom
/// server in Settings > Providers. Off the UI thread, no model call.
#[tauri::command]
pub async fn probe_server(url: String) -> bool {
    tauri::async_runtime::spawn_blocking(move || crate::stt::server_answers(&url))
        .await
        .unwrap_or(false)
}

#[tauri::command]
pub fn get_app_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub async fn check_for_updates(app: tauri::AppHandle) -> Result<crate::updates::UpdateInfo, String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || crate::updates::check(&version))
        .await.map_err(|error| error.to_string())?
}

// ---------- Dictation ----------

#[tauri::command]
pub fn update_download_status() -> Result<crate::updates::DownloadStatus, String> {
    crate::updates::status()
}

#[tauri::command]
pub async fn download_update(app: tauri::AppHandle, on_progress: tauri::ipc::Channel<crate::updates::Progress>) -> Result<String, String> {
    let version = app.package_info().version.to_string();
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || crate::updates::download(&version, &cache, |value| { let _ = on_progress.send(value); }))
        .await.map_err(|e| e.to_string())?
}

/// Error of `install_update` while a dictation runs; matched by the frontend, keep in step with ipc.ts.
pub const DICTATION_RUNNING: &str = "dictation-running";

#[tauri::command]
pub async fn install_update(app: tauri::AppHandle) -> Result<(), String> {
    // The restart would lose a running dictation. The UI waits on this marker and retries
    // once the dictation is done (src/components/UpdateCheck.tsx).
    if crate::pipeline::dictation_running() {
        return Err(DICTATION_RUNNING.into());
    }
    tauri::async_runtime::spawn_blocking(crate::updates::install).await.map_err(|e| e.to_string())??;
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn get_state() -> DictationState {
    crate::pipeline::state()
}

#[tauri::command]
pub fn start_dictation(mode: DictationMode) -> Result<(), String> {
    crate::pipeline::start(mode)
}

#[tauri::command]
pub fn stop_dictation() {
    crate::pipeline::stop();
}

#[tauri::command]
pub fn cancel_dictation() {
    crate::pipeline::cancel();
}

// ---------- History ----------

#[tauri::command]
pub fn list_history(limit: i64, offset: i64, query: String) -> Result<HistoryPage, String> {
    crate::db::list_history(limit, offset, &query)
}

#[tauri::command]
pub fn delete_history(id: String) -> Result<(), String> {
    crate::db::delete_history(&id)
}

#[tauri::command]
pub fn set_history_flag(id: String, flagged: bool) -> Result<(), String> {
    crate::db::set_history_flag(&id, flagged)
}

#[tauri::command]
pub fn update_history_text(id: String, text: String) -> Result<(), String> {
    crate::db::update_history_text(&id, &text)
}

/// Run the polish step over a stored dictation again and save the result.
#[tauri::command]
pub fn repolish_history(id: String) -> Result<HistoryEntry, String> {
    let entry = crate::db::get_history(&id)?;
    let settings = crate::settings::current();
    let dictionary = crate::db::list_dictionary()?;
    let snippets = crate::db::list_snippets()?;
    let app = crate::winutil::ForegroundApp {
        process_name: entry.app_name.clone(),
        title: entry.app_title.clone(),
        hwnd: 0,
    };
    let result = crate::polish::polish(crate::polish::PolishContext {
        raw: &entry.raw_text,
        settings: &settings,
        dictionary: &dictionary,
        snippets: &snippets,
        app: &app,
        vibe: false,
        command_instruction: None,
        prompt_mode: entry.mode == crate::model::DictationMode::Prompt,
        selection: None,
        screen_terms: &[],
    })?;
    crate::db::update_history_text(&id, &result.text)?;
    crate::db::get_history(&id)
}

#[tauri::command]
pub fn clear_history() -> Result<(), String> {
    crate::db::clear_history()
}

// ---------- Failed dictations ----------

/// Dictations whose transcription failed and whose recording is kept, newest first.
#[tauri::command]
pub fn list_failed_dictations() -> Vec<FailedDictation> {
    crate::failed::list()
}

/// Transcribe a kept recording again. The text lands on the clipboard and in the
/// history; the outcome arrives as events.
#[tauri::command]
pub fn retry_failed_dictation(id: String) -> Result<(), String> {
    crate::pipeline::retry(&id, false)
}

#[tauri::command]
pub fn discard_failed_dictation(id: String) {
    crate::failed::discard(&id);
}

// ---------- Dictionary ----------

#[tauri::command]
pub fn list_dictionary() -> Result<Vec<DictionaryEntry>, String> {
    crate::db::list_dictionary()
}

#[tauri::command]
pub fn add_dictionary(word: String, misspelling: String) -> Result<DictionaryEntry, String> {
    if word.trim().is_empty() {
        return Err("The word must not be empty".into());
    }
    let entry = DictionaryEntry {
        id: new_id(),
        word: word.trim().to_string(),
        misspelling: misspelling.trim().to_string(),
        auto_learned: false,
        starred: false,
        created_at: now_ms(),
        uses: 0,
    };
    crate::db::upsert_dictionary(&entry)?;
    Ok(entry)
}

#[tauri::command]
pub fn update_dictionary(entry: DictionaryEntry) -> Result<DictionaryEntry, String> {
    crate::db::upsert_dictionary(&entry)?;
    Ok(entry)
}

#[tauri::command]
pub fn delete_dictionary(id: String) -> Result<(), String> {
    crate::db::delete_dictionary(&id)
}

#[tauri::command]
pub fn list_dictionary_suggestions() -> Result<Vec<crate::model::DictionarySuggestion>, String> {
    crate::db::list_dictionary_suggestions()
}

/// The user took a suggested correction: it becomes a dictionary entry.
#[tauri::command]
pub fn accept_dictionary_suggestion(misspelling: String, word: String) -> Result<DictionaryEntry, String> {
    let entry = DictionaryEntry {
        id: new_id(),
        word: word.trim().to_string(),
        misspelling: misspelling.trim().to_string(),
        auto_learned: true,
        starred: false,
        created_at: now_ms(),
        uses: 0,
    };
    if entry.word.is_empty() {
        return Err("The word must not be empty".into());
    }
    crate::db::upsert_dictionary(&entry)?;
    crate::db::close_dictionary_suggestion(&misspelling, &word, false)?;
    Ok(entry)
}

#[tauri::command]
pub fn dismiss_dictionary_suggestion(misspelling: String, word: String) -> Result<(), String> {
    crate::db::close_dictionary_suggestion(&misspelling, &word, true)
}

// ---------- Snippets ----------

#[tauri::command]
pub fn list_snippets() -> Result<Vec<Snippet>, String> {
    crate::db::list_snippets()
}

#[tauri::command]
pub fn add_snippet(trigger: String, text: String) -> Result<Snippet, String> {
    if trigger.trim().is_empty() {
        return Err("The trigger must not be empty".into());
    }
    let snippet = Snippet {
        id: new_id(),
        trigger: trigger.trim().to_string(),
        text,
        created_at: now_ms(),
        uses: 0,
    };
    crate::db::upsert_snippet(&snippet)?;
    Ok(snippet)
}

#[tauri::command]
pub fn update_snippet(snippet: Snippet) -> Result<Snippet, String> {
    crate::db::upsert_snippet(&snippet)?;
    Ok(snippet)
}

#[tauri::command]
pub fn delete_snippet(id: String) -> Result<(), String> {
    crate::db::delete_snippet(&id)
}

// ---------- Transforms ----------

#[tauri::command]
pub fn list_transforms() -> Result<Vec<Transform>, String> {
    crate::db::list_transforms()
}

#[tauri::command]
pub fn add_transform(name: String, prompt: String) -> Result<Transform, String> {
    if name.trim().is_empty() {
        return Err("The name must not be empty".into());
    }
    if prompt.trim().is_empty() {
        return Err("The prompt must not be empty".into());
    }
    let transform = Transform {
        id: new_id(),
        name: name.trim().to_string(),
        prompt,
        builtin: false,
        created_at: now_ms(),
    };
    crate::db::upsert_transform(&transform)?;
    Ok(transform)
}

#[tauri::command]
pub fn update_transform(transform: Transform) -> Result<Transform, String> {
    if transform.name.trim().is_empty() || transform.prompt.trim().is_empty() {
        return Err("The name and prompt must not be empty".into());
    }
    crate::db::upsert_transform(&transform)?;
    Ok(transform)
}

#[tauri::command]
pub fn delete_transform(id: String) -> Result<(), String> {
    crate::db::delete_transform(&id)
}

#[tauri::command]
pub fn apply_transform(transform_id: String, text: String) -> Result<String, String> {
    let transform = crate::db::get_transform(&transform_id)?;
    crate::polish::apply_transform(&transform.prompt, &text, &crate::settings::current())
}

// ---------- Scratchpad ----------

#[tauri::command]
pub fn get_scratchpad() -> Result<String, String> {
    crate::db::get_scratchpad()
}

/// Saves what the Scratchpad page shows. `base` is the text the page last got from the
/// backend: a dictation that arrived since then stays at the end instead of being
/// overwritten. Returns what was stored (the page shows that).
#[tauri::command]
pub fn set_scratchpad(text: String, base: Option<String>) -> Result<String, String> {
    crate::db::set_scratchpad(&text, base.as_deref())
}

// ---------- Stats and data ----------

#[tauri::command]
pub fn get_stats() -> Result<Stats, String> {
    crate::db::stats()
}

/// Write the full export next to the database and return the file path.
#[tauri::command]
pub fn export_data() -> Result<String, String> {
    let json = crate::db::export_json()?;
    let name = format!("spechy-export-{}.json", chrono::Local::now().format("%Y-%m-%d"));
    let path = crate::settings::data_dir().join(name);
    std::fs::write(&path, json).map_err(|e| format!("Could not write the export: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn get_data_dir() -> String {
    crate::settings::data_dir().to_string_lossy().to_string()
}

#[tauri::command]
pub fn open_data_dir() -> Result<(), String> {
    let dir = crate::settings::data_dir();
    std::process::Command::new(if cfg!(windows) { "explorer" } else { "xdg-open" })
        .arg(dir.as_os_str())
        .spawn()
        .map_err(|e| format!("Could not open the folder: {e}"))?;
    Ok(())
}

#[tauri::command]
pub fn copy_to_clipboard(text: String) -> Result<(), String> {
    crate::paste::set_clipboard(&text)
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")) {
        return Err("Only web links can be opened".into());
    }
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let result = unsafe { ShellExecuteW(None, windows::core::w!("open"), PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL) };
        if result.0 as isize <= 32 { return Err("Could not open the link.".into()); }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map(|_| ())
            .map_err(|_| "Could not open the link.".into())
    }
}

// ---------- Window ----------

#[tauri::command]
pub fn window_minimize(app: tauri::AppHandle) -> Result<(), String> {
    // Hyprland ignores minimize requests. The desktop parks windows on the special
    // workspace "minimized" instead (projects/linux/hypr/config/desktops.lua).
    #[cfg(target_os = "linux")]
    if let Some(addr) = crate::winutil::own_window_address() {
        let lua = format!("hl.dsp.window.move({{ workspace = \"special:minimized\", follow = false, window = \"address:{addr}\" }})");
        if crate::winutil::hypr_dispatch(&lua) {
            return Ok(());
        }
    }
    if let Some(w) = app.get_webview_window("main") {
        w.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn window_toggle_maximize(app: tauri::AppHandle) -> Result<(), String> {
    // Floating windows on Hyprland maximize through its fullscreen mode 1 (keeps the bar).
    #[cfg(target_os = "linux")]
    if let Some(addr) = crate::winutil::own_window_address() {
        let lua = format!("hl.dsp.window.fullscreen({{ mode = 1, window = \"address:{addr}\" }})");
        if crate::winutil::hypr_dispatch(&lua) {
            return Ok(());
        }
    }
    if let Some(w) = app.get_webview_window("main") {
        let maximized = w.is_maximized().map_err(|e| e.to_string())?;
        if maximized {
            w.unmaximize().map_err(|e| e.to_string())?;
        } else {
            w.maximize().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Destroy the webview so its memory is released; the app stays alive in the tray.
#[tauri::command]
pub fn window_close(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        w.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}
