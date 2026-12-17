use std::collections::VecDeque;
use std::ptr;
use std::sync::{Arc, Mutex};

use crate::win32::{
    to_wide, CloseHandle, ConnectNamedPipe, CreateFileW, CreateMutexW, CreateNamedPipeW,
    DisconnectNamedPipe, GetLastError, PostMessageW, ReadFile, WriteFile, ERROR_ALREADY_EXISTS,
    ERROR_PIPE_CONNECTED, FILE_GENERIC_WRITE, HANDLE, HWND, INVALID_HANDLE_VALUE, OPEN_EXISTING,
    PIPE_ACCESS_INBOUND, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};

const MUTEX_NAME: &str = r"Local\YandexMusicRs_SingleInstance_Mutex";
const PIPE_NAME: &str = r"\\.\pipe\YandexMusicRs_SingleInstance_Pipe";

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

pub fn acquire_or_notify(deeplink: Option<&str>) -> Option<SingleInstanceGuard> {
    let wide = to_wide(MUTEX_NAME);
    let handle = unsafe { CreateMutexW(ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return Some(SingleInstanceGuard {
            handle: ptr::null_mut(),
        });
    }

    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        let msg = match deeplink {
            Some(link) => format!("DEEPLINK:{link}\n"),
            None => "SHOW\n".to_string(),
        };
        let _ = send_to_primary(&msg);
        return None;
    }

    Some(SingleInstanceGuard { handle })
}

fn send_to_primary(message: &str) -> bool {
    let pipe_wide = to_wide(PIPE_NAME);
    let h = unsafe {
        CreateFileW(
            pipe_wide.as_ptr(),
            FILE_GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        return false;
    }
    let bytes = message.as_bytes();
    let mut written: u32 = 0;
    unsafe {
        WriteFile(h, bytes.as_ptr(), bytes.len() as u32, &mut written, ptr::null_mut());
        CloseHandle(h);
    }
    true
}

pub fn spawn_listener(hwnd_raw: usize, wm_notify: u32, queue: Arc<Mutex<VecDeque<String>>>) {
    std::thread::Builder::new()
        .name("ym-single-instance".to_string())
        .spawn(move || {
            let pipe_wide = to_wide(PIPE_NAME);
            loop {
                let pipe = unsafe {
                    CreateNamedPipeW(
                        pipe_wide.as_ptr(),
                        PIPE_ACCESS_INBOUND,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        4,
                        1024,
                        1024,
                        0,
                        ptr::null(),
                    )
                };
                if pipe == INVALID_HANDLE_VALUE || pipe.is_null() {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    continue;
                }

                let connected = unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) };
                if connected != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED {
                    let mut buf = [0u8; 1024];
                    let mut read: u32 = 0;
                    let ok = unsafe {
                        ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, &mut read, ptr::null_mut())
                    };
                    if ok != 0 && read > 0 {
                        if let Ok(text) = std::str::from_utf8(&buf[..read as usize]) {
                            for line in text.lines() {
                                let trimmed = line.trim();
                                if !trimmed.is_empty() {
                                    if let Ok(mut q) = queue.lock() {
                                        q.push_back(trimmed.to_string());
                                    }
                                    unsafe {
                                        PostMessageW(hwnd_raw as HWND, wm_notify, 0, 0);
                                    }
                                }
                            }
                        }
                    }
                    unsafe { DisconnectNamedPipe(pipe) };
                }
                unsafe { CloseHandle(pipe) };
            }
        })
        .ok();
}
