use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::GlobalFree, Networking::WinInet::*, UI::Shell::FOLDERID_LocalAppData,
};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY},
};

use crate::{ProxyOptions, ProxyOs, ProxyPatch, ProxyTakeover};

use super::{last_error_if_zero, wide, wide_string};

pub struct WinInetProxy;

impl WinInetProxy {
    pub fn open_for_current_user() -> io::Result<ProxyTakeover<Self>> {
        let directory = super::identity::known_folder(&FOLDERID_LocalAppData)?;
        ProxyTakeover::open(Self, &directory.join("FlClashX").join("takeover"))
    }
}

fn dword_policy(hive: RegKey, key: &str, value: &str) -> io::Result<Option<u32>> {
    match hive
        .open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY)
        .and_then(|key| key.get_value(value))
    {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn check_per_user() -> io::Result<()> {
    if dword_policy(
        RegKey::predef(HKEY_LOCAL_MACHINE),
        r"SOFTWARE\Policies\Microsoft\Windows\CurrentVersion\Internet Settings",
        "ProxySettingsPerUser",
    )?
    .is_some_and(|value| value != 1)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn check_editable() -> io::Result<()> {
    check_per_user()?;
    let key = r"SOFTWARE\Policies\Microsoft\Internet Explorer\Control Panel";
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for value in ["Proxy", "Autoconfig"] {
            if dword_policy(RegKey::predef(hive), key, value)?.unwrap_or(0) != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
    }
    Ok(())
}

const TEXT_OPTIONS: [u32; 3] = [
    INTERNET_PER_CONN_PROXY_SERVER,
    INTERNET_PER_CONN_PROXY_BYPASS,
    INTERNET_PER_CONN_AUTOCONFIG_URL,
];

fn option_list(options: &mut [INTERNET_PER_CONN_OPTIONW]) -> INTERNET_PER_CONN_OPTION_LISTW {
    INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
        pszConnection: null_mut(),
        dwOptionCount: options.len() as u32,
        dwOptionError: 0,
        pOptions: options.as_mut_ptr(),
    }
}

fn options(flags: u32) -> io::Result<ProxyOptions> {
    let [server, bypass, pac] = TEXT_OPTIONS;
    let mut options = [flags, server, bypass, pac].map(|option| INTERNET_PER_CONN_OPTIONW {
        dwOption: option,
        ..Default::default()
    });
    let mut list = option_list(&mut options);
    let mut length = list.dwSize;
    let result = last_error_if_zero(unsafe {
        InternetQueryOptionW(
            null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&raw mut list).cast(),
            &mut length,
        )
    });
    let flags = unsafe { options[0].Value.dwValue };
    let [server, bypass, pac_url] = [1, 2, 3].map(|index| {
        // WinINet allocates each retrieved string separately, even on a partial query.
        let pointer = unsafe { options[index].Value.pszValue };
        let value = unsafe { wide_string(pointer) };
        if !pointer.is_null() {
            unsafe { GlobalFree(pointer.cast()) };
        }
        value
    });
    result?;
    Ok(ProxyOptions {
        flags,
        server: server?,
        bypass: bypass?,
        pac_url: pac_url?,
    })
}

impl ProxyOs for WinInetProxy {
    fn read(&mut self) -> io::Result<ProxyOptions> {
        check_per_user()?;
        options(INTERNET_PER_CONN_FLAGS_UI).or_else(|_| options(INTERNET_PER_CONN_FLAGS))
    }

    fn write(&mut self, patch: &ProxyPatch) -> io::Result<()> {
        check_editable()?;
        let mut strings =
            [&patch.server, &patch.bypass, &patch.pac_url].map(|value| value.as_ref().map(wide));
        let mut options: Vec<_> = TEXT_OPTIONS
            .into_iter()
            .zip(&mut strings)
            .filter_map(|(option, text)| {
                text.as_mut().map(|text| INTERNET_PER_CONN_OPTIONW {
                    dwOption: option,
                    Value: INTERNET_PER_CONN_OPTIONW_0 {
                        pszValue: text.as_mut_ptr(),
                    },
                })
            })
            .collect();
        if let Some(flags) = patch.flags {
            options.push(INTERNET_PER_CONN_OPTIONW {
                dwOption: INTERNET_PER_CONN_FLAGS,
                Value: INTERNET_PER_CONN_OPTIONW_0 { dwValue: flags },
            });
        }
        if options.is_empty() {
            return Ok(());
        }
        let list = option_list(&mut options);
        last_error_if_zero(unsafe {
            InternetSetOptionW(
                null(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                (&raw const list).cast(),
                list.dwSize,
            )
        })
    }

    fn notify(&mut self) -> io::Result<()> {
        check_per_user()?;
        for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
            last_error_if_zero(unsafe { InternetSetOptionW(null(), option, null(), 0) })?;
        }
        Ok(())
    }
}
