#![allow(non_snake_case, non_camel_case_types, dead_code)]

use core::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::win32::{
    take_co_pwstr, to_wide, CoTaskMemAlloc, GetProcAddress, LoadLibraryW, SHCreateMemStream, BOOL,
    GUID, HRESULT, HWND, PCWSTR, PWSTR, RECT,
};

pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as HRESULT;
pub const E_INVALIDARG: HRESULT = 0x8007_0057u32 as HRESULT;

const IID_IUNKNOWN: GUID = GUID::new(0x00000000, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
const IID_ENV_COMPLETED: GUID = GUID::new(0x4e8a3389, 0xc9d8, 0x4bd2, [0xb6, 0xb5, 0x12, 0x4f, 0xee, 0x6c, 0xc1, 0x4d]);
const IID_CTRL_COMPLETED: GUID = GUID::new(0x6c4819f3, 0xc9b7, 0x4260, [0x81, 0x27, 0xc9, 0xf5, 0xbd, 0xe7, 0xf6, 0x8c]);
const IID_CONTROLLER2: GUID = GUID::new(0xc979903e, 0xd4ca, 0x4228, [0x92, 0xeb, 0x47, 0xee, 0x3f, 0xa9, 0x6e, 0xab]);
const IID_WEBVIEW2_2: GUID = GUID::new(0x9e8f0cf8, 0xe670, 0x4b5e, [0xb2, 0xbc, 0x73, 0xe0, 0x61, 0xe3, 0x18, 0x4c]);
const IID_GET_COOKIES_COMPLETED: GUID = GUID::new(0x5a4f5069, 0x5c15, 0x47c3, [0x86, 0x46, 0xf4, 0xde, 0x1c, 0x11, 0x66, 0x70]);
const IID_WEB_RESOURCE_REQUESTED: GUID = GUID::new(0xab00b74c, 0x15f1, 0x4646, [0x80, 0xe8, 0xe7, 0x63, 0x41, 0xd2, 0x5d, 0x71]);
const IID_NAVIGATION_STARTING: GUID = GUID::new(0x9adbe429, 0xf36d, 0x432b, [0x9d, 0xdc, 0xf8, 0x88, 0x1f, 0xbd, 0x76, 0xe3]);
const IID_NEW_WINDOW_REQUESTED: GUID = GUID::new(0xd4c185fe, 0xc81c, 0x4989, [0x97, 0xaf, 0x2d, 0x3f, 0xa7, 0xab, 0x56, 0x51]);
const IID_WEB_MESSAGE_RECEIVED: GUID = GUID::new(0x57213f19, 0x00e6, 0x49fa, [0x8e, 0x07, 0x89, 0x8e, 0xa0, 0x1e, 0xcb, 0xd2]);
const IID_ENV_OPTIONS: GUID = GUID::new(0x2fde08a8, 0x1e9a, 0x4766, [0x8c, 0x05, 0x95, 0xa9, 0xce, 0xb9, 0xd1, 0xc5]);

// Verified against WebView2.h (MIDL-generated, 1.0.3351.48):
//   ICoreWebView2_2 extends ICoreWebView2, so the inherited 61 slots come first and
//   get_CookieManager sits at index 66 (NOT at index 8 as a naive "own methods" layout assumes).
const WEBVIEW2_2_GET_COOKIE_MANAGER: usize = 66;
//   ICoreWebView2Controller2 extends ICoreWebView2Controller (26 slots): put_DefaultBackgroundColor = 27.
const CONTROLLER2_PUT_DEFAULT_BG_COLOR: usize = 27;
//   ICoreWebView2.args helpers: get_IsUserInitiated = 4, get_IsRedirected = 5.
const NAV_ARGS_GET_IS_USER_INITIATED: usize = 4;
const NAV_ARGS_GET_IS_REDIRECTED: usize = 5;
//   ICoreWebView2WebResourceRequest::get_Headers = 9; ICoreWebView2HttpRequestHeaders::RemoveHeader = 7.
const REQUEST_GET_HEADERS: usize = 9;
const HEADERS_REMOVE_HEADER: usize = 7;

pub const FALLBACK_LOADER_DLL: &str =
    r"C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\WebView2Loader.dll";

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CoreWebView2Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

type CreateEnvWithOptionsFn = unsafe extern "system" fn(
    browser_exe_folder: PCWSTR,
    user_data_folder: PCWSTR,
    environment_options: *mut c_void,
    handler: *mut c_void,
) -> HRESULT;

pub fn locate_loader_dll() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let local = dir.join("WebView2Loader.dll");
            if local.is_file() {
                return Ok(local);
            }
        }
    }
    let fallback = PathBuf::from(FALLBACK_LOADER_DLL);
    if fallback.is_file() {
        return Ok(fallback);
    }
    Err("WebView2Loader.dll not found next to executable or in Windows Kits".to_string())
}

