//! The native window: a borderless layered window with per-pixel alpha (rounded corners, own
//! title bar), an owned click-through shadow window behind it, per-monitor DPI, timers, input,
//! and the side effects the view asks for (folder picker, clipboard, log, launch).
use super::canvas::Canvas;
use super::paint::{H, RADIUS, W};
use super::view::{Action, App, Step};
use crate::install::{self, Choices, Event, Job};
use crate::log;
use crate::options::{self, Places};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TIMER: usize = 1;
const MOUSE_LEAVE: u32 = 0x02A3;
const WM_WAKE: u32 = WM_APP + 1;
/// Shadow margin around the window in DIP.
const MARGIN: f32 = 40.0;

pub struct Setup {
    pub start: Step,
    pub version: String,
    pub dir: PathBuf,
    pub places: Places,
    pub args: crate::args::Args,
    pub size_mb: u64,
}

struct Host {
    app: App,
    setup: Setup,
    hwnd: HWND,
    shadow: HWND,
    scale: f32,
    canvas: Canvas,
    shadow_px: Option<(f32, Canvas)>,
    surface: Option<(HDC, HBITMAP, HGDIOBJ, *mut u8, i32, i32)>,
    started: Instant,
    events: Option<Receiver<Event>>,
    tracking: bool,
    interval: u32,
    close_base: Option<(i32, i32)>,
    shown: bool,
    hidden_applied: bool,
    shadow_state: Option<(u8, Option<(i32, i32)>, u32)>,
    /// TESTCODE (2026-11-29): sandbox autopilot (env SPECHY_SETUP_AUTOPILOT), see `autopilot`.
    pilot: Option<(String, Step, f64, u32)>,
    /// Frame cost statistics: (frames, render s, present s), logged every 300 frames.
    stats: (u32, f64, f64),
    last_opacity: f32,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// Runs `f` on the host. Re-entrant calls (a modal dialog pumping our timer while an action
/// runs) find the host busy and are skipped.
fn with<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| match h.try_borrow_mut() {
        Ok(mut slot) => slot.as_mut().map(f),
        Err(_) => None,
    })
}

/// Windows "Show animations in Windows" off means reduced motion.
pub fn reduced_motion() -> bool {
    unsafe {
        let mut on = BOOL(1);
        let ok = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        ok.is_ok() && !on.as_bool()
    }
}

