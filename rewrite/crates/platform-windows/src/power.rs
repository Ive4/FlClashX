use std::{
    ffi::c_void,
    io, ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, PowerRegisterSuspendResumeNotification,
        PowerUnregisterSuspendResumeNotification,
    },
    UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    },
};

type Observer = Arc<dyn Fn(bool) + Send + Sync>;

static OBSERVER: Mutex<Option<(usize, Observer)>> = Mutex::new(None);
static NEXT_CONTEXT: AtomicUsize = AtomicUsize::new(1);

pub struct PowerNotifications {
    handle: HPOWERNOTIFY,
}

impl PowerNotifications {
    pub fn register(observer: impl Fn(bool) + Send + Sync + 'static) -> io::Result<Self> {
        let context = NEXT_CONTEXT.fetch_add(1, Ordering::Relaxed);
        {
            let mut active = OBSERVER.lock().unwrap();
            if active.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Windows power notifications are already registered",
                ));
            }
            *active = Some((context, Arc::new(observer)));
        }

        let mut parameters = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power_event),
            Context: ptr::without_provenance_mut(context),
        };
        let mut handle = ptr::null_mut();
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                ptr::from_mut(&mut parameters).cast(),
                &mut handle,
            )
        };
        if result != ERROR_SUCCESS {
            OBSERVER.lock().unwrap().take();
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        Ok(Self {
            handle: handle as HPOWERNOTIFY,
        })
    }
}

impl Drop for PowerNotifications {
    fn drop(&mut self) {
        OBSERVER.lock().unwrap().take();
        let result = unsafe { PowerUnregisterSuspendResumeNotification(self.handle) };
        if result != ERROR_SUCCESS {
            eprintln!(
                "Cannot unregister Windows power notifications: {}",
                io::Error::from_raw_os_error(result as i32),
            );
        }
    }
}

extern "system" fn on_power_event(context: *const c_void, event: u32, _: *const c_void) -> u32 {
    let sleeping = match event {
        PBT_APMSUSPEND => true,
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => false,
        _ => return ERROR_SUCCESS,
    };
    // A callback carrying an older subscription's context may already be queued.
    let observer = OBSERVER
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(active, _)| *active == context.addr())
        .map(|(_, observer)| Arc::clone(observer));
    if let Some(observer) = observer {
        observer(sleeping);
    }
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn dispatches_suspend_and_resume_only_for_the_active_subscription() {
        let first = PowerNotifications::register(|_| {}).unwrap();
        let stale = ptr::without_provenance(OBSERVER.lock().unwrap().as_ref().unwrap().0);
        drop(first);

        let (send, receive) = mpsc::channel();
        let _current = PowerNotifications::register(move |sleeping| {
            send.send(sleeping).unwrap();
        })
        .unwrap();
        let active = ptr::without_provenance(OBSERVER.lock().unwrap().as_ref().unwrap().0);
        on_power_event(stale, PBT_APMSUSPEND, ptr::null());
        on_power_event(active, u32::MAX, ptr::null());
        on_power_event(active, PBT_APMSUSPEND, ptr::null());
        on_power_event(active, PBT_APMRESUMEAUTOMATIC, ptr::null());
        on_power_event(active, PBT_APMRESUMESUSPEND, ptr::null());

        assert_eq!(receive.try_iter().collect::<Vec<_>>(), [true, false, false]);
    }
}