pub fn load_create_env_fn() -> Result<CreateEnvWithOptionsFn, String> {
    let dll_path = locate_loader_dll()?;
    let wide = to_wide(&dll_path.to_string_lossy());
    let hmod = unsafe { LoadLibraryW(wide.as_ptr()) };
    if hmod.is_null() {
        return Err(format!("LoadLibraryW failed for {}", dll_path.display()));
    }
    let sym = unsafe { GetProcAddress(hmod, b"CreateCoreWebView2EnvironmentWithOptions\0".as_ptr()) };
    if sym.is_null() {
        return Err("CreateCoreWebView2EnvironmentWithOptions export not found".to_string());
    }
    Ok(unsafe { core::mem::transmute::<*const c_void, CreateEnvWithOptionsFn>(sym) })
}

#[inline]
unsafe fn vtable(obj: *mut c_void) -> *const *const c_void {
    *(obj as *const *const *const c_void)
}

pub unsafe fn com_add_ref(obj: *mut c_void) -> u32 {
    if obj.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vtable(obj).add(1));
    f(obj)
}

pub unsafe fn com_release(obj: *mut c_void) -> u32 {
    if obj.is_null() {
        return 0;
    }
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = core::mem::transmute(*vtable(obj).add(2));
    f(obj)
}

pub unsafe fn com_query_interface(obj: *mut c_void, iid: &GUID) -> Option<*mut c_void> {
    if obj.is_null() {
        return None;
    }
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(obj).add(0));
    let mut out = ptr::null_mut();
    if f(obj, iid, &mut out) == S_OK && !out.is_null() {
        Some(out)
    } else {
        None
    }
}

/// Generic COM callback object with `[0] QueryInterface, [1] AddRef, [2] Release, [3] Invoke(A, B)`.
#[repr(C)]
struct ComHandlerVtbl<A, B> {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void, A, B) -> HRESULT,
}

#[repr(C)]
struct ComHandlerObj<A, B, F: FnMut(A, B) -> HRESULT> {
    vtbl: *const ComHandlerVtbl<A, B>,
    ref_count: AtomicU32,
    iid: GUID,
    cb: F,
}

