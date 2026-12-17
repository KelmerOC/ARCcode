use std::collections::BTreeMap;
use std::sync::RwLock;

/// Windows Credential Manager enforces ~2,560 bytes per credential blob.
/// We cap individual entries at 2,500 UTF-8 bytes so one key never overflows.
pub const MAX_CREDENTIAL_SECRET_BYTES: usize = 2500;

pub trait VaultBackend: Send + Sync {
    fn store(&self, target: &str, username: &str, secret: &str) -> Result<(), String>;
    fn read(&self, target: &str) -> Result<Option<String>, String>;
    fn delete(&self, target: &str) -> Result<bool, String>;
    #[allow(dead_code)]
    fn list_targets(&self, prefix: &str) -> Result<Vec<String>, String>;
}

pub fn validate_secret_size(secret: &str) -> Result<(), String> {
    if secret.is_empty() {
        return Err("La clave API no puede estar vacia.".to_owned());
    }
    if secret.len() > MAX_CREDENTIAL_SECRET_BYTES {
        return Err(format!(
            "El secreto supera el limite de Windows Credential Manager ({} > {} bytes).",
            secret.len(),
            MAX_CREDENTIAL_SECRET_BYTES
        ));
    }
    Ok(())
}

pub fn key_target(scope: &str, provider_id: &str, key_id: &str) -> String {
    format!("ARCapp/ArcCode/{scope}/provider/{provider_id}/{key_id}")
}

pub fn local_token_target(scope: &str) -> String {
    format!("ARCapp/ArcCode/{scope}/router/local-token")
}

#[derive(Debug, Default)]
pub struct MemoryVault {
    entries: RwLock<BTreeMap<String, String>>,
}

impl MemoryVault {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::default()
    }
}

impl VaultBackend for MemoryVault {
    fn store(&self, target: &str, _username: &str, secret: &str) -> Result<(), String> {
        validate_secret_size(secret)?;
        let mut guard = self.entries.write().map_err(|_| "vault lock poisoned".to_owned())?;
        guard.insert(target.to_owned(), secret.to_owned());
        Ok(())
    }

    fn read(&self, target: &str) -> Result<Option<String>, String> {
        let guard = self.entries.read().map_err(|_| "vault lock poisoned".to_owned())?;
        Ok(guard.get(target).cloned())
    }

    fn delete(&self, target: &str) -> Result<bool, String> {
        let mut guard = self.entries.write().map_err(|_| "vault lock poisoned".to_owned())?;
        Ok(guard.remove(target).is_some())
    }

    fn list_targets(&self, prefix: &str) -> Result<Vec<String>, String> {
        let guard = self.entries.read().map_err(|_| "vault lock poisoned".to_owned())?;
        Ok(guard
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }
}

#[cfg(windows)]
pub struct WindowsCredentialVault;

#[cfg(windows)]
impl WindowsCredentialVault {
    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[allow(dead_code)]
    fn from_wide_ptr(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        unsafe {
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }
}

#[cfg(windows)]
impl VaultBackend for WindowsCredentialVault {
    fn store(&self, target: &str, username: &str, secret: &str) -> Result<(), String> {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };

        validate_secret_size(secret)?;
        let mut target_w = Self::to_wide(target);
        let mut user_w = Self::to_wide(username);
        let mut comment_w = Self::to_wide("ARCapp ArcCode isolated API credential");
        let mut blob = secret.as_bytes().to_vec();

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target_w.as_mut_ptr(),
            Comment: comment_w.as_mut_ptr(),
            LastWritten: unsafe { std::mem::zeroed() },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: std::ptr::null_mut(),
            UserName: user_w.as_mut_ptr(),
        };

        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "CredWriteW fallo al guardar en Windows Credential Manager (codigo {err})."
            ));
        }
        Ok(())
    }

    fn read(&self, target: &str) -> Result<Option<String>, String> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
        };

        let target_w = Self::to_wide(target);
        let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(format!(
                "CredReadW fallo al leer de Windows Credential Manager (codigo {err})."
            ));
        }
        if cred_ptr.is_null() {
            return Ok(None);
        }
        let secret = unsafe {
            let cred = &*cred_ptr;
            let bytes = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
            };
            String::from_utf8(bytes.to_vec())
                .map_err(|_| "La credencial almacenada no es UTF-8 valido.".to_owned())
        };
        unsafe {
            CredFree(cred_ptr as *const core::ffi::c_void);
        }
        secret.map(Some)
    }

    fn delete(&self, target: &str) -> Result<bool, String> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};

        let target_w = Self::to_wide(target);
        let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(false);
            }
            return Err(format!(
                "CredDeleteW fallo al eliminar de Windows Credential Manager (codigo {err})."
            ));
        }
        Ok(true)
    }

    fn list_targets(&self, prefix: &str) -> Result<Vec<String>, String> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredEnumerateW, CredFree,
        };

        let filter_pattern = format!("{prefix}*");
        let filter_w = Self::to_wide(&filter_pattern);
        let mut count: u32 = 0;
        let mut creds_ptr: *mut *mut CREDENTIALW = std::ptr::null_mut();
        let ok = unsafe { CredEnumerateW(filter_w.as_ptr(), 0, &mut count, &mut creds_ptr) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(Vec::new());
            }
            return Err(format!(
                "CredEnumerateW fallo al enumerar Windows Credential Manager (codigo {err})."
            ));
        }
        let mut out = Vec::new();
        if !creds_ptr.is_null() {
            unsafe {
                let slice = std::slice::from_raw_parts(creds_ptr, count as usize);
                for &item in slice {
                    if !item.is_null() && (*item).Type == CRED_TYPE_GENERIC {
                        let name = Self::from_wide_ptr((*item).TargetName);
                        if name.starts_with(prefix) {
                            out.push(name);
                        }
                    }
                }
                CredFree(creds_ptr as *const core::ffi::c_void);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }
}

pub fn default_vault() -> Box<dyn VaultBackend> {
    #[cfg(windows)]
    {
        Box::new(WindowsCredentialVault)
    }
    #[cfg(not(windows))]
    {
        Box::new(MemoryVault::new())
    }
}
