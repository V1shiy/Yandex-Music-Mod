#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[macro_use]
mod debug;
mod asar;
mod config;
mod crypto;
mod ipc;
mod json;
mod single_instance;
mod tray;
mod webview2;
mod win32;

use core::ffi::c_void;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::asar::{locate_asar, AsarArchive};
use crate::config::{AppConfig, WindowBounds, APP_BRANCH, APP_VERSION};
use crate::ipc::{
    classify_navigation_url, decode_base64_payload, extract_host, is_api_music_net, is_auth_host,
    is_blocked_telemetry_url, sanitize_url_for_log, should_open_external_url, telemetry_filter_patterns,
    transform_deeplink, IpcMessage, NavigationAction, LOCAL_ORIGIN,
};
use crate::json::{json_string_literal, JsonValue};
use crate::tray::{add_tray_icon, remove_tray_icon, show_tray_menu, TrayAction};
use crate::webview2::{
    com_add_ref, com_release, controller_close, controller_get_webview,
    controller_notify_position_changed, controller_put_bounds, controller_put_visible,
    controller_set_bg_color, create_environment, env_create_controller, env_create_response,
    load_create_env_fn, resource_args_get_uri, resource_args_put_response,
    resource_args_strip_headers, webview_add_init_script, webview_add_resource_filter,
    webview_configure_settings, webview_execute_script, webview_fetch_yandex_cookie,
    webview_navigate, webview_on_navigation_starting, webview_on_new_window_requested,
    webview_on_resource_requested, webview_on_web_message, webview_open_devtools, S_OK,
};
use crate::win32::{
    open_external_url, save_file_dialog, to_wide, AttachConsole, CoInitializeEx, CoUninitialize,
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, GetClientRect, GetDpiForWindow,
    GetMessageW, GetModuleHandleW, GetMonitorInfoW, GetWindowLongPtrW, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, LoadCursorW, LoadImageW, MonitorFromWindow, PostMessageW,
    PostQuitMessage, RegisterClassExW, ReleaseCapture, SendMessageW, SetForegroundWindow,
    SetThreadExecutionState, SetWindowLongPtrW, ShowWindow, TranslateMessage, UpdateWindow,
    ATTACH_PARENT_PROCESS, COINIT_APARTMENTTHREADED, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, GWLP_USERDATA, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
    HTCAPTION, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND, IDC_ARROW, IMAGE_ICON, LPARAM,
    LRESULT, LR_DEFAULTSIZE, MARGINS, MINMAXINFO, MONITORINFO, MONITOR_DEFAULTTONEAREST, MSG, RECT,
    SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED, SW_SHOWNORMAL, WM_ACTIVATE,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_GETMINMAXINFO, WM_LBUTTONUP, WM_MOVE,
    WM_NCCALCSIZE, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WNDCLASSEXW, WPARAM, WS_CLIPCHILDREN,
    WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

const PRELOAD_TEMPLATE: &str = include_str!("preload.js");
const REFRESH_AFTER_BLUR: Duration = Duration::from_secs(10 * 60);
const BROWSER_ARGS: &str = "--disable-web-security --autoplay-policy=no-user-gesture-required --enable-features=HardwareMediaKeyHandling,MediaSessionService --disable-background-timer-throttling --disable-renderer-backgrounding";

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_PIPE: u32 = WM_APP + 2;
const WM_APP_NAVIGATE: u32 = WM_APP + 3;
const WM_APP_RESOLVE_INVOKE: u32 = WM_APP + 4;

struct CliArgs {
    asar_path: Option<PathBuf>,
    self_test: bool,
    debug: bool,
    deeplink: Option<String>,
}

struct AppState {
    hwnd: HWND,
    cfg: AppConfig,
    _archive: Arc<AsarArchive>,
    controller: *mut c_void,
    webview: *mut c_void,
    env: *mut c_void,
    is_playing: bool,
    can_move_backward: bool,
    can_move_forward: bool,
    is_hidden: bool,
    will_quit: bool,
    pending_deeplink: Option<String>,
    last_blurred: Option<Instant>,
    pipe_queue: Arc<Mutex<VecDeque<String>>>,
    nav_queue: Arc<Mutex<VecDeque<String>>>,
    invoke_queue: Arc<Mutex<VecDeque<(u64, Option<String>)>>>,
}

fn parse_cli_args() -> CliArgs {
    let mut args = std::env::args().skip(1);
    let mut asar_path = None;
    let mut self_test = false;
    let mut debug = false;
    let mut deeplink = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--self-test" => self_test = true,
            "--debug" => debug = true,
            "--asar" => {
                if let Some(p) = args.next() {
                    asar_path = Some(PathBuf::from(p));
                }
            }
            "--help" | "-h" => {
                unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
                println!("yandex-music-rs {APP_VERSION}");
                println!("Usage: yandex-music-rs [--asar <path>] [--self-test] [--debug] [yandexmusic://...]");
                println!("  --debug   write ipc/navigation/cookie diagnostics to %LOCALAPPDATA%\\YandexMusicRs\\debug.log");
                std::process::exit(0);
            }
            "--version" | "-V" => {
                unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
                println!("yandex-music-rs {APP_VERSION}");
                std::process::exit(0);
            }
            other if other.starts_with("yandexmusic://") => {
                deeplink = Some(other.to_string());
            }
            _ => {}
        }
    }

    CliArgs {
        asar_path,
        self_test,
        debug,
        deeplink,
    }
}

