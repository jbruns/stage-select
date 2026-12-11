//! A DAT uploaded through the workbench is written to a scratch file as it arrives and imported from that, never held
//! whole (#490). A test binary of its own, so that its counting allocator sees no other test binary's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_server::{AuthSettings, Settings};

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let held = HELD.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(held, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::SeqCst);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Tens of thousands of machines, as a MAME ListXML has about 50,000.
const MACHINES: usize = 20_000;

/// The most memory an upload may hold, as a percentage of the ListXML's size: what the parsed DAT takes, and none of
/// the file.
const PERCENT: usize = 65;

#[test]
fn an_uploaded_dat_is_never_held_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let token = tmp.path().join("token");
    std::fs::write(&token, "a token\n").unwrap();
    let listxml = tmp.path().join("mame.xml");
    let size = stage_select_test_fixtures::write_large_listxml(&listxml, MACHINES) as usize;
    let service = stage_select_server::spawn(Settings {
        store: tmp.path().join("store"),
        auth: AuthSettings::default(),
        chdman: None,
        listen: "127.0.0.1:0".parse().unwrap(),
        token_file: Some(token),
        ui: None,
        clone_lists: None,
        hold_jobs: false,
        fetch_endpoints: None,
        romm_scan_timing: None,
        calibration_limits: None,
        notify_backoff: None,
        mount_points: None,
    })
    .unwrap();
    let boundary = "stage-select-test-boundary";
    let head = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"mame.xml\"\r\n\
         Content-Type: application/xml\r\n\r\n"
    );
    // Read from the file as it is sent, so that the client holds none of it either.
    let mut body = Cursor::new(head)
        .chain(std::fs::File::open(&listxml).unwrap())
        .chain(Cursor::new(format!("\r\n--{boundary}--\r\n")));

    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let response = ureq::post(format!("{}/api/v1/dat-revisions", service.url()))
        .header("Authorization", "Bearer a token")
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(ureq::SendBody::from_reader(&mut body))
        .unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;

    assert_eq!(response.status(), 201);
    assert!(
        peak < size / 100 * PERCENT,
        "{peak} bytes held at most while a {size}-byte ListXML was uploaded"
    );
}
