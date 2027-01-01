//! Local NT file storage. Query ownership and permissions on the handle that
//! will be used. New private directories grant inheritable access only to the
//! process user, so even an empty file is private from the moment it is made.
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GENERIC_EXECUTE, GENERIC_READ, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce, GetTokenInformation,
        INHERIT_ONLY_ACE, IsValidAcl, IsValidSid, NO_PROPAGATE_INHERIT_ACE, OBJECT_INHERIT_ACE,
        OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, GetDriveTypeW,
        GetFileInformationByHandle, GetFileType, GetFinalPathNameByHandleW,
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, READ_CONTROL,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Untrusted Windows file or directory",
    )
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Own a descriptor or string returned by the Windows security APIs.
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: Each successful conversion/query transfers one LocalAlloc
        // allocation to this owner. No interior pointer escapes its lifetime.
        unsafe { LocalFree(self.0) };
    }
}

/// # Safety
/// The SID and all its subauthorities must be live throughout the call.
unsafe fn sid_string(sid: PSID) -> io::Result<String> {
    // SAFETY: The caller supplies the SID within a live OS-owned descriptor or token buffer.
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return Err(denied());
    }
    let mut text = ptr::null_mut();
    // SAFETY: The SID is valid and text is a writable output pointer.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _text = Local(text.cast());
    // SAFETY: The successful conversion produces a NUL-terminated UTF-16
    // string that remains allocated until the conversion to String completes.
    unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(text, len)).map_err(|_| denied())
    }
}

/// The identity used to create state and the local control pipe.
pub fn current_user_sid() -> io::Result<String> {
    let mut raw = ptr::null_mut();
    // SAFETY: The pseudo-handle is valid in this process and raw is writable.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    // SAFETY: OpenProcessToken transferred an owned, closeable handle.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    #[repr(C)]
    struct User {
        token: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut user = User {
        token: TOKEN_USER::default(),
        sid: [0; SECURITY_MAX_SID_SIZE as usize],
    };
    let mut used = 0;
    // SAFETY: repr(C) puts TOKEN_USER first and provides aligned writable
    // space for the trailing SID. The token remains open for the query.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            (&raw mut user).cast(),
            size_of::<User>() as u32,
            &mut used,
        )
    })?;
    // SAFETY: The returned SID points into user, which has not moved.
    unsafe { sid_string(user.token.User.Sid) }
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Owner,
    PrivateFile,
    PrivateDirectory,
    Program,
}

fn permissions(handle: BorrowedHandle<'_>, access: Access) -> io::Result<()> {
    let mut owner = ptr::null_mut();
    let mut acl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    let mut flags = OWNER_SECURITY_INFORMATION;
    if access != Access::Owner {
        flags |= DACL_SECURITY_INFORMATION;
    }
    // SAFETY: The handle stays open. All requested outputs have local storage.
    // Both the owner and DACL refer into the same allocated security descriptor.
    let status = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            flags,
            &mut owner,
            ptr::null_mut(),
            if access == Access::Owner {
                ptr::null_mut()
            } else {
                &mut acl
            },
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor = Local(descriptor);
    let user = current_user_sid()?;
    let trusted = |sid: &str| {
        sid == user || (access == Access::Program && matches!(sid, "S-1-5-18" | "S-1-5-32-544"))
    };
    // SAFETY: The descriptor owns the returned owner SID throughout this call.
    if !trusted(&unsafe { sid_string(owner) }?) {
        return Err(denied());
    }
    if access == Access::Owner {
        return Ok(());
    }
    // A missing or null DACL allows unrestricted access.
    // SAFETY: The DACL comes from the live descriptor above.
    if acl.is_null() || unsafe { IsValidAcl(acl) } == 0 {
        return Err(denied());
    }
    // SAFETY: IsValidAcl succeeded. The helper borrows this descriptor only here.
    unsafe { verify_acl(acl, access, trusted) }
}

