use std::ptr;

use crate::win32::{
    to_wide, AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW,
    SetForegroundWindow, Shell_NotifyIconW, TrackPopupMenu, HICON, HWND, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW, POINT, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

const TRAY_UID: u32 = 1;

const ID_TOGGLE_VIS: usize = 1001;
const ID_CLOSE_TO_TRAY: usize = 1002;
const ID_PLAY_PAUSE: usize = 1003;
const ID_PREV: usize = 1004;
const ID_NEXT: usize = 1005;
const ID_TERMS: usize = 1006;
const ID_RECS: usize = 1007;
const ID_SUPPORT: usize = 1008;
const ID_DEVTOOLS: usize = 1009;
const ID_QUIT: usize = 1010;

#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    ToggleWindow,
    ToggleCloseToTray,
    PlayPause,
    PrevTrack,
    NextTrack,
    OpenUrl(&'static str),
    ToggleDevtools,
    Quit,
}

pub fn add_tray_icon(hwnd: HWND, hicon: HICON, callback_msg: u32) {
    let mut nid: NOTIFYICONDATAW = unsafe { core::mem::zeroed() };
    nid.cbSize = core::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = callback_msg;
    nid.hIcon = hicon;

    let tip = to_wide("Яндекс Музыка (Rust)");
    let len = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..len].copy_from_slice(&tip[..len]);

    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

pub fn remove_tray_icon(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = unsafe { core::mem::zeroed() };
    nid.cbSize = core::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

pub fn show_tray_menu(
    hwnd: HWND,
    is_hidden: bool,
    close_to_tray: bool,
    is_playing: bool,
    can_backward: bool,
    can_forward: bool,
) -> Option<TrayAction> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }

        let vis_label = to_wide(if is_hidden {
            "Развернуть Яндекс Музыку"
        } else {
            "Свернуть в трей"
        });
        AppendMenuW(menu, MF_STRING, ID_TOGGLE_VIS, vis_label.as_ptr());

        let close_label = to_wide("Сворачивать в трей при закрытии");
        let close_flags = MF_STRING | if close_to_tray { MF_CHECKED } else { 0 };
        AppendMenuW(menu, close_flags, ID_CLOSE_TO_TRAY, close_label.as_ptr());

        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

        let play_label = to_wide(if is_playing { "Пауза" } else { "Воспроизвести" });
        AppendMenuW(menu, MF_STRING, ID_PLAY_PAUSE, play_label.as_ptr());

        let prev_label = to_wide("Предыдущий трек");
        AppendMenuW(
            menu,
            MF_STRING | if can_backward { 0 } else { MF_GRAYED },
            ID_PREV,
            prev_label.as_ptr(),
        );

        let next_label = to_wide("Следующий трек");
        AppendMenuW(
            menu,
            MF_STRING | if can_forward { 0 } else { MF_GRAYED },
            ID_NEXT,
            next_label.as_ptr(),
        );

        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

        let submenu = CreatePopupMenu();
        if !submenu.is_null() {
            let terms = to_wide("Пользовательское соглашение");
            let recs = to_wide("Рекомендательные технологии");
            let support = to_wide("Поддержка");
            let devtools = to_wide("Открыть DevTools (Ctrl+Shift+I)");
            AppendMenuW(submenu, MF_STRING, ID_TERMS, terms.as_ptr());
            AppendMenuW(submenu, MF_STRING, ID_RECS, recs.as_ptr());
            AppendMenuW(submenu, MF_STRING, ID_SUPPORT, support.as_ptr());
            AppendMenuW(submenu, MF_SEPARATOR, 0, ptr::null());
            AppendMenuW(submenu, MF_STRING, ID_DEVTOOLS, devtools.as_ptr());

            let about_label = to_wide("Справка и отладка");
            AppendMenuW(menu, MF_POPUP, submenu as usize, about_label.as_ptr());
        }

        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

        let quit_label = to_wide("Выход");
        AppendMenuW(menu, MF_STRING, ID_QUIT, quit_label.as_ptr());

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        ) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            ID_TOGGLE_VIS => Some(TrayAction::ToggleWindow),
            ID_CLOSE_TO_TRAY => Some(TrayAction::ToggleCloseToTray),
            ID_PLAY_PAUSE => Some(TrayAction::PlayPause),
            ID_PREV => Some(TrayAction::PrevTrack),
            ID_NEXT => Some(TrayAction::NextTrack),
            ID_TERMS => Some(TrayAction::OpenUrl(
                "https://yandex.ru/legal/music_mobile_agreement/",
            )),
            ID_RECS => Some(TrayAction::OpenUrl(
                "https://music.yandex.ru/legal/recommendations/ru/#music",
            )),
            ID_SUPPORT => Some(TrayAction::OpenUrl(
                "https://yandex.ru/chat?context=%7B%22entrypoint%22%3A%22web_desktop%22%7D#/user/ee219503-b69b-9484-405b-6877a510e13c",
            )),
            ID_DEVTOOLS => Some(TrayAction::ToggleDevtools),
            ID_QUIT => Some(TrayAction::Quit),
            _ => None,
        }
    }
}