fn run_self_test(asar_override: Option<&std::path::Path>) -> Result<(), String> {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };

    let asar_path = locate_asar(asar_override)?;
    let archive = AsarArchive::open(&asar_path)?;
    let count = archive.entry_count();
    println!("ASAR path: {}", asar_path.display());
    println!("ASAR entries: {count}");
    if count <= 2000 {
        return Err(format!("Expected >2000 entries in app.asar, got {count}"));
    }

    let home = archive.resolve_http_request("/");
    if home.status != 200 {
        return Err(format!("Expected 200 for /, got {}", home.status));
    }
    let home_str = std::str::from_utf8(&home.body).unwrap_or("");
    if !home_str.to_ascii_lowercase().contains("<!doctype html>") {
        return Err("app/index.html did not contain <!doctype html>".to_string());
    }

    let col = archive.resolve_http_request("/collection");
    if col.status != 200 || !col.mime.starts_with("text/html") {
        return Err("Failed /collection route".to_string());
    }

    let oauth = archive.resolve_http_request("/oauth");
    if oauth.status != 200 || !oauth.mime.starts_with("text/html") {
        return Err("Failed /oauth route".to_string());
    }
    let oauth_body = String::from_utf8_lossy(&oauth.body);
    if !oauth_body.contains(LOCAL_ORIGIN) || oauth_body.contains(crate::ipc::ELECTRON_ORIGIN) {
        return Err("Served HTML/RSC documents must carry the local https origin instead of music-application://desktop".to_string());
    }

    let unlocker = archive.resolve_http_request("/yandexMusicMod/renderer.js");
    let unlocker_src = std::str::from_utf8(&unlocker.body).unwrap_or("");
    if unlocker.status != 200
        || !unlocker.mime.starts_with("application/javascript")
        || !unlocker_src.contains("PlusUnlocker")
        || !unlocker_src.contains("hasPlus = true")
        || unlocker_src.contains(crate::asar::HMAC_SECRET_PLACEHOLDER)
    {
        return Err(format!(
            "Expected embedded PlusUnlocker script for /yandexMusicMod/renderer.js, got {} bytes",
            unlocker.body.len()
        ));
    }

    let missing = archive.resolve_http_request("/nonexistent.js");
    if missing.status != 404 {
        return Err("Expected 404 for /nonexistent.js".to_string());
    }

    let _loader = load_create_env_fn()?;
    println!("WebView2Loader.dll loaded and CreateCoreWebView2EnvironmentWithOptions resolved.");

    let cfg = AppConfig::new_generated();
    if cfg.device_id.len() != 64 {
        return Err("Invalid device_id length".to_string());
    }

    let out_oauth = classify_navigation_url(
        "https://oauth.yandex.ru/authorize?redirect_uri=https%3A%2F%2Fmusic-application.localhost%2Foauth",
    );
    if !matches!(out_oauth, NavigationAction::Redirect(ref s) if s.contains("music-application%3A%2F%2Fdesktop%2Foauth"))
    {
        return Err(format!("Outgoing OAuth rewrite failed: {out_oauth:?}"));
    }

    let in_oauth =
        classify_navigation_url("music-application://desktop/oauth?lang=ru#access_token=test");
    if in_oauth
        != NavigationAction::Redirect(
            "https://music-application.localhost/oauth?lang=ru#access_token=test".to_string(),
        )
    {
        return Err(format!("Incoming OAuth rewrite failed: {in_oauth:?}"));
    }

    println!("SELF_TEST_OK");
    Ok(())
}