/// # Safety
/// `acl` must be a validated ACL within a live, immutable security descriptor.
unsafe fn verify_acl(
    acl: *const ACL,
    access: Access,
    trusted: impl Fn(&str) -> bool,
) -> io::Result<()> {
    let mut granted = false;
    let mut inheritable = false;
    // SAFETY: The caller validated the ACL and keeps it alive for the iteration.
    for index in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut raw = ptr::null_mut();
        // SAFETY: index is in bounds and raw is writable.
        check(unsafe { GetAce(acl, index, &mut raw) })?;
        // SAFETY: GetAce returned a DWORD-aligned ACE with a common header.
        let header = unsafe { *raw.cast::<ACE_HEADER>() };
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE => {}
            // Never guess the layout or effect of object/callback ACEs.
            _ => return Err(denied()),
        }
        if usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(denied());
        }
        // SAFETY: This is a validated ordinary allow ACE. SidStart is the
        // beginning of its variable-length SID, not a pointer to a copy.
        let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: Both fields are within this ACE and the validated SID is read in place.
        let (sid, mask) = unsafe { (sid_string((&raw mut (*ace).SidStart).cast())?, (*ace).Mask) };
        let flags = u32::from(header.AceFlags);
        if !trusted(&sid) {
            const READ_EXECUTE: u32 =
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE;
            if access != Access::Program || mask & !READ_EXECUTE != 0 {
                return Err(denied());
            }
        } else if mask != 0 {
            granted |= flags & INHERIT_ONLY_ACE == 0;
            // A direct child and its descendants must inherit the same
            // user-only permissions, including files made by other libraries.
            const INHERIT: u32 = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
            inheritable |=
                flags & (INHERIT | NO_PROPAGATE_INHERIT_ACE | INHERIT_ONLY_ACE) == INHERIT;
        }
    }
    if (!granted && access != Access::Program)
        || (access == Access::PrivateDirectory && !inheritable)
    {
        return Err(denied());
    }
    Ok(())
}

pub(crate) fn require_owner(handle: BorrowedHandle<'_>) -> io::Result<()> {
    permissions(handle, Access::Owner)
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    units.push(0);
    Ok(units)
}

fn local_path(path: &Path) -> io::Result<()> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(denied());
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return Err(denied());
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(denied());
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return Err(denied());
        };
        if name.encode_wide().any(|c| matches!(c, 0 | 47 | 58))
            || matches!(name.encode_wide().last(), Some(32 | 46))
        {
            return Err(denied());
        }
    }
    let drive = [u16::from(letter), 58, 92, 0];
    // SAFETY: drive is a NUL-terminated DOS drive root.
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6) {
        return Err(denied());
    }
    Ok(())
}

fn check_kind(file: &File, directory: bool) -> io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The borrowed file remains open and info has the required layout.
    unsafe {
        if GetFileType(file.as_raw_handle()) != FILE_TYPE_DISK {
            return Err(denied());
        }
        check(GetFileInformationByHandle(file.as_raw_handle(), &mut info))?;
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(denied());
    }
    Ok(())
}

fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: buffer is writable for the supplied count of UTF-16 units.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buffer.len() {
            let path = PathBuf::from(OsString::from_wide(&buffer[..n]));
            local_path(&path)?;
            return Ok(path);
        }
        if n > 32768 {
            return Err(denied());
        }
        buffer.resize(n + 1, 0);
    }
}

// Open each ancestor from the drive root down without following the last
// component. Keep each directory open without delete sharing until the leaf
// has been opened and checked, so a rename cannot redirect a subsequent open.
pub(crate) fn directories(path: &Path) -> io::Result<Vec<File>> {
    local_path(path)?;
    let mut dirs = Vec::new();
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let dir = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(part)?;
        check_kind(&dir, true)?;
        dirs.push(dir);
    }
    Ok(dirs)
}

/// Pin the full path to a private directory. The last handle is the directory itself.
pub fn private_directory(path: &Path) -> io::Result<Vec<File>> {
    let dirs = directories(path)?;
    permissions(
        dirs.last().ok_or_else(denied)?.as_handle(),
        Access::PrivateDirectory,
    )?;
    Ok(dirs)
}

fn parent(path: &Path) -> io::Result<&Path> {
    local_path(path)?;
    path.parent().ok_or_else(denied)
}

pub fn verify_private_dir(path: &Path) -> io::Result<()> {
    private_directory(path).map(drop)
}

pub fn private_dir_path(file: &File) -> io::Result<PathBuf> {
    check_kind(file, true)?;
    permissions(file.as_handle(), Access::PrivateDirectory)?;
    final_path(file)
}

pub fn verify_private_file(file: &File) -> io::Result<()> {
    check_kind(file, false)?;
    final_path(file)?;
    permissions(file.as_handle(), Access::PrivateFile)
}

fn descriptor_from_sddl(value: &str) -> io::Result<Local> {
    let sddl: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: sddl is NUL terminated. The optional size output is unused.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    })?;
    Ok(Local(descriptor))
}

/// Create exactly one directory with a protected, inheritable user-only ACL.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let _parents = directories(parent(path)?)?;
    let user = current_user_sid()?;
    let descriptor = descriptor_from_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})"))?;
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let name = wide(path)?;
    // SAFETY: name and the descriptor backing attrs outlive the synchronous call.
    check(unsafe { CreateDirectoryW(name.as_ptr(), &attrs) })?;
    verify_private_dir(path)
}

