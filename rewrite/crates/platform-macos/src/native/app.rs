use super::{INVALID, OK, native_error, network::encode};
use crate::{issue, launch::RegistrationStatus, tun::TunPermission, unavailable};
use flclash_contracts::model::{AppError, ErrorCode};
use plist::{Dictionary, Value};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr::{self, NonNull},
};
use tokio::sync::{mpsc, watch};

type Callback = extern "C" fn(*mut c_void, u32);

unsafe extern "C" {
    fn flc_mac_registration_status(plist: *const c_char, status: *mut i32) -> i32;
    fn flc_mac_set_registered(plist: *const c_char, enabled: bool, status: *mut i32) -> i32;
    fn flc_mac_open_login_items() -> i32;
    fn flc_mac_observe(callback: Callback, context: *mut c_void) -> *mut c_void;
    fn flc_mac_stop_observing(observer: *mut c_void);
    fn flc_mac_menu_bar_item(callback: Callback, context: *mut c_void) -> *mut c_void;
    fn flc_mac_update_menu_bar_item(
        item: *mut c_void,
        title: *const c_char,
        entries: *const u8,
        entries_len: usize,
    ) -> bool;
    fn flc_mac_remove_menu_bar_item(item: *mut c_void);
}

pub struct MacLoginItem;

impl MacLoginItem {
    pub fn status() -> Result<RegistrationStatus, AppError> {
        registration(None, None, "loginItem")
    }

    pub fn set_enabled(enabled: bool) -> Result<RegistrationStatus, AppError> {
        registration(None, Some(enabled), "loginItem")
    }

    pub fn open_settings() -> Result<(), AppError> {
        let code = unsafe { flc_mac_open_login_items() };
        if code == OK {
            Ok(())
        } else {
            Err(native_error(code, "loginItem"))
        }
    }
}

/// Approval for the launch daemon selected by the signed app's bundle manifest.
pub struct MacTunService(CString);

impl MacTunService {
    pub fn new(plist_basename: &str) -> Result<Self, AppError> {
        if plist_basename
            .strip_suffix(".plist")
            .is_none_or(str::is_empty)
            || !plist_basename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return Err(native_error(INVALID, "tun"));
        }
        CString::new(plist_basename)
            .map(Self)
            .map_err(|_| native_error(INVALID, "tun"))
    }

    pub fn status(&self) -> Result<RegistrationStatus, AppError> {
        registration(Some(&self.0), None, "tun")
    }

    pub fn set_registered(&self, enabled: bool) -> Result<RegistrationStatus, AppError> {
        registration(Some(&self.0), Some(enabled), "tun")
    }
}

impl TunPermission for MacTunService {
    fn check(&self) -> Result<(), AppError> {
        match self.status()? {
            RegistrationStatus::Enabled => Ok(()),
            RegistrationStatus::RequiresApproval | RegistrationStatus::NotRegistered => {
                Err(issue(ErrorCode::PermissionDenied, "tun", false))
            }
            RegistrationStatus::NotFound => Err(issue(ErrorCode::UnsupportedConfig, "tun", false)),
        }
    }
}

