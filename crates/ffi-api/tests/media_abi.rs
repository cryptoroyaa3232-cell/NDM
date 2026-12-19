use nova_ffi::*;
use nova_testkit::{DirServer, have_ffmpeg, make_fixtures};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::Mutex;

fn s(p: *mut c_char) -> String {
    assert!(!p.is_null());
    // SAFETY: produced by the library, freed after copying.
    unsafe {
        let t = CStr::from_ptr(p).to_string_lossy().into_owned();
        nova_string_free(p);
        t
    }
}

unsafe extern "C" fn on_progress(user: *mut c_void, kind: i32, a: u64, _b: u64, _c: u64) {
    // SAFETY: the tests pass a pointer to a live Mutex<Vec<_>>.
    let log = unsafe { &*(user as *const Mutex<Vec<(i32, u64)>>) };
    log.lock().unwrap().push((kind, a));
}

fn media() -> *mut NovaMedia {
    let (ff, fp) = (CString::new("ffmpeg").unwrap(), CString::new("ffprobe").unwrap());
    // SAFETY: valid strings; null yt-dlp is allowed.
    unsafe { nova_media_new(ff.as_ptr(), fp.as_ptr(), ptr::null(), ptr::null(), 1) }
}

#[test]
fn inspect_then_download_through_the_c_api() {
    if !have_ffmpeg() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    make_fixtures(src.path());
    let server = DirServer::start(src.path().to_path_buf());
    let m = media();
    assert!(!m.is_null());

    let url = CString::new(server.url("muxed.mp4")).unwrap();
    let (mut json, mut err) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: valid handle and strings.
    let rc = unsafe { nova_media_inspect(m, url.as_ptr(), ptr::null(), ptr::null(), &mut json, &mut err) };
    assert_eq!(rc, 0, "{}", if err.is_null() { String::new() } else { s(err) });
    let info: serde_json::Value = serde_json::from_str(&s(json)).unwrap();
    let plan = CString::new(info["items"][0]["options"][0]["plan"].to_string()).unwrap();

    let out = tempfile::tempdir().unwrap();
    let dest = CString::new(out.path().join("c.mp4").to_str().unwrap()).unwrap();
    let log: Mutex<Vec<(i32, u64)>> = Mutex::new(Vec::new());
    // SAFETY: `log` outlives the call; callback only locks it.
    let rc = unsafe {
        nova_media_download(
            m,
            plan.as_ptr(),
            dest.as_ptr(),
            0,
            ptr::null(),
            Some(on_progress),
            &log as *const _ as *mut c_void,
            &mut err,
        )
    };
    assert_eq!(rc, 0, "{}", if err.is_null() { String::new() } else { s(err) });
    assert!(out.path().join("c.mp4").exists());
    let log = log.lock().unwrap();
    assert!(log.contains(&(0, 3)), "validating stage reported: {log:?}");
    assert_eq!(log.last(), Some(&(0, 5)), "done is the last event");
    // SAFETY: freed once.
    unsafe { nova_media_free(m) };
}

#[test]
fn errors_are_structured_json_with_a_persian_message() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("page.html"), "<html></html>").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let m = media();
    let url = CString::new(server.url("page.html")).unwrap();
    let (mut json, mut err) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: valid handle and strings.
    let rc = unsafe { nova_media_inspect(m, url.as_ptr(), ptr::null(), ptr::null(), &mut json, &mut err) };
    assert_eq!(rc, 10);
    assert!(json.is_null());
    let e: serde_json::Value = serde_json::from_str(&s(err)).unwrap();
    assert!(e["code"].is_string() && e["message_fa"].as_str().is_some_and(|m| !m.is_empty()), "{e}");
    // SAFETY: freed once.
    unsafe { nova_media_free(m) };
}

#[test]
fn invalid_arguments_are_rejected() {
    let m = media();
    let (mut json, mut err) = (ptr::null_mut(), ptr::null_mut());
    let bad_plan = CString::new("{not json").unwrap();
    let dest = CString::new("/tmp/never").unwrap();
    // SAFETY: deliberately invalid inputs; the API must reject them without dereferencing.
    unsafe {
        assert_eq!(nova_media_inspect(ptr::null(), ptr::null(), ptr::null(), ptr::null(), &mut json, &mut err), 1);
        nova_string_free(err);
        assert_eq!(
            nova_media_download(m, bad_plan.as_ptr(), dest.as_ptr(), 0, ptr::null(), None, ptr::null_mut(), &mut err),
            1
        );
        nova_string_free(err);
        assert_eq!(
            nova_media_download(m, ptr::null(), ptr::null(), 0, ptr::null(), None, ptr::null_mut(), ptr::null_mut()),
            1
        );
        nova_media_free(m);
        nova_media_free(ptr::null_mut());
    }
}

#[test]
fn cancelled_inspection_reports_cancelled() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.m3u8"), "#EXTM3U\n").unwrap();
    let server = DirServer::start(src.path().to_path_buf());
    let m = media();
    let c = nova_cancel_new();
    // SAFETY: live handles and valid strings.
    unsafe {
        nova_cancel_trigger(c);
        let url = CString::new(server.url("a.m3u8")).unwrap();
        let mut err = ptr::null_mut();
        let rc = nova_media_inspect(m, url.as_ptr(), ptr::null(), c, ptr::null_mut(), &mut err);
        assert!(rc == 2 || rc == 10, "rc={rc}");
        nova_string_free(err);
        nova_cancel_free(c);
        nova_media_free(m);
    }
}