/// Preserve the caller's sharing and create-new semantics. Truncating an
/// existing file is only safe via set_len after this function has succeeded.
pub fn open_private_file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let _parents = private_directory(parent(path)?)?;
    let file = options
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify_private_file(&file)?;
    Ok(file)
}

fn regular_file(path: &Path) -> io::Result<(File, Vec<File>)> {
    let parents = directories(parent(path)?)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    check_kind(&file, false)?;
    final_path(&file)?;
    Ok((file, parents))
}

/// Read public content through a local, unredirected, single-link file.
pub fn open_regular_file(path: &Path) -> io::Result<File> {
    regular_file(path).map(|(file, _)| file)
}

/// Deny writing and deletion while the caller reads the executable.
pub fn trusted_executable(path: &Path) -> io::Result<File> {
    trusted_executable_with_parents(path).map(|(file, _)| file)
}

/// Retain both the file and its parents through a path-based process launch.
pub fn trusted_executable_with_parents(path: &Path) -> io::Result<(File, Vec<File>)> {
    let (file, parents) = regular_file(path)?;
    permissions(file.as_handle(), Access::Program)?;
    Ok((file, parents))
}

fn publish(source: &Path, dest: &Path, directory: bool, replace: bool) -> io::Result<()> {
    let root = parent(source)?;
    let target = parent(dest)?;
    if source == dest {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let parents = private_directory(root)?;
    // A temporary directory can be returned with a verbatim prefix while its
    // destination uses a regular drive path. Keep both names pinned if so.
    let _target_parents = if root == target {
        None
    } else {
        let dirs = private_directory(target)?;
        if final_path(parents.last().ok_or_else(denied)?)?
            != final_path(dirs.last().ok_or_else(denied)?)?
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Some(dirs)
    };
    if directory {
        verify_private_dir(source)?;
    } else {
        open_private_file(source, File::options().read(true))?;
        if replace {
            match open_private_file(dest, File::options().read(true)) {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
    }
    let old = wide(source)?;
    let new = wide(dest)?;
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    // SAFETY: Both NUL-terminated paths remain live for the call. Neither
    // cross-volume copy nor delayed operations are allowed.
    check(unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), flags) })
}

/// Publish an already flushed file under the same private parent. The caller
/// serializes competing writers when replacing an existing destination.
pub fn publish_file(source: &Path, dest: &Path, replace: bool) -> io::Result<()> {
    publish(source, dest, false, replace)
}