fn make_com_handler<A, B, F>(iid: GUID, cb: F) -> *mut c_void
where
    F: FnMut(A, B) -> HRESULT + 'static,
{
    unsafe extern "system" fn qi<A, B, F: FnMut(A, B) -> HRESULT>(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || ppv.is_null() {
            return E_NOINTERFACE;
        }
        let obj = &*(this as *const ComHandlerObj<A, B, F>);
        let req = *riid;
        if req == IID_IUNKNOWN || req == obj.iid {
            obj.ref_count.fetch_add(1, Ordering::Relaxed);
            *ppv = this;
            S_OK
        } else {
            *ppv = ptr::null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref<A, B, F: FnMut(A, B) -> HRESULT>(this: *mut c_void) -> u32 {
        let obj = &*(this as *const ComHandlerObj<A, B, F>);
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release<A, B, F: FnMut(A, B) -> HRESULT>(this: *mut c_void) -> u32 {
        let obj = &*(this as *const ComHandlerObj<A, B, F>);
        let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            drop(Box::from_raw(this as *mut ComHandlerObj<A, B, F>));
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn invoke<A, B, F: FnMut(A, B) -> HRESULT>(
        this: *mut c_void,
        a: A,
        b: B,
    ) -> HRESULT {
        let obj = &mut *(this as *mut ComHandlerObj<A, B, F>);
        (obj.cb)(a, b)
    }

    let vtbl = Box::leak(Box::new(ComHandlerVtbl::<A, B> {
        query_interface: qi::<A, B, F>,
        add_ref: add_ref::<A, B, F>,
        release: release::<A, B, F>,
        invoke: invoke::<A, B, F>,
    }));

    let obj = Box::new(ComHandlerObj {
        vtbl: vtbl as *const _,
        ref_count: AtomicU32::new(1),
        iid,
        cb,
    });
    Box::into_raw(obj).cast()
}

/// COM object implementing `ICoreWebView2EnvironmentOptions` directly, so that
/// `AdditionalBrowserArguments` reach the WebView2 runtime through the API
/// (`ICoreWebView2EnvironmentOptions::put_AdditionalBrowserArguments`) instead of
/// relying on the deprecated `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` environment variable.
#[repr(C)]
struct EnvOptionsVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_additional_browser_arguments: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT,
    put_additional_browser_arguments: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_language: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT,
    put_language: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_target_compatible_browser_version:
        unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT,
    put_target_compatible_browser_version:
        unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    get_allow_single_sign_on_using_os_primary_account:
        unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    put_allow_single_sign_on_using_os_primary_account:
        unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
}

#[repr(C)]
struct EnvOptionsObj {
    vtbl: *const EnvOptionsVtbl,
    ref_count: AtomicU32,
    args: String,
    language: String,
    target_version: String,
    allow_sso: bool,
}

unsafe fn read_pcwstr(ptr: PCWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(core::slice::from_raw_parts(ptr, len))
}

fn alloc_pwstr(s: &str) -> PWSTR {
    let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    let p = unsafe { CoTaskMemAlloc(bytes) } as *mut u16;
    if p.is_null() {
        return ptr::null_mut();
    }
    unsafe { core::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len()) };
    p
}

fn env_options_as_obj<'a>(this: *mut c_void) -> &'a mut EnvOptionsObj {
    unsafe { &mut *(this as *mut EnvOptionsObj) }
}

unsafe extern "system" fn env_options_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if riid.is_null() || ppv.is_null() {
        return E_INVALIDARG;
    }
    let req = *riid;
    if req == IID_IUNKNOWN || req == IID_ENV_OPTIONS {
        env_options_as_obj(this).ref_count.fetch_add(1, Ordering::Relaxed);
        *ppv = this;
        S_OK
    } else {
        *ppv = ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn env_options_add_ref(this: *mut c_void) -> u32 {
    env_options_as_obj(this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn env_options_release(this: *mut c_void) -> u32 {
    let obj = env_options_as_obj(this);
    let prev = obj.ref_count.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(Box::from_raw(this as *mut EnvOptionsObj));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn env_options_get_args(this: *mut c_void, out: *mut PWSTR) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    *out = alloc_pwstr(&env_options_as_obj(this).args);
    if (*out).is_null() {
        E_INVALIDARG
    } else {
        S_OK
    }
}

unsafe extern "system" fn env_options_put_args(this: *mut c_void, value: PCWSTR) -> HRESULT {
    env_options_as_obj(this).args = read_pcwstr(value);
    S_OK
}

unsafe extern "system" fn env_options_get_language(this: *mut c_void, out: *mut PWSTR) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    *out = alloc_pwstr(&env_options_as_obj(this).language);
    if (*out).is_null() {
        E_INVALIDARG
    } else {
        S_OK
    }
}

unsafe extern "system" fn env_options_put_language(this: *mut c_void, value: PCWSTR) -> HRESULT {
    env_options_as_obj(this).language = read_pcwstr(value);
    S_OK
}

unsafe extern "system" fn env_options_get_target_version(
    this: *mut c_void,
    out: *mut PWSTR,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // The runtime requires a parseable version here: empty and NULL were both observed to
    // make CreateCoreWebView2EnvironmentWithOptions fail with E_INVALIDARG. create_environment
    // always seeds this with the installed WebView2 Runtime version.
    let tv = &env_options_as_obj(this).target_version;
    if tv.is_empty() {
        *out = ptr::null_mut();
        return S_OK;
    }
    *out = alloc_pwstr(tv);
    if (*out).is_null() {
        E_INVALIDARG
    } else {
        S_OK
    }
}

unsafe extern "system" fn env_options_put_target_version(
    this: *mut c_void,
    value: PCWSTR,
) -> HRESULT {
    env_options_as_obj(this).target_version = read_pcwstr(value);
    S_OK
}

unsafe extern "system" fn env_options_get_allow_sso(this: *mut c_void, out: *mut BOOL) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    *out = if env_options_as_obj(this).allow_sso { 1 } else { 0 };
    S_OK
}

unsafe extern "system" fn env_options_put_allow_sso(this: *mut c_void, value: BOOL) -> HRESULT {
    env_options_as_obj(this).allow_sso = value != 0;
    S_OK
}

static ENV_OPTIONS_VTBL: EnvOptionsVtbl = EnvOptionsVtbl {
    query_interface: env_options_qi,
    add_ref: env_options_add_ref,
    release: env_options_release,
    get_additional_browser_arguments: env_options_get_args,
    put_additional_browser_arguments: env_options_put_args,
    get_language: env_options_get_language,
    put_language: env_options_put_language,
    get_target_compatible_browser_version: env_options_get_target_version,
    put_target_compatible_browser_version: env_options_put_target_version,
    get_allow_single_sign_on_using_os_primary_account: env_options_get_allow_sso,
    put_allow_single_sign_on_using_os_primary_account: env_options_put_allow_sso,
};

pub fn create_env_options(browser_args: &str, target_version: &str) -> *mut c_void {
    let obj = Box::new(EnvOptionsObj {
        vtbl: &ENV_OPTIONS_VTBL,
        ref_count: AtomicU32::new(1),
        args: browser_args.to_string(),
        language: String::new(),
        target_version: target_version.to_string(),
        allow_sso: false,
    });
    Box::into_raw(obj).cast()
}

/// Installed WebView2 Runtime version via `GetAvailableCoreWebView2BrowserVersionString`
/// exported by WebView2Loader.dll. Needed because `ICoreWebView2EnvironmentOptions::
/// get_TargetCompatibleBrowserVersion` must return a parseable version: an empty value makes
/// CreateCoreWebView2EnvironmentWithOptions fail with E_INVALIDARG.
pub fn available_runtime_version() -> Option<String> {
    let dll_path = locate_loader_dll().ok()?;
    let wide = to_wide(&dll_path.to_string_lossy());
    let hmod = unsafe { LoadLibraryW(wide.as_ptr()) };
    if hmod.is_null() {
        return None;
    }
    let sym = unsafe {
        GetProcAddress(
            hmod,
            b"GetAvailableCoreWebView2BrowserVersionString\0".as_ptr(),
        )
    };
    if sym.is_null() {
        return None;
    }
    let f: unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT =
        unsafe { core::mem::transmute(sym) };
    let mut pw: PWSTR = ptr::null_mut();
    let hr = unsafe { f(ptr::null(), &mut pw) };
    if hr == S_OK && !pw.is_null() {
        Some(unsafe { take_co_pwstr(pw) })
    } else {
        None
    }
}

pub fn create_environment<F>(user_data_dir: &Path, browser_args: &str, on_env: F) -> Result<(), String>
where
    F: FnMut(HRESULT, *mut c_void) -> HRESULT + 'static,
{
    let create_fn = load_create_env_fn()?;
    // Browser arguments go through ICoreWebView2EnvironmentOptions::AdditionalBrowserArguments
    // (passed to the runtime by the options object instead of the env var).
    let data_wide = to_wide(&user_data_dir.to_string_lossy());
    let target_version = available_runtime_version().unwrap_or_default();
    let handler = make_com_handler(IID_ENV_COMPLETED, on_env);
    dlog!("env: CreateCoreWebView2EnvironmentWithOptions(args={browser_args:?})");
    let hr = if target_version.is_empty() {
        dlog!("env: runtime version probe failed; falling back to WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS");
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", browser_args);
        unsafe { create_fn(ptr::null(), data_wide.as_ptr(), ptr::null_mut(), handler) }
    } else {
        dlog!("env: target compatible browser version = {target_version}");
        let options = create_env_options(browser_args, &target_version);
        let hr = unsafe { create_fn(ptr::null(), data_wide.as_ptr(), options, handler) };
        unsafe { com_release(options) };
        hr
    };
    unsafe { com_release(handler) };
    dlog!("env: create returned hr=0x{:08x}", hr as u32);
    if hr != S_OK {
        return Err(format!("CreateCoreWebView2EnvironmentWithOptions failed: 0x{:08x}", hr as u32));
    }
    Ok(())
}

pub unsafe fn env_create_controller<F>(env: *mut c_void, hwnd: HWND, on_ctrl: F) -> HRESULT
where
    F: FnMut(HRESULT, *mut c_void) -> HRESULT + 'static,
{
    let f: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(env).add(3));
    let handler = make_com_handler(IID_CTRL_COMPLETED, on_ctrl);
    let hr = f(env, hwnd, handler);
    com_release(handler);
    hr
}

pub unsafe fn env_create_response(
    env: *mut c_void,
    body: &[u8],
    status: i32,
    reason: &str,
    headers: &str,
) -> Option<*mut c_void> {
    let stream = SHCreateMemStream(body.as_ptr(), body.len() as u32);
    if stream.is_null() {
        return None;
    }
    let reason_w = to_wide(reason);
    let headers_w = to_wide(headers);
    let f: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        i32,
        PCWSTR,
        PCWSTR,
        *mut *mut c_void,
    ) -> HRESULT = core::mem::transmute(*vtable(env).add(4));
    let mut resp = ptr::null_mut();
    let hr = f(env, stream, status, reason_w.as_ptr(), headers_w.as_ptr(), &mut resp);
    com_release(stream);
    if hr == S_OK && !resp.is_null() {
        Some(resp)
    } else {
        None
    }
}

pub unsafe fn controller_put_visible(ctrl: *mut c_void, visible: bool) {
    let f: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT =
        core::mem::transmute(*vtable(ctrl).add(4));
    let _ = f(ctrl, if visible { 1 } else { 0 });
}

pub unsafe fn controller_put_bounds(ctrl: *mut c_void, bounds: RECT) {
    let f: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT =
        core::mem::transmute(*vtable(ctrl).add(6));
    let _ = f(ctrl, bounds);
}

pub unsafe fn controller_notify_position_changed(ctrl: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(ctrl).add(23));
    let _ = f(ctrl);
}