pub fn run(setup: Setup) -> i32 {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let hinst = HINSTANCE(instance.0);
        let icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_main),
            hInstance: hinst,
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("SpechySetupWindow"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let shadow_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_shadow),
            hInstance: hinst,
            lpszClassName: w!("SpechySetupShadow"),
            ..Default::default()
        };
        RegisterClassExW(&shadow_class);

        // Centre on the monitor under the mouse, at that monitor's DPI.
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let area = info.rcWork;
        let (ww, wh) = ((W * scale).round() as i32, (H * scale).round() as i32);
        let x = area.left + (area.right - area.left - ww) / 2;
        let y = area.top + (area.bottom - area.top - wh) / 2;

        let update = setup.start == Step::Update;
        let quiet = update || (cfg!(feature = "sandbox") && std::env::var_os("SPECHY_SETUP_AUTOPILOT").is_some());
        // The update view must be seen without taking focus: topmost and never activated, like
        // the pill. Spechy's own window is gone by then; the user just clicked "Update now".
        let ex = if quiet { WS_EX_LAYERED | WS_EX_APPWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE } else { WS_EX_LAYERED | WS_EX_APPWINDOW };
        let Ok(hwnd) = CreateWindowExW(
            ex,
            w!("SpechySetupWindow"),
            w!("Spechy Setup"),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            x,
            y,
            ww,
            wh,
            None,
            None,
            hinst,
            None,
        ) else {
            log!("window creation failed");
            return install::EXIT_START;
        };
        let shadow = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("SpechySetupShadow"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            hwnd,
            None,
            hinst,
            None,
        )
        .unwrap_or_default();

        let reduced = reduced_motion();
        let choices = Choices { autostart: true, desktop: true };
        let app = App::new(setup.start, &setup.version, reduced, choices, options::display_path(&setup.dir), setup.size_mb);
        let host = Host {
            app,
            setup,
            hwnd,
            shadow,
            scale: GetDpiForWindow(hwnd).max(96) as f32 / 96.0,
            canvas: Canvas::new(1, 1),
            shadow_px: None,
            surface: None,
            started: Instant::now(),
            events: None,
            tracking: false,
            interval: 0,
            close_base: None,
            shown: false,
            hidden_applied: false,
            shadow_state: None,
            stats: (0, 0.0, 0.0),
            last_opacity: -1.0,
            pilot: if cfg!(feature = "sandbox") { std::env::var("SPECHY_SETUP_AUTOPILOT").ok().map(|p| (p, Step::Welcome, 0.0, 0)) } else { None },
        };
        HOST.with(|h| *h.borrow_mut() = Some(host));
        log!("window: scale {scale} reduced={reduced} update={update}");
        if update {
            with(|h| h.start_worker());
        }
        frame();
        with(|h| {
            if quiet {
                // Started by Spechy's updater while the user works elsewhere: never take focus.
                let _ = ShowWindow(h.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(h.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            } else {
                let _ = ShowWindow(h.hwnd, SW_SHOW);
                if !SetForegroundWindow(h.hwnd).as_bool() {
                    // Started by a process without foreground rights (a script, a download
                    // manager): Windows keeps the focus where it is. Still put the window above
                    // the others instead of behind them, and flash its taskbar button.
                    let _ = SetWindowPos(h.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    let _ = SetWindowPos(h.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    let flash = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd: h.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                    let _ = FlashWindowEx(&flash);
                    log!("no foreground rights: raised without focus");
                }
            }
            h.shown = true;
            h.place_shadow();
            let _ = ShowWindow(h.shadow, SW_SHOWNOACTIVATE);
        });
        frame();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let code = msg.wParam.0 as i32;
        HOST.with(|h| h.borrow_mut().take());
        code
    }
}

impl Host {
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn start_worker(&mut self) {
        self.app.begin_install();
        let (tx, rx) = channel();
        self.events = Some(rx);
        let dir = self.app_dir();
        let update = self.app.st.update_mode;
        let job = Job {
            update,
            inner_args: if update { self.setup.args.tail.clone() } else { crate::args::interactive_inner(&self.setup.args, &dir.display().to_string()) },
            dir,
            choices: if update { None } else { Some(self.app.st.choices) },
            places: self.setup.places.clone(),
        };
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let wake = || unsafe {
                let _ = PostMessageW(HWND(hwnd as *mut _), WM_WAKE, WPARAM(0), LPARAM(0));
            };
            let mut last = Instant::now() - std::time::Duration::from_secs(1);
            let result = install::run(&job, &mut |e| {
                // Progress at most every 30 ms; the window animates in between anyway.
                if matches!(e, Event::Progress(..)) && last.elapsed().as_millis() < 30 {
                    return;
                }
                last = Instant::now();
                let _ = tx.send(e);
                wake();
            });
            let _ = tx.send(match result {
                Ok(()) => Event::Done,
                Err(f) => Event::Failed(f),
            });
            wake();
        });
    }

    fn app_dir(&self) -> PathBuf {
        self.setup.dir.clone()
    }

    fn handle(&mut self, action: Action) {
        let hwnd = self.hwnd;
        match action {
            Action::None | Action::Exit(_) | Action::Hide => {}
            Action::Minimize => unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            },
            Action::StartInstall => self.start_worker(),
            Action::ChooseFolder => {
                if let Some(picked) = pick_folder(hwnd, &self.setup.dir) {
                    let dir = options::folder_from_pick(&picked);
                    log!("folder: {}", dir.display());
                    self.app.set_dir_display(options::display_path(&dir));
                    self.setup.dir = dir;
                }
            }
            Action::CopyDetails => {
                let extra = format!("Folder: {}\r\nLog: {}\r\n\r\n{}", self.setup.dir.display(), crate::log::path().display(), crate::log::tail(12));
                copy_text(hwnd, &self.app.details(&extra));
            }
            Action::OpenLog => unsafe {
                windows::Win32::UI::Shell::ShellExecuteW(hwnd, w!("open"), &HSTRING::from(crate::log::path().as_os_str()), None, None, SW_SHOWNORMAL);
            },
            Action::Launch => {
                if let Err(e) = options::launch(&self.setup.dir) {
                    log!("launch: {e}");
                }
            }
        }
    }

    fn place_shadow(&self) {
        unsafe {
            let mut r = RECT::default();
            if GetWindowRect(self.hwnd, &mut r).is_ok() {
                let m = (MARGIN * self.scale).round() as i32;
                let _ = SetWindowPos(self.shadow, None, r.left - m, r.top - m, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
            }
        }
    }
}

