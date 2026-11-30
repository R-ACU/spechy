//! One-time notice, bottom right: Spechy pulled the window where a dictation started back to
//! the front. It offers to switch that off (`return_to_start_window`). A small transparent
//! webview window (`notice.html`) that never takes the focus and closes itself; shown at most
//! once per installation (`return_notice_shown`).

use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::model::EV_SETTINGS_CHANGED;

const LABEL: &str = "notice";
/// Logical size of the notice window. The card fills it exactly: transparent pixels of a
/// webview window still catch clicks, so there is no empty margin around the card.
const WIDTH: f64 = 440.0;
const HEIGHT: f64 = 100.0;
/// Gap to the screen edges (logical px).
const MARGIN: f64 = 20.0;
/// Extra gap when the taskbar hides itself (its height when it slides in, logical px).
const AUTOHIDE_BAR: f64 = 48.0;

/// Marks the notice as shown, then opens it. Called from a pipeline worker thread.
pub fn show_return_notice() {
    let mut settings = crate::settings::current();
    if settings.return_notice_shown {
        return;
    }
    settings.return_notice_shown = true;
    if let Err(e) = crate::settings::save(&settings) {
        log::warn!("notice: could not remember that it was shown: {e}");
    }
    if let Some(app) = crate::pipeline::app() {
        let _ = app.emit(EV_SETTINGS_CHANGED, &settings);
        // Building a webview waits for the main thread; the dictation must not wait for it.
        let app = app.clone();
        std::thread::spawn(move || open(&app));
    }
}

fn open(app: &tauri::AppHandle) {
    if let Some(old) = app.get_webview_window(LABEL) {
        let _ = old.close();
    }
    let mut builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("notice.html".into()))
        .title("Spechy")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false);
    // All webviews share one WebView2 environment; different browser arguments than the
    // main window make the creation fail (HRESULT 0x8007139F). Take them from its config.
    if let Some(args) = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .and_then(|w| w.additional_browser_args.clone())
    {
        builder = builder.additional_browser_args(&args);
    }
    let window = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("notice: window could not be created: {e}");
            return;
        }
    };
    // Bottom right of the primary work area, in physical pixels.
    if let Ok(Some(monitor)) = window.primary_monitor() {
        let scale = monitor.scale_factor();
        let area = monitor.work_area();
        let w = (WIDTH * scale).round() as i32;
        let h = (HEIGHT * scale).round() as i32;
        // An auto-hidden taskbar gives the whole screen as work area; stay clear of
        // where it slides in.
        let full = monitor.size();
        let hidden_bar = area.size.height >= full.height && area.size.width >= full.width;
        let margin = if hidden_bar { MARGIN + AUTOHIDE_BAR } else { MARGIN };
        let m = (margin * scale).round() as i32;
        let x = area.position.x + area.size.width as i32 - w - m;
        let y = area.position.y + area.size.height as i32 - h - m;
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    }
    show_without_focus(&window);
}

/// Shows the window without activating it, so the paste target keeps the keyboard.
/// WS_EX_NOACTIVATE keeps it that way when the notice is clicked, WS_EX_TOOLWINDOW without
/// WS_EX_APPWINDOW keeps it out of Alt+Tab and the taskbar.
#[cfg(target_os = "windows")]
fn show_without_focus(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, SW_SHOWNOACTIVATE, WS_EX_APPWINDOW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };
    match window.hwnd() {
        Ok(hwnd) => unsafe {
            let hwnd = HWND(hwnd.0 as *mut core::ffi::c_void);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let ex = (ex & !(WS_EX_APPWINDOW.0 as isize)) | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        },
        Err(_) => {
            let _ = window.show();
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn show_without_focus(window: &tauri::WebviewWindow) {
    let _ = window.show();
}

/// "Disable" in the notice: paste into the window in front from now on.
#[tauri::command]
pub fn notice_disable_return(app: tauri::AppHandle) -> Result<(), String> {
    let mut settings = crate::settings::current();
    settings.return_to_start_window = false;
    settings.return_notice_shown = true;
    let stored = crate::settings::set(settings)?;
    let _ = app.emit(EV_SETTINGS_CHANGED, &stored);
    Ok(())
}

#[tauri::command]
pub fn notice_close(app: tauri::AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.close();
    }
}

/// Developer tool: open the notice now, without the once-only check.
#[tauri::command]
pub fn notice_dev_show(app: tauri::AppHandle) -> Result<(), String> {
    if !cfg!(debug_assertions) {
        return Err("Only available in debug builds.".into());
    }
    // Off the command thread: building a window inside a synchronous command can block.
    std::thread::spawn(move || open(&app));
    Ok(())
}