pub unsafe fn controller_close(ctrl: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(ctrl).add(24));
    let _ = f(ctrl);
}

pub unsafe fn controller_get_webview(ctrl: *mut c_void) -> Option<*mut c_void> {
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(ctrl).add(25));
    let mut wv = ptr::null_mut();
    if f(ctrl, &mut wv) == S_OK && !wv.is_null() {
        Some(wv)
    } else {
        None
    }
}

pub unsafe fn controller_set_bg_color(ctrl: *mut c_void, r: u8, g: u8, b: u8) {
    if let Some(ctrl2) = com_query_interface(ctrl, &IID_CONTROLLER2) {
        let f: unsafe extern "system" fn(*mut c_void, CoreWebView2Color) -> HRESULT =
            core::mem::transmute(*vtable(ctrl2).add(CONTROLLER2_PUT_DEFAULT_BG_COLOR));
        let _ = f(ctrl2, CoreWebView2Color { a: 255, r, g, b });
        com_release(ctrl2);
    }
}

pub unsafe fn webview_configure_settings(wv: *mut c_void) {
    let f_get: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(3));
    let mut settings = ptr::null_mut();
    if f_get(wv, &mut settings) == S_OK && !settings.is_null() {
        let set_bool = |slot: usize, val: BOOL| {
            let f: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT =
                core::mem::transmute(*vtable(settings).add(slot));
            let _ = f(settings, val);
        };
        set_bool(4, 1); // put_IsScriptEnabled
        set_bool(6, 1); // put_IsWebMessageEnabled
        set_bool(10, 0); // put_IsStatusBarEnabled
        set_bool(12, 1); // put_AreDevToolsEnabled
        com_release(settings);
    }
}