/// One frame: worker events, animation, drawing, presenting, timer cadence.
fn frame() {
    let quit = with(|h| unsafe {
        let now = h.now();
        if let Some(rx) = &h.events {
            let events: Vec<Event> = rx.try_iter().collect();
            for e in events {
                match e {
                    Event::Progress(p, s) => h.app.on_progress(p, s),
                    Event::Done => h.app.on_done(),
                    Event::Failed(f) => h.app.on_failed(f),
                }
            }
        }
        let action = h.app.tick(now);
        h.handle(action);
        autopilot(h, now);
        if let Some(code) = h.app.exit_code {
            return Some(code);
        }
        let scale = h.scale;
        let t0 = Instant::now();
        h.app.render(&mut h.canvas, scale);
        let t1 = Instant::now();
        let (opacity, dy) = h.app.window_fx();
        if h.app.is_closing() && h.close_base.is_none() {
            let mut r = RECT::default();
            let _ = GetWindowRect(h.hwnd, &mut r);
            h.close_base = Some((r.left, r.top));
        }
        let pos = if h.app.is_closing() { h.close_base.map(|(x, y)| (x, y + (dy * scale).round() as i32)) } else { None };
        if !h.app.is_closing() {
            h.close_base = None;
        }
        let changed = h.app.take_dirty();
        if changed || h.app.is_closing() || h.last_opacity != opacity {
            present(h, opacity, pos);
            h.last_opacity = opacity;
        }
        present_shadow(h, opacity, pos);
        h.stats.0 += 1;
        h.stats.1 += (t1 - t0).as_secs_f64();
        h.stats.2 += t1.elapsed().as_secs_f64();
        if h.stats.0 == 300 {
            log!("frames: render {:.2} ms, present {:.2} ms, interval {} ms", h.stats.1 * 1000.0 / 300.0, h.stats.2 * 1000.0 / 300.0, h.interval);
            h.stats = (0, 0.0, 0.0);
        }
        // A failed update stays until it is read: no longer above everything, clickable as usual.
        if h.app.st.step == Step::Error && GetWindowLongW(h.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
            let _ = SetWindowPos(h.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            SetWindowLongW(h.hwnd, GWL_EXSTYLE, (GetWindowLongW(h.hwnd, GWL_EXSTYLE) as u32 & !WS_EX_NOACTIVATE.0) as i32);
        }
        // hide or show again (an error after closing mid-install brings the window back)
        if h.app.hidden != h.hidden_applied && h.shown {
            h.hidden_applied = h.app.hidden;
            let cmd = if h.app.hidden { SW_HIDE } else { SW_SHOWNOACTIVATE };
            let _ = ShowWindow(h.hwnd, cmd);
            let _ = ShowWindow(h.shadow, cmd);
        }
        let interval = if h.app.animating() {
            10
        } else if h.app.field_live() {
            33
        } else {
            0
        };
        if interval != h.interval {
            h.interval = interval;
            if interval == 0 {
                let _ = KillTimer(h.hwnd, TIMER);
            } else {
                SetTimer(h.hwnd, TIMER, interval, None);
            }
        }
        None
    })
    .flatten();
    if let Some(code) = quit {
        log!("exit {code}");
        unsafe {
            with(|h| {
                let _ = DestroyWindow(h.shadow);
                let _ = DestroyWindow(h.hwnd);
            });
            PostQuitMessage(code);
        }
    }
}

/// TESTCODE (2026-11-29): drives the window without input for unattended sandbox runs.
/// "install": Welcome, Install, Done, Close. "options": Welcome, Options, both switches off,
/// Install, Done, Close. With SPECHY_DUMMY_FAIL the run ends on Error, which closes after 2 s.
fn autopilot(h: &mut Host, now: f64) {
    if !cfg!(feature = "sandbox") {
        return;
    }
    let Some((plan, seen, since, done)) = h.pilot.clone() else { return };
    let step = h.app.st.step;
    let since = if step != seen { now } else { since };
    let el = now - since;
    let mut next = done;
    let mut act = |id, n: u32, at: f64, h: &mut Host| {
        if next < n && el > at {
            next = n;
            let a = h.app.activate(id);
            h.handle(a);
        }
    };
    use super::paint::Id;
    match (plan.as_str(), step) {
        ("install", Step::Welcome) => act(Id::Install, 1, 1.5, h),
        ("options", Step::Welcome) => act(Id::Options, 1, 1.5, h),
        ("options", Step::Options) => {
            act(Id::Autostart, 2, 1.2, h);
            act(Id::Desktop, 3, 1.6, h);
            act(Id::Install, 4, 2.4, h);
        }
        (_, Step::Done) => act(Id::Finish, 9, 2.0, h),
        (_, Step::Error) => act(Id::Close, 9, 2.0, h),
        _ => {}
    }
    h.pilot = Some((plan, step, since, next));
}

unsafe fn present(h: &mut Host, opacity: f32, pos: Option<(i32, i32)>) {
    let (w, hgt) = (h.canvas.w, h.canvas.h);
    let need_new = match &h.surface {
        Some((_, _, _, _, sw, sh)) => *sw != w || *sh != hgt,
        None => true,
    };
    if need_new {
        if let Some((dc, bmp, old, _, _, _)) = h.surface.take() {
            SelectObject(dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(dc);
        }
        let Some(s) = make_surface(w, hgt) else { return };
        h.surface = Some(s);
    }
    let Some((dc, _, _, bits, _, _)) = h.surface else { return };
    std::ptr::copy_nonoverlapping(h.canvas.px.as_ptr(), bits, (w * hgt * 4) as usize);
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
    let size = SIZE { cx: w, cy: hgt };
    let src = POINT { x: 0, y: 0 };
    let dst = pos.map(|(x, y)| POINT { x, y });
    let _ = UpdateLayeredWindow(h.hwnd, None, dst.as_ref().map(|p| p as *const POINT), Some(&size), dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
}

unsafe fn make_surface(w: i32, h: i32) -> Option<(HDC, HBITMAP, HGDIOBJ, *mut u8, i32, i32)> {
    let dc = CreateCompatibleDC(None);
    let header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &header, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let old = SelectObject(dc, HGDIOBJ(bmp.0));
    Some((dc, bmp, old, bits as *mut u8, w, h))
}

/// The soft shadow and the hairline ring (CSS `0 0 0 1px` plus a drop shadow), in a separate
/// click-through window so clicks next to the setup window reach what is behind it.
pub fn shadow_canvas(scale: f32) -> Canvas {
    let m = MARGIN * scale;
    let (ww, wh) = (W * scale, H * scale);
    let cw = (ww + 2.0 * m).round() as i32;
    let ch = (wh + 2.0 * m).round() as i32;
    let mut alpha = vec![0f32; (cw * ch) as usize];
    let off = 12.0 * scale;
    let mut shape = Canvas::new(cw, ch);
    shape.rrect(m, m + off, ww, wh, RADIUS * scale, [255.0, 255.0, 255.0], 1.0);
    for (i, a) in alpha.iter_mut().enumerate() {
        *a = shape.px[i * 4 + 3] as f32 / 255.0;
    }
    let r = (12.0 * scale).round() as usize;
    let (w, h) = (cw as usize, ch as usize);
    let mut tmp = alpha.clone();
    for _ in 0..3 {
        for y in 0..h {
            let mut sum = 0.0;
            for k in 0..=2 * r {
                sum += alpha[y * w + k.saturating_sub(r).min(w - 1)];
            }
            for x in 0..w {
                tmp[y * w + x] = sum / (2 * r + 1) as f32;
                sum += alpha[y * w + (x + r + 1).min(w - 1)] - alpha[y * w + x.saturating_sub(r)];
            }
        }
        for x in 0..w {
            let mut sum = 0.0;
            for k in 0..=2 * r {
                sum += tmp[k.saturating_sub(r).min(h - 1) * w + x];
            }
            for y in 0..h {
                alpha[y * w + x] = sum / (2 * r + 1) as f32;
                sum += tmp[(y + r + 1).min(h - 1) * w + x] - tmp[y.saturating_sub(r) * w + x];
            }
        }
    }
    let mut c = Canvas::new(cw, ch);
    let mut hole = Canvas::new(cw, ch);
    hole.rrect(m, m, ww, wh, RADIUS * scale, [255.0, 255.0, 255.0], 1.0);
    for i in 0..(w * h) {
        let inside = hole.px[i * 4 + 3] as f32 / 255.0;
        let a = (alpha[i] * 0.42 * (1.0 - inside) * 255.0).round() as u8;
        c.px[i * 4 + 3] = a;
    }
    // hairline just outside the window edge
    c.rrect_stroke(m - scale, m - scale, ww + 2.0 * scale, wh + 2.0 * scale, (RADIUS + 1.0) * scale, scale, [237.0, 232.0, 221.0], 0.09);
    c
}

unsafe fn present_shadow(h: &mut Host, opacity: f32, pos: Option<(i32, i32)>) {
    if h.shadow.0.is_null() {
        return;
    }
    let scale = h.scale;
    if h.shadow_px.as_ref().map(|(s, _)| *s != scale).unwrap_or(true) {
        h.shadow_px = Some((scale, shadow_canvas(scale)));
    }
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let state = (alpha, pos, scale.to_bits());
    if h.shadow_state == Some(state) {
        return;
    }
    h.shadow_state = Some(state);
    let Some((_, c)) = &h.shadow_px else { return };
    let Some((dc, bmp, old, bits, w, hh)) = make_surface(c.w, c.h) else { return };
    std::ptr::copy_nonoverlapping(c.px.as_ptr(), bits, (w * hh * 4) as usize);
    let m = (MARGIN * scale).round() as i32;
    let mut r = RECT::default();
    let _ = GetWindowRect(h.hwnd, &mut r);
    let (x, y) = pos.unwrap_or((r.left, r.top));
    let dst = POINT { x: x - m, y: y - m };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
    let size = SIZE { cx: w, cy: hh };
    let src = POINT { x: 0, y: 0 };
    let _ = UpdateLayeredWindow(h.shadow, None, Some(&dst), Some(&size), dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
    SelectObject(dc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(dc);
}

fn dip(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

unsafe extern "system" fn proc_shadow(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn proc_main(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER | WM_WAKE => {
            frame();
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            let caption = with(|h| h.app.is_caption(pt.x as f32 / h.scale, pt.y as f32 / h.scale)).unwrap_or(false);
            LRESULT(if caption { HTCAPTION } else { HTCLIENT } as isize)
        }
        WM_SETCURSOR => {
            let hand = with(|h| h.app.hovering_button()).unwrap_or(false);
            let cursor = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default();
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                SetCursor(cursor);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            with(|h| {
                if !h.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut t);
                    h.tracking = true;
                }
                let p = dip(lparam, h.scale);
                h.app.mouse_move(Some(p));
            });
            frame();
            LRESULT(0)
        }
        MOUSE_LEAVE | WM_NCMOUSEMOVE => {
            with(|h| {
                h.tracking = false;
                h.app.mouse_move(None);
            });
            frame();
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            with(|h| {
                let (x, y) = dip(lparam, h.scale);
                h.app.mouse_down(x, y);
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            with(|h| {
                let (x, y) = dip(lparam, h.scale);
                let a = h.app.mouse_up(x, y);
                h.handle(a);
            });
            frame();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            with(|h| {
                let a = match vk {
                    VK_RETURN => h.app.key_enter(),
                    VK_ESCAPE => h.app.key_escape(),
                    _ => Action::None,
                };
                h.handle(a);
            });
            frame();
            LRESULT(0)
        }
        WM_CLOSE => {
            with(|h| {
                let a = h.app.key_escape();
                h.handle(a);
            });
            frame();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as f32;
            let r = *(lparam.0 as *const RECT);
            with(|h| {
                h.scale = dpi / 96.0;
                let (ww, wh) = ((W * h.scale).round() as i32, (H * h.scale).round() as i32);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
                h.place_shadow();
            });
            frame();
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            with(|h| {
                if h.shown && !h.app.is_closing() {
                    h.place_shadow();
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn copy_text(hwnd: HWND, text: &str) {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(mem);
                let _ = SetClipboardData(13, HANDLE(mem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

fn pick_folder(hwnd: HWND, current: &std::path::Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dialog.SetTitle(w!("Choose where to install Spechy"));
        let mut start = current.to_path_buf();
        while !start.exists() {
            match start.parent() {
                Some(p) => start = p.to_path_buf(),
                None => break,
            }
        }
        if let Some(parent) = start.parent().filter(|_| start == current) {
            start = parent.to_path_buf();
        }
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(hwnd).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}
