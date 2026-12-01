use std::{io, mem::size_of, ptr::null_mut};

use flclash_contracts::model::{AppError, ErrorCode, SessionId};
use uuid::Uuid;
use windows_sys::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DICS_FLAG_GLOBAL, DIREG_DRV, GUID_DEVCLASS_NET, HDEVINFO, SP_DEVINFO_DATA,
                SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                SetupDiGetDevicePropertyW, SetupDiOpenDevRegKey,
            },
            Properties::DEVPROP_TYPE_STRING,
        },
        Foundation::{
            DEVPROPKEY, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND,
            INVALID_HANDLE_VALUE,
        },
        NetworkManagement::{
            IpHelper::{
                ConvertInterfaceAliasToLuid, ConvertInterfaceGuidToLuid,
                ConvertInterfaceLuidToGuid, DNS_INTERFACE_SETTINGS,
                DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_NAMESERVER, FreeInterfaceDnsSettings,
                GetIfEntry2, GetInterfaceDnsSettings, MIB_IF_ROW2, SetInterfaceDnsSettings,
            },
            Ndis::NET_LUID_LH,
        },
    },
    core::{GUID, w},
};
use winreg::{RegKey, enums::KEY_QUERY_VALUE};

use crate::{AdapterDns, adapter_alias, issue, unavailable};

use super::{last_error_if_zero, status, wide, wide_string};

pub(crate) struct NativeDns;

pub fn session_adapter_id(session: &SessionId) -> io::Result<Uuid> {
    let alias = wide(adapter_alias(session));
    let mut luid = NET_LUID_LH::default();
    let mut guid = GUID::default();
    status(unsafe { ConvertInterfaceAliasToLuid(alias.as_ptr(), &mut luid) })?;
    status(unsafe { ConvertInterfaceLuidToGuid(&luid, &mut guid) })?;
    Ok(interface_id(guid))
}

fn interface_id(guid: GUID) -> Uuid {
    Uuid::from_fields(guid.data1, guid.data2, guid.data3, &guid.data4)
}

fn native_error(error: io::Error) -> AppError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        issue(ErrorCode::PermissionDenied, "tun", true)
    } else {
        unavailable("tun")
    }
}

const WINTUN_NAME: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x3361c968_2f2e_4660_b47e_699cdc4c32b9),
    pid: 3,
};

struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

impl Devices {
    fn wintun() -> io::Result<Self> {
        // Wintun's software device property survives changes to the visible interface alias.
        let list =
            unsafe { SetupDiGetClassDevsW(&GUID_DEVCLASS_NET, w!("SWD\\Wintun"), null_mut(), 0) };
        if list == INVALID_HANDLE_VALUE as HDEVINFO {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(list))
        }
    }

    fn name_for(&self, id: Uuid) -> io::Result<Option<String>> {
        for index in 0..1024 {
            let mut node = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            let result =
                last_error_if_zero(unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut node) });
            if let Err(error) = result {
                return if error.raw_os_error() == Some(ERROR_NO_MORE_ITEMS as i32) {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
            let key = unsafe {
                SetupDiOpenDevRegKey(
                    self.0,
                    &node,
                    DICS_FLAG_GLOBAL,
                    0,
                    DIREG_DRV,
                    KEY_QUERY_VALUE,
                )
            };
            if key == INVALID_HANDLE_VALUE {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                return Err(error);
            }
            let key = RegKey::predef(key);
            let guid = match key.get_value::<String, _>("NetCfgInstanceId") {
                Ok(guid) => guid,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if Uuid::parse_str(&guid).ok() != Some(id) {
                continue;
            }
            let mut name = [0u16; 256];
            let mut kind = 0;
            let mut length = 0;
            last_error_if_zero(unsafe {
                SetupDiGetDevicePropertyW(
                    self.0,
                    &node,
                    &WINTUN_NAME,
                    &mut kind,
                    name.as_mut_ptr().cast(),
                    size_of::<[u16; 256]>() as u32,
                    &mut length,
                    0,
                )
            })?;
            if kind != DEVPROP_TYPE_STRING {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let length = name
                .iter()
                .position(|unit| *unit == 0)
                .ok_or(io::ErrorKind::InvalidData)?;
            return String::from_utf16(&name[..length])
                .map(Some)
                .map_err(io::Error::other);
        }
        Err(io::Error::other("too many Wintun device records"))
    }
}

fn owned_interface(session: &SessionId, id: Uuid) -> Result<Option<GUID>, AppError> {
    let guid = GUID::from_u128(id.as_u128());
    let mut luid = NET_LUID_LH::default();
    let lookup = unsafe { ConvertInterfaceGuidToLuid(&guid, &mut luid) };
    let device_name = Devices::wintun()
        .and_then(|devices| devices.name_for(id))
        .map_err(native_error)?;
    if device_name.is_none() && matches!(lookup, ERROR_NOT_FOUND | ERROR_FILE_NOT_FOUND) {
        return Ok(None);
    }
    if device_name.as_deref() != Some(adapter_alias(session).as_str()) {
        return Err(issue(ErrorCode::PermissionDenied, "tunAdapter", false));
    }
    status(lookup).map_err(native_error)?;
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: luid,
        ..Default::default()
    };
    status(unsafe { GetIfEntry2(&mut row) }).map_err(native_error)?;
    if interface_id(row.InterfaceGuid) != id || row.InterfaceAndOperStatusFlags._bitfield & 1 != 0 {
        return Err(issue(ErrorCode::PermissionDenied, "tunAdapter", false));
    }
    Ok(Some(guid))
}

impl AdapterDns for NativeDns {
    fn read(&mut self, session: &SessionId, id: Uuid) -> Result<Option<String>, AppError> {
        let Some(guid) = owned_interface(session, id)? else {
            return Ok(None);
        };
        let mut settings = DNS_INTERFACE_SETTINGS {
            Version: DNS_INTERFACE_SETTINGS_VERSION1,
            ..Default::default()
        };
        status(unsafe { GetInterfaceDnsSettings(guid, &mut settings) }).map_err(native_error)?;
        let value = unsafe { wide_string(settings.NameServer) };
        unsafe { FreeInterfaceDnsSettings(&mut settings) };
        value.map(Some).map_err(native_error)
    }

    fn write(&mut self, session: &SessionId, id: Uuid, dns: &str) -> Result<(), AppError> {
        let guid = owned_interface(session, id)?.ok_or_else(|| unavailable("tun"))?;
        let mut value = wide(dns);
        let settings = DNS_INTERFACE_SETTINGS {
            Version: DNS_INTERFACE_SETTINGS_VERSION1,
            Flags: u64::from(DNS_SETTING_NAMESERVER),
            NameServer: value.as_mut_ptr(),
            ..Default::default()
        };
        status(unsafe { SetInterfaceDnsSettings(guid, &settings) }).map_err(native_error)
    }
}