pub unsafe fn webview_navigate(wv: *mut c_void, url: &str) {
    let wide = to_wide(url);
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(5));
    let _ = f(wv, wide.as_ptr());
}

pub unsafe fn webview_add_init_script(wv: *mut c_void, js: &str) {
    let wide = to_wide(js);
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(27));
    let _ = f(wv, wide.as_ptr(), ptr::null_mut());
}

pub unsafe fn webview_execute_script(wv: *mut c_void, js: &str) {
    let wide = to_wide(js);
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(29));
    let _ = f(wv, wide.as_ptr(), ptr::null_mut());
}

pub unsafe fn webview_open_devtools(wv: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(51));
    let _ = f(wv);
}

pub unsafe fn webview_add_resource_filter(wv: *mut c_void, uri_pattern: &str) {
    let wide = to_wide(uri_pattern);
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(57));
    let _ = f(wv, wide.as_ptr(), 0 /* COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL */);
}

pub unsafe fn webview_on_resource_requested<F>(wv: *mut c_void, on_req: F)
where
    F: FnMut(*mut c_void, *mut c_void) -> HRESULT + 'static,
{
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(55));
    let handler = make_com_handler(IID_WEB_RESOURCE_REQUESTED, on_req);
    let mut token = 0i64;
    let _ = f(wv, handler, &mut token);
    com_release(handler);
}