fn build_preload_script(cfg: &AppConfig) -> String {
    let mut map = BTreeMap::new();
    map.insert("version".into(), JsonValue::Str(APP_VERSION.into()));
    map.insert("branch".into(), JsonValue::Str(APP_BRANCH.into()));
    map.insert("platform".into(), JsonValue::Str("win32".into()));
    map.insert("deviceInfo".into(), cfg.device_info_json());
    map.insert(
        "deviceHostname".into(),
        JsonValue::Str(AppConfig::device_hostname()),
    );
    let json = JsonValue::Object(map).to_json_string();
    PRELOAD_TEMPLATE.replace("__YM_CONFIG_JSON__", &json)
}

fn set_power_save_blocker(active: bool) {
    let flags = if active {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    unsafe {
        SetThreadExecutionState(flags);
    }
}

fn configure_dwm(hwnd: HWND) {
    let dark: i32 = 1;
    let corner_round: u32 = 2; // DWMWCP_ROUND
    let margins = MARGINS {
        cxLeftWidth: 1,
        cxRightWidth: 1,
        cyTopHeight: 1,
        cyBottomHeight: 1,
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            20, // DWMWA_USE_IMMERSIVE_DARK_MODE
            (&dark as *const i32).cast(),
            core::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            33, // DWMWA_WINDOW_CORNER_PREFERENCE
            (&corner_round as *const u32).cast(),
            core::mem::size_of::<u32>() as u32,
        );
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

fn emit_desktop_event(wv: *mut c_void, name: &str, args: &[JsonValue]) {
    if wv.is_null() {
        return;
    }
    let mut js_args = Vec::with_capacity(args.len() + 1);
    js_args.push(json_string_literal(name));
    for a in args {
        js_args.push(a.to_json_string());
    }
    let script = format!(
        "window.__ymEmitDesktopEvent && window.__ymEmitDesktopEvent({});",
        js_args.join(", ")
    );
    unsafe { webview_execute_script(wv, &script) };
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn show_or_hide(state: &mut AppState, show: bool) {
    unsafe {
        if show {
            state.is_hidden = false;
            if IsIconic(state.hwnd) != 0 {
                ShowWindow(state.hwnd, SW_RESTORE);
            } else {
                ShowWindow(state.hwnd, SW_SHOW);
            }
            SetForegroundWindow(state.hwnd);
        } else {
            state.is_hidden = true;
            state.last_blurred = Some(Instant::now());
            ShowWindow(state.hwnd, SW_HIDE);
        }
    }
}

fn save_bounds(state: &mut AppState) {
    unsafe {
        if IsWindowVisible(state.hwnd) == 0 || IsIconic(state.hwnd) != 0 {
            return;
        }
        let maximized = IsZoomed(state.hwnd) != 0;
        if maximized {
            if let Some(b) = state.cfg.window_bounds.as_mut() {
                b.maximized = true;
            }
        } else {
            let mut rc = RECT::default();
            if GetWindowRect(state.hwnd, &mut rc) != 0 {
                let w = rc.right - rc.left;
                let h = rc.bottom - rc.top;
                if w >= 360 && h >= 550 {
                    state.cfg.window_bounds = Some(WindowBounds {
                        x: rc.left,
                        y: rc.top,
                        width: w,
                        height: h,
                        maximized: false,
                    });
                }
            }
        }
    }
    let _ = state.cfg.save();
}

fn handle_ipc_message(state: &mut AppState, raw: &str) {
    let Some(msg) = IpcMessage::parse(raw) else {
        dlog!("ipc: unparsable message ({} bytes)", raw.len());
        return;
    };
    match &msg {
        IpcMessage::Send { name, args } => dlog!("ipc send name={} args={}", name, args.len()),
        IpcMessage::Invoke { id, name } => dlog!("ipc invoke id={} name={}", id, name),
        IpcMessage::WindowDrag => dlog!("ipc window_drag"),
        IpcMessage::WindowResize { dir } => dlog!("ipc window_resize dir={}", dir),
        IpcMessage::ToggleDevtools => dlog!("ipc toggle_devtools"),
    }
    match msg {
        IpcMessage::WindowDrag => unsafe {
            ReleaseCapture();
            SendMessageW(state.hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        },
        IpcMessage::WindowResize { dir } => {
            let ht = match dir.as_str() {
                "North" => Some(HTTOP),
                "South" => Some(HTBOTTOM),
                "East" => Some(HTRIGHT),
                "West" => Some(HTLEFT),
                "NorthEast" => Some(HTTOPRIGHT),
                "NorthWest" => Some(HTTOPLEFT),
                "SouthEast" => Some(HTBOTTOMRIGHT),
                "SouthWest" => Some(HTBOTTOMLEFT),
                _ => None,
            };
            if let Some(hit) = ht {
                unsafe {
                    ReleaseCapture();
                    SendMessageW(state.hwnd, WM_NCLBUTTONDOWN, hit, 0);
                }
            }
        }
        IpcMessage::ToggleDevtools => {
            if !state.webview.is_null() {
                unsafe { webview_open_devtools(state.webview) }
            }
        }
        IpcMessage::Invoke { id, name } => {
            let queue = Arc::clone(&state.invoke_queue);
            let hwnd_raw = state.hwnd as usize;
            let cookie_name: Option<&'static str> = match name.as_str() {
                "GET_PASSPORT_LOGIN" => Some("yandex_login"),
                "GET_YANDEX_UID" => Some("yandexuid"),
                _ => None,
            };
            match cookie_name {
                Some(cookie) => {
                    if state.webview.is_null() {
                        dlog!("ipc invoke id={id} name={name} result=null (webview missing)");
                        if let Ok(mut q) = queue.lock() {
                            q.push_back((id, None));
                        }
                        unsafe { PostMessageW(hwnd_raw as HWND, WM_APP_RESOLVE_INVOKE, 0, 0) };
                    } else {
                        unsafe {
                            webview_fetch_yandex_cookie(state.webview, cookie, move |val| {
                                dlog!(
                                    "ipc invoke id={id} name={name} result={}",
                                    if val.is_some() { "found" } else { "null" }
                                );
                                if let Ok(mut q) = queue.lock() {
                                    q.push_back((id, val));
                                }
                                PostMessageW(hwnd_raw as HWND, WM_APP_RESOLVE_INVOKE, 0, 0);
                            });
                        }
                    }
                }
                None => {
                    dlog!("ipc invoke id={id} name={name} result=null (unknown invoke)");
                    if let Ok(mut q) = queue.lock() {
                        q.push_back((id, None));
                    }
                    unsafe { PostMessageW(hwnd_raw as HWND, WM_APP_RESOLVE_INVOKE, 0, 0) };
                }
            }
        }
        IpcMessage::Send { name, args } => match name.as_str() {
            "WINDOW_MINIMIZE" => unsafe {
                ShowWindow(state.hwnd, SW_MINIMIZE);
            },
            "WINDOW_MAXIMIZE" => unsafe {
                if IsZoomed(state.hwnd) != 0 {
                    ShowWindow(state.hwnd, SW_RESTORE);
                } else {
                    ShowWindow(state.hwnd, SW_SHOWMAXIMIZED);
                }
            },
            "WINDOW_CLOSE" => {
                if state.cfg.close_to_tray || state.is_playing {
                    show_or_hide(state, false);
                } else {
                    state.will_quit = true;
                    save_bounds(state);
                    set_power_save_blocker(false);
                    unsafe { DestroyWindow(state.hwnd) };
                }
            }
            "APPLICATION_READY" => {
                if let Some(link) = state.pending_deeplink.take() {
                    if let Some(pathname) = transform_deeplink(&link) {
                        emit_desktop_event(
                            state.webview,
                            "OPEN_DEEPLINK",
                            &[JsonValue::Str(pathname)],
                        );
                    }
                }
                if !state.cfg.has_recently_launched {
                    state.cfg.has_recently_launched = true;
                    let _ = state.cfg.save();
                    emit_desktop_event(state.webview, "FIRST_LAUNCH", &[]);
                }
                emit_desktop_event(
                    state.webview,
                    "PROBABILITY_BUCKET",
                    &[JsonValue::Str("default".into())],
                );
            }
            "APPLICATION_THEME" => {
                if !state.controller.is_null() {
                    if let Some(hex) = args.first().and_then(|v| v.as_str()) {
                        let (r, g, b) = if hex.eq_ignore_ascii_case("#FFFFFF") {
                            (255, 255, 255)
                        } else {
                            (0, 0, 0)
                        };
                        unsafe { controller_set_bg_color(state.controller, r, g, b) };
                    }
                }
            }
            "PLAYER_STATE" => {
                if let Some(obj) = args.first() {
                    if let Some(p) = obj.get("isPlaying").and_then(|v| v.as_bool()) {
                        state.is_playing = p;
                        set_power_save_blocker(p);
                    }
                    if let Some(b) = obj.get("canMoveBackward").and_then(|v| v.as_bool()) {
                        state.can_move_backward = b;
                    }
                    if let Some(f) = obj.get("canMoveForward").and_then(|v| v.as_bool()) {
                        state.can_move_forward = f;
                    }
                }
            }
            "TRACKS_AVAILABILITY_UPDATED" => {
                state.cfg.tracks_availability_updated_at = Some(unix_ms());
                let _ = state.cfg.save();
            }
            "REPOSITORY_META_UPDATED" => {
                state.cfg.repository_meta_updated_at = Some(unix_ms());
                let _ = state.cfg.save();
            }
            "SAVE_FILE_TO_LOCAL_DISK" => {
                if let (Some(default_name), Some(bytes)) = (
                    args.first().and_then(|v| v.as_str()),
                    args.get(1).and_then(decode_base64_payload),
                ) {
                    let name_owned = default_name.to_string();
                    std::thread::spawn(move || {
                        if let Some(dest) = save_file_dialog(&name_owned) {
                            let _ = std::fs::write(dest, bytes);
                        }
                    });
                }
            }
            _ => {}
        },
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;

    match msg {
        WM_NCCALCSIZE if wparam != 0 => {
            if IsZoomed(hwnd) != 0 {
                let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = core::mem::zeroed();
                mi.cbSize = core::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(mon, &mut mi) != 0 {
                    let rect = &mut *(lparam as *mut RECT);
                    *rect = mi.rcWork;
                }
            }
            return 0;
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            mmi.ptMinTrackSize.x = (360 * dpi) / 96;
            mmi.ptMinTrackSize.y = (550 * dpi) / 96;
            return 0;
        }
        WM_SIZE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if !state.controller.is_null() {
                    let mut rc = RECT::default();
                    GetClientRect(hwnd, &mut rc);
                    controller_put_bounds(state.controller, rc);
                }
                save_bounds(state);
            }
            return 0;
        }
        WM_MOVE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if !state.controller.is_null() {
                    controller_notify_position_changed(state.controller);
                }
                save_bounds(state);
            }
            return 0;
        }
        WM_ACTIVATE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let active = (wparam & 0xFFFF) != 0;
                if active {
                    if let Some(blurred) = state.last_blurred.take() {
                        if blurred.elapsed() >= REFRESH_AFTER_BLUR {
                            emit_desktop_event(state.webview, "REFRESH_APPLICATION_DATA", &[]);
                        }
                    }
                } else {
                    state.last_blurred = Some(Instant::now());
                }
            }
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                if !state.will_quit && (state.cfg.close_to_tray || state.is_playing) {
                    show_or_hide(state, false);
                    return 0;
                }
                save_bounds(state);
            }
            set_power_save_blocker(false);
            DestroyWindow(hwnd);
            return 0;
        }
        WM_APP_TRAY => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let mouse_msg = (lparam & 0xFFFF) as u32;
                if mouse_msg == WM_LBUTTONUP {
                    let next_visible = state.is_hidden || IsWindowVisible(hwnd) == 0;
                    show_or_hide(state, next_visible);
                } else if mouse_msg == WM_RBUTTONUP || mouse_msg == WM_CONTEXTMENU {
                    if let Some(action) = show_tray_menu(
                        hwnd,
                        state.is_hidden || IsWindowVisible(hwnd) == 0,
                        state.cfg.close_to_tray,
                        state.is_playing,
                        state.can_move_backward,
                        state.can_move_forward,
                    ) {
                        match action {
                            TrayAction::ToggleWindow => {
                                let next_visible = state.is_hidden || IsWindowVisible(hwnd) == 0;
                                show_or_hide(state, next_visible);
                            }
                            TrayAction::ToggleCloseToTray => {
                                state.cfg.close_to_tray = !state.cfg.close_to_tray;
                                let _ = state.cfg.save();
                            }
                            TrayAction::PlayPause => {
                                let act = if state.is_playing { "PAUSE" } else { "PLAY" };
                                emit_desktop_event(
                                    state.webview,
                                    "PLAYER_ACTION",
                                    &[JsonValue::Str(act.into())],
                                );
                            }
                            TrayAction::PrevTrack => {
                                emit_desktop_event(
                                    state.webview,
                                    "PLAYER_ACTION",
                                    &[JsonValue::Str("MOVE_BACKWARD".into())],
                                );
                            }
                            TrayAction::NextTrack => {
                                emit_desktop_event(
                                    state.webview,
                                    "PLAYER_ACTION",
                                    &[JsonValue::Str("MOVE_FORWARD".into())],
                                );
                            }
                            TrayAction::OpenUrl(url) => open_external_url(url),
                            TrayAction::ToggleDevtools => {
                                if !state.webview.is_null() {
                                    webview_open_devtools(state.webview);
                                }
                            }
                            TrayAction::Quit => {
                                state.will_quit = true;
                                save_bounds(state);
                                set_power_save_blocker(false);
                                DestroyWindow(hwnd);
                            }
                        }
                    }
                }
            }
            return 0;
        }
        WM_APP_PIPE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let items: Vec<String> = state
                    .pipe_queue
                    .lock()
                    .map(|mut q| q.drain(..).collect())
                    .unwrap_or_default();
                for item in items {
                    show_or_hide(state, true);
                    if let Some(link) = item.strip_prefix("DEEPLINK:") {
                        if let Some(pathname) = transform_deeplink(link) {
                            emit_desktop_event(
                                state.webview,
                                "OPEN_DEEPLINK",
                                &[JsonValue::Str(pathname)],
                            );
                        }
                    }
                }
            }
            return 0;
        }
        WM_APP_NAVIGATE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let urls: Vec<String> = state
                    .nav_queue
                    .lock()
                    .map(|mut q| q.drain(..).collect())
                    .unwrap_or_default();
                for u in urls {
                    if !state.webview.is_null() {
                        webview_navigate(state.webview, &u);
                    }
                }
            }
            return 0;
        }
        WM_APP_RESOLVE_INVOKE => {
            if !state_ptr.is_null() {
                let state = &mut *state_ptr;
                let items: Vec<(u64, Option<String>)> = state
                    .invoke_queue
                    .lock()
                    .map(|mut q| q.drain(..).collect())
                    .unwrap_or_default();
                for (id, val) in items {
                    if !state.webview.is_null() {
                        let json_val = match val {
                            Some(s) => json_string_literal(&s),
                            None => "null".to_string(),
                        };
                        let js = format!(
                            "window.__ymResolveInvoke && window.__ymResolveInvoke({id}, {json_val});"
                        );
                        webview_execute_script(state.webview, &js);
                    }
                }
            }
            return 0;
        }
        WM_DESTROY => {
            remove_tray_icon(hwnd);
            if !state_ptr.is_null() {
                let state = Box::from_raw(state_ptr);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !state.controller.is_null() {
                    controller_close(state.controller);
                    com_release(state.controller);
                }
                if !state.webview.is_null() {
                    com_release(state.webview);
                }
                if !state.env.is_null() {
                    com_release(state.env);
                }
            }
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn run_gui(cli: CliArgs) -> Result<(), String> {
    let _guard = match single_instance::acquire_or_notify(cli.deeplink.as_deref()) {
        Some(g) => g,
        None => return Ok(()),
    };

    let asar_path = locate_asar(cli.asar_path.as_deref())?;
    let archive = Arc::new(AsarArchive::open(&asar_path)?);
    let cfg = AppConfig::load_or_create();
    let preload_script = build_preload_script(&cfg);

    if cli.debug {
        if let Some(path) = debug::init() {
            dlog!(
                "=== yandex-music-rs {} debug session; asar={} ===",
                APP_VERSION,
                asar_path.display()
            );
            dlog!("debug log file: {}", path.display());
        }
    }

    unsafe {
        CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
    }

    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    let class_name = to_wide("YandexMusicRsWindowClass");
    let title = to_wide("Яндекс Музыка");

    let hicon = unsafe { LoadImageW(hinstance, 1 as *const u16, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE) };
    let hicon_sm = unsafe { LoadImageW(hinstance, 1 as *const u16, IMAGE_ICON, 16, 16, 0) };

    let wc = WNDCLASSEXW {
        cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: hicon,
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: hicon_sm,
    };

    unsafe { RegisterClassExW(&wc) };

    let (x, y, w, h, start_max) = match &cfg.window_bounds {
        Some(b) => (b.x, b.y, b.width.max(360), b.height.max(550), b.maximized),
        None => (CW_USEDEFAULT, CW_USEDEFAULT, 1280, 800, false),
    };

    let style = WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            x,
            y,
            w,
            h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW failed".to_string());
    }

    configure_dwm(hwnd);

    let pipe_queue = Arc::new(Mutex::new(VecDeque::new()));
    let nav_queue = Arc::new(Mutex::new(VecDeque::new()));
    let invoke_queue = Arc::new(Mutex::new(VecDeque::new()));

    let state = Box::new(AppState {
        hwnd,
        cfg,
        _archive: Arc::clone(&archive),
        controller: ptr::null_mut(),
        webview: ptr::null_mut(),
        env: ptr::null_mut(),
        is_playing: false,
        can_move_backward: false,
        can_move_forward: false,
        is_hidden: false,
        will_quit: false,
        pending_deeplink: cli.deeplink,
        last_blurred: None,
        pipe_queue: Arc::clone(&pipe_queue),
        nav_queue: Arc::clone(&nav_queue),
        invoke_queue: Arc::clone(&invoke_queue),
    });
    let state_raw = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_raw as isize);
    }

    add_tray_icon(hwnd, if !hicon_sm.is_null() { hicon_sm } else { hicon }, WM_APP_TRAY);
    single_instance::spawn_listener(hwnd as usize, WM_APP_PIPE, pipe_queue);

    unsafe {
        ShowWindow(hwnd, if start_max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        UpdateWindow(hwnd);
    }

    let user_data_dir = AppConfig::webview_data_dir();
    let _ = std::fs::create_dir_all(&user_data_dir);

    let hwnd_raw = hwnd as usize;
    let state_addr = state_raw as usize;
    let archive_cb = Arc::clone(&archive);
    let nav_queue_cb = Arc::clone(&nav_queue);

    create_environment(&user_data_dir, BROWSER_ARGS, move |hr, env| {
        dlog!("env callback hr=0x{:08x} env_null={}", hr as u32, env.is_null());
        if hr != S_OK || env.is_null() {
            return hr;
        }
        unsafe {
            com_add_ref(env);
            let st = &mut *(state_addr as *mut AppState);
            st.env = env;

            let preload = preload_script.clone();
            let archive_inner = Arc::clone(&archive_cb);
            let nav_q1 = Arc::clone(&nav_queue_cb);
            let nav_q2 = Arc::clone(&nav_queue_cb);
            let env_raw = env as usize;

            let _ = env_create_controller(env, hwnd_raw as HWND, move |hr2, ctrl| {
                dlog!("controller callback hr=0x{:08x} ctrl_null={}", hr2 as u32, ctrl.is_null());
                if hr2 != S_OK || ctrl.is_null() {
                    return hr2;
                }
                com_add_ref(ctrl);
                let st2 = &mut *(state_addr as *mut AppState);
                st2.controller = ctrl;

                let mut rc = RECT::default();
                GetClientRect(hwnd_raw as HWND, &mut rc);
                controller_put_bounds(ctrl, rc);
                controller_put_visible(ctrl, true);
                controller_set_bg_color(ctrl, 0, 0, 0);

                if let Some(wv) = controller_get_webview(ctrl) {
                    st2.webview = wv;
                    webview_configure_settings(wv);
                    webview_add_init_script(wv, &preload);

                    webview_add_resource_filter(wv, &format!("{LOCAL_ORIGIN}*"));
                    for pattern in telemetry_filter_patterns() {
                        webview_add_resource_filter(wv, &pattern);
                    }
                    webview_add_resource_filter(wv, "https://api.music.yandex.net/*");
                    let arch_req = Arc::clone(&archive_inner);
                    webview_on_resource_requested(wv, move |_sender, args| {
                        if let Some(uri) = resource_args_get_uri(args) {
                            if is_blocked_telemetry_url(&uri) {
                                dlog!(
                                    "resource blocked (204): {}",
                                    sanitize_url_for_log(&uri)
                                );
                                let headers = "Content-Length: 0\r\nAccess-Control-Allow-Origin: *";
                                if let Some(resp) = env_create_response(
                                    env_raw as *mut c_void,
                                    b"",
                                    204,
                                    "No Content",
                                    headers,
                                ) {
                                    resource_args_put_response(args, resp);
                                    com_release(resp);
                                }
                                return S_OK;
                            }
                            if is_api_music_net(&uri) {
                                let removed = resource_args_strip_headers(
                                    args,
                                    &["x-yandex-music-device", "x-request-id"],
                                );
                                dlog!(
                                    "resource api headers removed={} uri={}",
                                    removed,
                                    sanitize_url_for_log(&uri)
                                );
                                return S_OK;
                            }
                            if let Some(rest) = uri.strip_prefix(LOCAL_ORIGIN) {
                                let asset = arch_req.resolve_http_request(rest);
                                if asset.status != 200 {
                                    dlog!(
                                        "resource local {} -> {}",
                                        asset.status,
                                        sanitize_url_for_log(&uri)
                                    );
                                }
                                let reason = match asset.status {
                                    200 => "OK",
                                    403 => "Forbidden",
                                    404 => "Not Found",
                                    _ => "Error",
                                };
                                let headers = format!(
                                    "Content-Type: {}\r\nAccess-Control-Allow-Origin: *",
                                    asset.mime
                                );
                                if let Some(resp) = env_create_response(
                                    env_raw as *mut c_void,
                                    &asset.body,
                                    asset.status as i32,
                                    reason,
                                    &headers,
                                ) {
                                    resource_args_put_response(args, resp);
                                    com_release(resp);
                                }
                            }
                        }
                        S_OK
                    });

                    let nav_q1_inner = Arc::clone(&nav_q1);
                    let mut auth_flow = false;
                    webview_on_navigation_starting(
                        wv,
                        move |url, is_redirected, is_user_initiated| {
                            dlog!(
                                "nav start url={} redirected={} user={}",
                                sanitize_url_for_log(url),
                                is_redirected,
                                is_user_initiated
                            );
                            match classify_navigation_url(url) {
                                NavigationAction::Allow => {
                                    if let Some(host) = extract_host(url) {
                                        if is_auth_host(&host) {
                                            auth_flow = true;
                                        }
                                    }
                                    if let Some(rest) = url.strip_prefix(LOCAL_ORIGIN) {
                                        let path = rest.split(['?', '#']).next().unwrap_or("");
                                        if !path.starts_with("/oauth") {
                                            auth_flow = false;
                                        }
                                    }
                                    dlog!("nav decision=Allow auth_flow={auth_flow}");
                                    true
                                }
                                NavigationAction::Redirect(target) => {
                                    dlog!(
                                        "nav decision=Redirect target={}",
                                        sanitize_url_for_log(&target)
                                    );
                                    if let Ok(mut q) = nav_q1_inner.lock() {
                                        q.push_back(target);
                                    }
                                    PostMessageW(hwnd_raw as HWND, WM_APP_NAVIGATE, 0, 0);
                                    false
                                }
                                NavigationAction::Deny => {
                                    if is_redirected {
                                        // Server redirects are never canceled: the whitelist only
                                        // classifies page-initiated navigations, matching Electron's
                                        // will-navigate semantics.
                                        dlog!("nav decision=Allow (server redirect, not canceled)");
                                        true
                                    } else if auth_flow {
                                        // Login may pass through third-party IdP hosts (VK, Mail.ru,
                                        // Google); keep those inside the window so the callback
                                        // returns to this session instead of a browser.
                                        dlog!("nav decision=Allow (login flow in progress)");
                                        true
                                    } else {
                                        dlog!("nav decision=Deny (opening externally)");
                                        if should_open_external_url(url) {
                                            open_external_url(url);
                                        }
                                        false
                                    }
                                }
                            }
                        },
                    );

                    let nav_q2_inner = Arc::clone(&nav_q2);
                    webview_on_new_window_requested(wv, move |url| {
                        dlog!("new-window url={}", sanitize_url_for_log(&url));
                        if let NavigationAction::Redirect(target) = classify_navigation_url(&url) {
                            if let Ok(mut q) = nav_q2_inner.lock() {
                                q.push_back(target);
                            }
                            PostMessageW(hwnd_raw as HWND, WM_APP_NAVIGATE, 0, 0);
                        } else if should_open_external_url(&url) {
                            open_external_url(&url);
                        }
                    });

                    webview_on_web_message(wv, move |msg| {
                        let st_msg = &mut *(state_addr as *mut AppState);
                        handle_ipc_message(st_msg, &msg);
                    });

                    webview_navigate(wv, &format!("{LOCAL_ORIGIN}/"));
                }
                S_OK
            });
        }
        S_OK
    })?;

    let mut msg: MSG = unsafe { core::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        CoUninitialize();
    }

    Ok(())
}

fn main() {
    let cli = parse_cli_args();
    if cli.self_test {
        if let Err(err) = run_self_test(cli.asar_path.as_deref()) {
            eprintln!("SELF_TEST_FAILED: {err}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(err) = run_gui(cli) {
        dlog!("fatal error: {err}");
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        eprintln!("yandex-music-rs fatal error: {err}");
        std::process::exit(1);
    }
}
