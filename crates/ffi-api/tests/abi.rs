use nova_ffi::*;
use nova_testkit::DirServer;
use std::ffi::{CStr, CString};
use std::ptr;

fn take_error(p: *mut std::ffi::c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: produced by the library under test, freed right after copying.
    unsafe {
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        nova_string_free(p);
        s
    }
}

#[test]
fn abi_version_matches_header() {
    assert_eq!(nova_abi_version(), 2);
    let header = include_str!("../include/nova.h");
    assert!(header.contains("#define NOVA_ABI_VERSION 2"));
}

#[test]
fn downloads_through_the_c_api() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), vec![9u8; 200_000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("a.bin");
    let (url, dest_c) = (CString::new(server.url("a.bin")).unwrap(), CString::new(dest.to_str().unwrap()).unwrap());
    let mut err = ptr::null_mut();
    let core = nova_core_new(1);
    assert!(!core.is_null());
    // SAFETY: all pointers are live and valid for the call.
    let rc = unsafe { nova_download(core, url.as_ptr(), dest_c.as_ptr(), 4, ptr::null(), &mut err) };
    assert_eq!(rc, 0, "{}", take_error(err));
    assert_eq!(std::fs::read(&dest).unwrap().len(), 200_000);
    // SAFETY: freed exactly once.
    unsafe { nova_core_free(core) };
}

#[test]
fn null_and_invalid_arguments_are_rejected_not_dereferenced() {
    let core = nova_core_new(0);
    let url = CString::new("https://example.com/x").unwrap();
    let mut err = ptr::null_mut();
    // SAFETY: deliberately passes null pointers; the API must reject them.
    unsafe {
        assert_eq!(nova_download(ptr::null(), url.as_ptr(), url.as_ptr(), 1, ptr::null(), &mut err), 1);
        nova_string_free(err);
        assert_eq!(nova_download(core, ptr::null(), url.as_ptr(), 1, ptr::null(), ptr::null_mut()), 1);
        let bad = [0xffu8, 0xfe, 0];
        assert_eq!(nova_download(core, bad.as_ptr().cast(), url.as_ptr(), 1, ptr::null(), ptr::null_mut()), 1);
        nova_core_free(core);
        nova_core_free(ptr::null_mut()); // freeing null is a no-op
        nova_string_free(ptr::null_mut());
        nova_cancel_trigger(ptr::null());
    }
}

#[test]
fn private_hosts_are_blocked_unless_enabled() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), b"x").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let dest = CString::new(out.path().join("a.bin").to_str().unwrap()).unwrap();
    let url = CString::new(server.url("a.bin")).unwrap();
    let core = nova_core_new(0);
    let mut err = ptr::null_mut();
    // SAFETY: valid pointers.
    let rc = unsafe { nova_download(core, url.as_ptr(), dest.as_ptr(), 1, ptr::null(), &mut err) };
    assert_eq!(rc, 4, "{}", take_error(err));
    // SAFETY: freed once.
    unsafe { nova_core_free(core) };
}

#[test]
fn cancellation_is_reported_with_its_own_code() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), vec![1u8; 100_000]).unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let out = tempfile::tempdir().unwrap();
    let dest = CString::new(out.path().join("a.bin").to_str().unwrap()).unwrap();
    let url = CString::new(server.url("a.bin")).unwrap();
    let core = nova_core_new(1);
    let cancel = nova_cancel_new();
    // SAFETY: live handles.
    unsafe { nova_cancel_trigger(cancel) };
    let mut err = ptr::null_mut();
    // SAFETY: valid pointers.
    let rc = unsafe { nova_download(core, url.as_ptr(), dest.as_ptr(), 2, cancel, &mut err) };
    assert_eq!(rc, 2, "{}", take_error(err));
    assert!(!out.path().join("a.bin").exists());
    // SAFETY: each handle freed exactly once.
    unsafe {
        nova_cancel_free(cancel);
        nova_core_free(core);
    }
}