pub unsafe fn resource_args_get_uri(args: *mut c_void) -> Option<String> {
    let f_req: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(args).add(3));
    let mut req = ptr::null_mut();
    if f_req(args, &mut req) != S_OK || req.is_null() {
        return None;
    }
    let f_uri: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
        core::mem::transmute(*vtable(req).add(3));
    let mut pw = ptr::null_mut();
    let res = if f_uri(req, &mut pw) == S_OK {
        Some(take_co_pwstr(pw))
    } else {
        None
    };
    com_release(req);
    res
}

pub unsafe fn resource_args_put_response(args: *mut c_void, resp: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(args).add(5));
    let _ = f(args, resp);
}

/// `ICoreWebView2WebResourceRequestedEventArgs::get_Request`
pub unsafe fn resource_args_get_request(args: *mut c_void) -> Option<*mut c_void> {
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(args).add(3));
    let mut req = ptr::null_mut();
    if f(args, &mut req) == S_OK && !req.is_null() {
        Some(req)
    } else {
        None
    }
}

/// `ICoreWebView2WebResourceRequest::get_Headers`
pub unsafe fn request_get_headers(req: *mut c_void) -> Option<*mut c_void> {
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(req).add(REQUEST_GET_HEADERS));
    let mut headers = ptr::null_mut();
    if f(req, &mut headers) == S_OK && !headers.is_null() {
        Some(headers)
    } else {
        None
    }
}

/// `ICoreWebView2HttpRequestHeaders::RemoveHeader`
pub unsafe fn headers_remove_header(headers: *mut c_void, name: &str) -> bool {
    let wide = to_wide(name);
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT =
        core::mem::transmute(*vtable(headers).add(HEADERS_REMOVE_HEADER));
    f(headers, wide.as_ptr()) == S_OK
}

/// Removes the listed headers from the request that triggered `WebResourceRequested`.
/// Returns the number of headers that could be removed.
pub unsafe fn resource_args_strip_headers(args: *mut c_void, names: &[&str]) -> usize {
    let Some(req) = resource_args_get_request(args) else {
        return 0;
    };
    let mut removed = 0usize;
    if let Some(headers) = request_get_headers(req) {
        for name in names {
            if headers_remove_header(headers, name) {
                removed += 1;
            }
        }
        com_release(headers);
    }
    com_release(req);
    removed
}

pub unsafe fn webview_on_navigation_starting<F>(
    wv: *mut c_void,
    mut on_nav: F,
)
where
    F: FnMut(&str, bool, bool) -> bool + 'static,
{
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(7));
    let handler = make_com_handler(IID_NAVIGATION_STARTING, move |_sender: *mut c_void, args: *mut c_void| {
        if !args.is_null() {
            let f_uri: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                core::mem::transmute(*vtable(args).add(3));
            let f_get_bool = |slot: usize| -> bool {
                let f: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT =
                    core::mem::transmute(*vtable(args).add(slot));
                let mut val: BOOL = 0;
                if f(args, &mut val) == S_OK {
                    val != 0
                } else {
                    false
                }
            };
            let mut pw = ptr::null_mut();
            if f_uri(args, &mut pw) == S_OK {
                let uri = take_co_pwstr(pw);
                let is_user_initiated = f_get_bool(NAV_ARGS_GET_IS_USER_INITIATED);
                let is_redirected = f_get_bool(NAV_ARGS_GET_IS_REDIRECTED);
                if !on_nav(&uri, is_redirected, is_user_initiated) {
                    let f_cancel: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT =
                        core::mem::transmute(*vtable(args).add(8));
                    let _ = f_cancel(args, 1);
                }
            }
        }
        S_OK
    });
    let mut token = 0i64;
    let _ = f(wv, handler, &mut token);
    com_release(handler);
}

