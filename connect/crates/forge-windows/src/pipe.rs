//! Local control for a single operator. Windows checks the caller's token
//! against a protected, user-only DACL at open. Before sending anything the
//! client also checks the owner of the connected pipe itself.
use crate::storage::{current_user_sid, directories, require_owner};
use std::{
    fs::File,
    io,
    os::windows::io::{AsHandle, AsRawHandle},
    path::Path,
    ptr,
};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx, SECURITY_ANONYMOUS,
    },
};

/// Hold the directory without delete sharing while its control listener is
/// alive. Drive aliases and alternate spellings must resolve to the same slot.
pub struct Address {
    _state: Vec<File>,
    name: String,
}

impl Address {
    /// Resolve even a status probe through the local directory checks. Never
    /// follow an untrusted UNC or reparse path just to test for existence.
    pub fn lookup(state: &Path, digest: &str) -> io::Result<Option<Self>> {
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let held = match directories(state) {
            Ok(held) => held,
            Err(e)
                if matches!(
                    e.raw_os_error().map(|code| code as u32),
                    Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let file = held.last().ok_or(io::ErrorKind::InvalidInput)?;
        require_owner(file.as_handle())?;
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the directory remains open and info is writable storage
        // for the exact FileIdInfo layout, including the full ReFS file ID.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let name = format!(
            r"\\.\pipe\meerkat-colony-v1-{:016x}-{:032x}-{digest}",
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier)
        );
        Ok(Some(Self { _state: held, name }))
    }

    fn instance(&self, first: bool) -> io::Result<NamedPipeServer> {
        let sid = current_user_sid()?;
        let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})\0")
            .encode_utf16()
            .collect();
        let mut descriptor = ptr::null_mut();
        // SAFETY: the descriptor string is NUL-terminated. The API writes
        // one LocalAlloc-owned pointer on success. Its size output is optional.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let mut options = ServerOptions::new();
        options
            .reject_remote_clients(true)
            .first_pipe_instance(first);
        // SAFETY: both attrs and the descriptor remain live through the
        // synchronous CreateNamedPipe call. Windows copies the descriptor.
        let result = unsafe {
            options.create_with_security_attributes_raw(&self.name, (&raw mut attrs).cast())
        };
        // SAFETY: the successful conversion returned this allocation once.
        unsafe { LocalFree(descriptor) };
        result
    }

    /// Claim an unused name. Only an existing listener can add instances.
    pub fn bind(self) -> io::Result<Listener> {
        let pending = self.instance(true)?;
        Ok(Listener {
            address: self,
            pending,
        })
    }

    /// Only an absent pipe is absence. Busy can be retried before sending.
    pub fn connect(&self) -> io::Result<Option<NamedPipeClient>> {
        let result = ClientOptions::new()
            .security_qos_flags(SECURITY_ANONYMOUS)
            .open(&self.name);
        match result {
            Ok(client) => {
                require_owner(client.as_handle())?;
                Ok(Some(client))
            }
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => Ok(None),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                Err(io::ErrorKind::WouldBlock.into())
            }
            Err(e) => Err(e),
        }
    }
}

pub struct Listener {
    address: Address,
    pending: NamedPipeServer,
}

impl Listener {
    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.pending.connect().await?;
        // Never relinquish the name between clients. A long-running request
        // and its stop waiter each retain their own connected pipe.
        let next = self.address.instance(false)?;
        Ok(std::mem::replace(&mut self.pending, next))
    }
}