/// Publish a complete directory without replacing an existing entry.
pub fn publish_directory(source: &Path, dest: &Path) -> io::Result<()> {
    publish(source, dest, true, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, time::SystemTime};
    use windows_sys::Win32::Security::GetSecurityDescriptorDacl;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> io::Result<Self> {
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            let path =
                std::env::temp_dir().join(format!("forge-store-{}-{stamp}", std::process::id()));
            create_private_dir(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn user_only_state_inherits_and_create_new_never_replaces() -> io::Result<()> {
        let tmp = Scratch::new()?;
        assert!(current_user_sid()?.starts_with("S-1-"));
        let root = tmp.0.canonicalize()?;
        let dirs = private_directory(&root)?;
        assert_eq!(private_dir_path(dirs.last().ok_or_else(denied)?)?, root);
        let child = root.join("child");
        fs::create_dir(&child)?;
        verify_private_dir(&child)?;
        let file = child.join("record");
        let mut first = open_private_file(&file, File::options().write(true).create_new(true))?;
        first.write_all(b"one")?;
        drop(first);
        assert_eq!(
            open_private_file(&file, File::options().write(true).create_new(true))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let existing = open_private_file(
            &file,
            File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(FILE_SHARE_READ),
        )?;
        assert_eq!(existing.metadata()?.len(), 3);
        assert!(File::options().write(true).open(&file).is_err());
        drop(existing);
        assert_eq!(fs::read(&file)?, b"one");
        Ok(())
    }

    #[test]
    fn reject_aliases_and_pin_program_against_writes_and_deletion() -> io::Result<()> {
        let tmp = Scratch::new()?;
        let path = tmp.0.join("tool.exe");
        fs::write(&path, b"fixture")?;
        let pin = trusted_executable(&path)?;
        assert!(File::options().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        drop(pin);
        fs::hard_link(&path, tmp.0.join("alias"))?;
        assert!(verify_private_file(&File::open(&path)?).is_err());
        assert!(trusted_executable(&path).is_err());
        for bad in [
            "tool.exe:stream",
            "tool.exe::$DATA",
            "..\\tool.exe",
            "tool.exe.",
            "tool.exe ",
        ] {
            assert!(local_path(&tmp.0.join(bad)).is_err());
        }
        assert!(local_path(Path::new(r"\\server\share\tool.exe")).is_err());
        assert!(local_path(Path::new(r"\\.\pipe\tool.exe")).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires permission to create Windows directory symlinks"]
    fn rejects_reparse_points_at_leaf_or_ancestor() -> io::Result<()> {
        let tmp = Scratch::new()?;
        let real = tmp.0.join("real");
        create_private_dir(&real)?;
        fs::write(real.join("child"), b"fixture")?;
        let alias = tmp.0.join("alias");
        // If creation fails, this run provides no evidence of rejection.
        std::os::windows::fs::symlink_dir(&real, &alias)?;
        assert!(verify_private_dir(&alias).is_err());
        assert!(open_private_file(&alias.join("child"), File::options().read(true)).is_err());
        assert!(trusted_executable(&alias.join("child")).is_err());
        fs::remove_dir(&alias)?;
        Ok(())
    }

    #[test]
    fn pins_hold_the_directory_and_ancestors_against_rename() -> io::Result<()> {
        let tmp = Scratch::new()?;
        let parent = tmp.0.join("parent");
        let child = parent.join("child");
        let other = tmp.0.join("other");
        create_private_dir(&parent)?;
        create_private_dir(&child)?;
        let pins = private_directory(&child)?;
        assert!(fs::rename(&child, &other).is_err());
        assert!(fs::rename(&parent, &other).is_err());
        drop(pins);
        fs::rename(&parent, &other)?;
        Ok(())
    }

    #[test]
    fn publication_is_local_and_no_replace_is_enforced() -> io::Result<()> {
        let tmp = Scratch::new()?;
        let pending = tmp.0.join("pending");
        let live = tmp.0.join("live");
        create_private_dir(&pending)?;
        publish_directory(&pending.canonicalize()?, &live)?;
        create_private_dir(&pending)?;
        assert!(publish_directory(&pending, &live).is_err());
        let first = live.join("entry");
        let second = live.join("staged");
        fs::write(&first, b"before")?;
        fs::write(&second, b"after")?;
        assert!(publish_file(&second, &pending.join("entry"), false).is_err());
        assert!(publish_file(&second, &first, false).is_err());
        assert_eq!(fs::read(&first)?, b"before");
        publish_file(&second, &first, true)?;
        assert_eq!(fs::read(&first)?, b"after");
        Ok(())
    }

    #[test]
    fn directory_permissions_must_propagate_to_both_files_and_directories() -> io::Result<()> {
        let user = current_user_sid()?;
        for flags in ["", "OI", "CI", "OICINP", "OICIIO", "OICI"] {
            let sd = descriptor_from_sddl(&format!(
                "O:{user}D:P(A;;FA;;;{user})(A;{flags};FA;;;{user})"
            ))?;
            inspect_acl(&sd, |acl| {
                // SAFETY: inspect_acl keeps the validated descriptor alive through the call.
                let result = unsafe { verify_acl(acl, Access::PrivateDirectory, |s| s == user) };
                assert_eq!(result.is_ok(), flags == "OICI", "{flags}");
            })?;
        }
        Ok(())
    }

    fn inspect_acl(sd: &Local, check_acl: impl FnOnce(*mut ACL)) -> io::Result<()> {
        let mut acl = ptr::null_mut();
        let mut present = 0;
        let mut defaulted = 0;
        // SAFETY: sd owns the descriptor and the three out parameters are writable.
        check(unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut acl, &mut defaulted) })?;
        assert_ne!(present, 0);
        assert!(!acl.is_null());
        // SAFETY: The DACL comes from the valid converted descriptor held by sd.
        assert_ne!(unsafe { IsValidAcl(acl) }, 0);
        check_acl(acl);
        Ok(())
    }

    #[test]
    fn only_programs_allow_read_execute_by_others() -> io::Result<()> {
        let user = current_user_sid()?;
        for (other, readonly) in [
            ("(A;;FRFX;;;WD)", true),
            ("(A;;FW;;;WD)", false),
            ("(A;;WD;;;WD)", false),
            ("(A;;WO;;;WD)", false),
            ("(A;;SD;;;WD)", false),
            ("(A;OIIO;FA;;;WD)", false),
        ] {
            let sd = descriptor_from_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user}){other}"))?;
            inspect_acl(&sd, |acl| {
                for access in [
                    Access::PrivateFile,
                    Access::PrivateDirectory,
                    Access::Program,
                ] {
                    // SAFETY: inspect_acl keeps the validated descriptor alive through the call.
                    let result = unsafe { verify_acl(acl, access, |s| s == user) };
                    assert_eq!(
                        result.is_ok(),
                        access == Access::Program && readonly,
                        "{other}"
                    );
                }
            })?;
        }
        Ok(())
    }
}