pub unsafe fn webview_on_new_window_requested<F>(wv: *mut c_void, mut on_new_win: F)
where
    F: FnMut(String) + 'static,
{
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(44));
    let handler = make_com_handler(IID_NEW_WINDOW_REQUESTED, move |_sender: *mut c_void, args: *mut c_void| {
        if !args.is_null() {
            let f_uri: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                core::mem::transmute(*vtable(args).add(3));
            let mut pw = ptr::null_mut();
            if f_uri(args, &mut pw) == S_OK {
                let uri = take_co_pwstr(pw);
                on_new_win(uri);
            }
            let f_handled: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT =
                core::mem::transmute(*vtable(args).add(6));
            let _ = f_handled(args, 1);
        }
        S_OK
    });
    let mut token = 0i64;
    let _ = f(wv, handler, &mut token);
    com_release(handler);
}

pub unsafe fn webview_on_web_message<F>(wv: *mut c_void, mut on_msg: F)
where
    F: FnMut(String) + 'static,
{
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
        core::mem::transmute(*vtable(wv).add(34));
    let handler = make_com_handler(IID_WEB_MESSAGE_RECEIVED, move |_sender: *mut c_void, args: *mut c_void| {
        if !args.is_null() {
            let f_str: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                core::mem::transmute(*vtable(args).add(5));
            let mut pw = ptr::null_mut();
            if f_str(args, &mut pw) == S_OK {
                let msg = take_co_pwstr(pw);
                on_msg(msg);
            }
        }
        S_OK
    });
    let mut token = 0i64;
    let _ = f(wv, handler, &mut token);
    com_release(handler);
}

/// Query URIs used for the cookie lookup. `None` asks WebView2 for every cookie in the profile;
/// the per-URI queries are a fallback in case a runtime ignores a null URI or returns nothing.
const COOKIE_QUERY_URIS: &[Option<&str>] = &[
    None,
    Some("https://yandex.ru"),
    Some("https://passport.yandex.ru"),
    Some("https://yandex.com"),
    Some("https://passport.yandex.com"),
    Some("https://yandex.kz"),
    Some("https://passport.yandex.kz"),
    Some("https://yandex.by"),
    Some("https://passport.yandex.by"),
    Some("https://yandex.uz"),
    Some("https://passport.yandex.uz"),
    Some("https://yandex.net"),
];

struct CookieFetchState<F: FnMut(Option<String>)> {
    results: Vec<Option<String>>,
    completed: usize,
    total: usize,
    manager: usize,
    done: Option<F>,
}

/// Records one completed query; returns `(chosen_value, manager_ptr, callback)` when every
/// query has completed and the callback has not been taken yet. Guarantees a single resolve.
fn finish_cookie_query<F: FnMut(Option<String>)>(
    state: &Arc<Mutex<CookieFetchState<F>>>,
    idx: usize,
    found: Option<String>,
) -> Option<(Option<String>, *mut c_void, F)> {
    let mut guard = state.lock().ok()?;
    guard.results[idx] = found;
    guard.completed += 1;
    if guard.completed < guard.total {
        return None;
    }
    let mut chosen: Option<String> = None;
    for r in guard.results.iter() {
        if r.is_some() {
            chosen = r.clone();
            break;
        }
    }
    let manager = std::mem::replace(&mut guard.manager, 0) as *mut c_void;
    let cb = guard.done.take()?;
    Some((chosen, manager, cb))
}

