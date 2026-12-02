use std::{iter, mem::size_of_val, ptr, thread, time::Duration};

use flclash_contracts::model::{AppError, ErrorCode};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL, HWND},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
};
use zeroize::Zeroizing;

const CF_UNICODETEXT: u32 = 13;

struct ClipboardOwner(HWND);

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

struct ClipboardLock;

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

struct TextMemory(HGLOBAL);

impl Drop for TextMemory {
    fn drop(&mut self) {
        unsafe { GlobalFree(self.0) };
    }
}

fn unavailable() -> AppError {
    AppError {
        field: Some("subscriptionClipboard".into()),
        ..AppError::new(ErrorCode::PermissionDenied)
    }
}

pub(crate) fn copy(text: &str) -> Result<(), AppError> {
    if text.contains('\0') {
        return Err(unavailable());
    }
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let owner = unsafe {
        CreateWindowExW(
            0, class.as_ptr(), ptr::null(), 0, 0, 0, 0, 0,
            HWND_MESSAGE, ptr::null_mut(), ptr::null_mut(), ptr::null(),
        )
    };
    if owner.is_null() {
        return Err(unavailable());
    }
    let owner = ClipboardOwner(owner);
    let encoded = Zeroizing::new(text.encode_utf16().chain(iter::once(0)).collect::<Vec<_>>());
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(encoded.as_slice())) };
    if memory.is_null() {
        return Err(unavailable());
    }
    let memory = TextMemory(memory);
    let destination = unsafe { GlobalLock(memory.0) }.cast::<u16>();
    if destination.is_null() {
        return Err(unavailable());
    }
    unsafe {
        ptr::copy_nonoverlapping(encoded.as_ptr(), destination, encoded.len());
        GlobalUnlock(memory.0);
    }
    for attempt in 0..4 {
        if unsafe { OpenClipboard(owner.0) } != 0 {
            let _lock = ClipboardLock;
            if unsafe { EmptyClipboard() } == 0
                || unsafe { SetClipboardData(CF_UNICODETEXT, memory.0) }.is_null()
            {
                return Err(unavailable());
            }
            std::mem::forget(memory); // Windows now owns the memory handle.
            return Ok(());
        }
        if attempt < 3 {
            thread::sleep(Duration::from_millis(12));
        }
    }
    Err(unavailable())
}
