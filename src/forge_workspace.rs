use std::path::Path;

/// Create a fresh workspace using the access rules required by native Forge.
#[cfg(windows)]
pub fn create_private(path: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::process::Command;
    use std::ptr;

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit_handle: i32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateDirectoryW(path: *const u16, attributes: *const SecurityAttributes) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    let user = Command::new("whoami.exe")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .map_err(|e| format!("Query Windows user SID: {e}"))?;
    let line = String::from_utf8_lossy(&user.stdout);
    let sid = line
        .trim_end()
        .rsplit(',')
        .next()
        .unwrap_or("")
        .trim_matches('"');
    if !user.status.success()
        || !sid.starts_with("S-1-")
        || !sid[2..].bytes().all(|c| c.is_ascii_digit() || c == b'-')
    {
        return Err("Could not resolve current Windows user SID.".into());
    }
    let sddl: Vec<u16> = format!("O:{sid}D:P(A;OICI;FA;;;{sid})")
        .encode_utf16()
        .chain([0])
        .collect();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut descriptor = ptr::null_mut();
    // Both strings are nul-terminated and live through the calls. The Windows
    // allocator owns the converted descriptor until LocalFree below.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(format!(
                "Build private workspace descriptor: {}",
                std::io::Error::last_os_error()
            ));
        }
        let attributes = SecurityAttributes {
            length: size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit_handle: 0,
        };
        let success = CreateDirectoryW(wide.as_ptr(), &attributes);
        let error = std::io::Error::last_os_error();
        LocalFree(descriptor);
        if success == 0 {
            return Err(format!(
                "Create fresh private workspace {}: {error}",
                path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn create_private(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|error| format!("Create private workspace {}: {error}", path.display()))
}