/// Non-blocking async lookup of a `.yandex.*` cookie via `ICoreWebView2_2::get_CookieManager`.
///
/// The completion handler is invoked by WebView2 on the UI thread and resolves exactly once:
/// every query either gets a completion callback or fails synchronously and is recorded as absent.
pub unsafe fn webview_fetch_yandex_cookie<F>(
    wv: *mut c_void,
    cookie_name: &'static str,
    mut on_done: F,
)
where
    F: FnMut(Option<String>) + 'static,
{
    let Some(wv2) = com_query_interface(wv, &IID_WEBVIEW2_2) else {
        dlog!("cookies[{cookie_name}]: QI ICoreWebView2_2 failed");
        on_done(None);
        return;
    };
    // ICoreWebView2_2::get_CookieManager (inherits ICoreWebView2 -> slot 66).
    let f_mgr: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(wv2).add(WEBVIEW2_2_GET_COOKIE_MANAGER));
    let mut mgr = ptr::null_mut();
    let hr = f_mgr(wv2, &mut mgr);
    com_release(wv2);
    if hr != S_OK || mgr.is_null() {
        dlog!(
            "cookies[{cookie_name}]: get_CookieManager failed hr=0x{:08x} null={}",
            hr as u32,
            mgr.is_null()
        );
        on_done(None);
        return;
    }
    dlog!("cookies[{cookie_name}]: get_CookieManager ok manager=0x{:x}", mgr as usize);

    let total = COOKIE_QUERY_URIS.len();
    let state: Arc<Mutex<CookieFetchState<F>>> = Arc::new(Mutex::new(CookieFetchState {
        results: vec![None; total],
        completed: 0,
        total,
        manager: mgr as usize,
        done: Some(on_done),
    }));

    let f_get_cookies: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut c_void) -> HRESULT =
        core::mem::transmute(*vtable(mgr).add(5));

    for (idx, uri) in COOKIE_QUERY_URIS.iter().enumerate() {
        if idx == 0 {
            dlog!("cookies[{cookie_name}]: starting {total} queries");
        }
        let st = Arc::clone(&state);
        let st_handler = Arc::clone(&st);
        let label: &'static str = uri.unwrap_or("<all>");
        let handler = make_com_handler(
            IID_GET_COOKIES_COMPLETED,
            move |res: HRESULT, list: *mut c_void| {
                let mut found: Option<String> = None;
                let mut names: Vec<String> = Vec::new();
                let mut count = 0u32;
                if res == S_OK && !list.is_null() {
                    let f_cnt: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT =
                        core::mem::transmute(*vtable(list).add(3));
                    let f_get: unsafe extern "system" fn(
                        *mut c_void,
                        u32,
                        *mut *mut c_void,
                    ) -> HRESULT = core::mem::transmute(*vtable(list).add(4));
                    if f_cnt(list, &mut count) == S_OK {
                        for i in 0..count {
                            let mut cookie = ptr::null_mut();
                            if f_get(list, i, &mut cookie) != S_OK || cookie.is_null() {
                                continue;
                            }
                            let f_name: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                                core::mem::transmute(*vtable(cookie).add(3));
                            let f_val: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                                core::mem::transmute(*vtable(cookie).add(4));
                            let f_dom: unsafe extern "system" fn(*mut c_void, *mut PWSTR) -> HRESULT =
                                core::mem::transmute(*vtable(cookie).add(6));

                            let mut pw_name = ptr::null_mut();
                            let mut pw_val = ptr::null_mut();
                            let mut pw_dom = ptr::null_mut();
                            let ok = f_name(cookie, &mut pw_name) == S_OK
                                && f_val(cookie, &mut pw_val) == S_OK
                                && f_dom(cookie, &mut pw_dom) == S_OK;
                            com_release(cookie);

                            let name = take_co_pwstr(pw_name);
                            let val = take_co_pwstr(pw_val);
                            let dom = take_co_pwstr(pw_dom).to_ascii_lowercase();
                            if !ok {
                                continue;
                            }
                            names.push(format!("{name}@{dom}"));
                            if name == cookie_name && dom.contains("yandex.") {
                                if dom.ends_with("yandex.ru") {
                                    found = Some(val);
                                } else if found.is_none() {
                                    found = Some(val);
                                }
                            }
                        }
                    }
                }
                dlog!(
                    "cookies[{cookie_name}] uri={label} hr=0x{:08x} count={} found={} names=[{}]",
                    res as u32,
                    count,
                    found.is_some(),
                    names.join(", ")
                );
                if let Some((chosen, manager, mut cb)) =
                    finish_cookie_query(&st_handler, idx, found)
                {
                    if !manager.is_null() {
                        com_release(manager);
                    }
                    cb(chosen);
                }
                S_OK
            },
        );

        let uri_wide = uri.map(to_wide);
        let uri_ptr = uri_wide.as_ref().map_or(ptr::null(), |w| w.as_ptr());
        let call_hr = f_get_cookies(mgr, uri_ptr, handler);
        com_release(handler);
        if call_hr != S_OK {
            dlog!(
                "cookies[{cookie_name}] uri={label} GetCookies call failed hr=0x{:08x}",
                call_hr as u32
            );
            if let Some((chosen, manager, mut cb)) = finish_cookie_query(&st, idx, None) {
                if !manager.is_null() {
                    com_release(manager);
                }
                cb(chosen);
            }
        }
    }
}