fn registration(
    plist: Option<&CStr>,
    enabled: Option<bool>,
    field: &str,
) -> Result<RegistrationStatus, AppError> {
    let mut status = -1;
    let name = plist.map_or(ptr::null(), CStr::as_ptr);
    let code = unsafe {
        match enabled {
            Some(enabled) => flc_mac_set_registered(name, enabled, &mut status),
            None => flc_mac_registration_status(name, &mut status),
        }
    };
    if code != OK {
        return Err(native_error(code, field));
    }
    match status {
        0 => Ok(RegistrationStatus::NotRegistered),
        1 => Ok(RegistrationStatus::Enabled),
        2 => Ok(RegistrationStatus::RequiresApproval),
        3 => Ok(RegistrationStatus::NotFound),
        _ => Err(unavailable(field)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PowerState {
    #[default]
    Unknown,
    Sleeping,
    Awake,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkObservation {
    pub network_changes: u64,
    pub power_changes: u64,
    pub power: PowerState,
}

pub struct MacEventObserver {
    handle: NonNull<c_void>,
    _sender: Box<watch::Sender<NetworkObservation>>,
}

impl MacEventObserver {
    /// The AppKit main-thread handle keeps one bounded snapshot of observations.
    pub fn install() -> Result<(Self, watch::Receiver<NetworkObservation>), AppError> {
        let (sender, receiver) = watch::channel(NetworkObservation::default());
        let sender = Box::new(sender);
        let handle = NonNull::new(unsafe {
            flc_mac_observe(
                network_event,
                ptr::from_ref(sender.as_ref()).cast_mut().cast(),
            )
        })
        .ok_or_else(|| unavailable("networkObserver"))?;
        Ok((
            Self {
                handle,
                _sender: sender,
            },
            receiver,
        ))
    }
}

impl Drop for MacEventObserver {
    fn drop(&mut self) {
        unsafe { flc_mac_stop_observing(self.handle.as_ptr()) };
    }
}

extern "C" fn network_event(context: *mut c_void, event: u32) {
    // Native observers are unscheduled before the boxed sender is dropped.
    let sender = unsafe { &*context.cast::<watch::Sender<NetworkObservation>>() };
    sender.send_modify(|state| match event {
        0 => state.network_changes = state.network_changes.wrapping_add(1),
        1 | 2 => {
            state.power_changes = state.power_changes.wrapping_add(1);
            state.power = if event == 1 {
                PowerState::Sleeping
            } else {
                PowerState::Awake
            };
        }
        _ => {}
    });
}

pub struct MenuItem {
    pub id: u32,
    pub label: String,
    pub enabled: bool,
}

pub struct MacMenuBar {
    handle: NonNull<c_void>,
    _sender: Box<mpsc::Sender<u32>>,
}

impl MacMenuBar {
    pub fn install(
        title: &str,
        items: &[MenuItem],
        actions: mpsc::Sender<u32>,
    ) -> Result<Self, AppError> {
        let sender = Box::new(actions);
        let handle = NonNull::new(unsafe {
            flc_mac_menu_bar_item(
                menu_action,
                ptr::from_ref(sender.as_ref()).cast_mut().cast(),
            )
        })
        .ok_or_else(|| unavailable("menuBar"))?;
        let menu = Self {
            handle,
            _sender: sender,
        };
        menu.update(title, items)?;
        Ok(menu)
    }

    pub fn update(&self, title: &str, items: &[MenuItem]) -> Result<(), AppError> {
        let invalid = || native_error(INVALID, "menuBar");
        let title = CString::new(title).map_err(|_| invalid())?;
        let entries = items
            .iter()
            .map(|item| {
                let fields: Dictionary = [
                    ("label", Value::from(item.label.as_str())),
                    ("id", Value::from(item.id)),
                    ("enabled", Value::from(item.enabled)),
                ]
                .into_iter()
                .collect();
                Value::Dictionary(fields)
            })
            .collect();
        let entries = encode(&Value::Array(entries)).map_err(|_| invalid())?;
        let updated = unsafe {
            flc_mac_update_menu_bar_item(
                self.handle.as_ptr(),
                title.as_ptr(),
                entries.as_ptr(),
                entries.len(),
            )
        };
        if updated {
            Ok(())
        } else {
            Err(unavailable("menuBar"))
        }
    }
}

impl Drop for MacMenuBar {
    fn drop(&mut self) {
        unsafe { flc_mac_remove_menu_bar_item(self.handle.as_ptr()) };
    }
}

extern "C" fn menu_action(context: *mut c_void, action: u32) {
    let sender = unsafe { &*context.cast::<mpsc::Sender<u32>>() };
    let _ = sender.try_send(action);
}
