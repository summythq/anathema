//! The editor streams file data: what it holds in memory does not grow with the size of the files. This test binary
//! counts every allocation, so it holds nothing but this test.
#![cfg(unix)]

mod apfs_edit_common;
use apfs_edit_common::*;

use anathema_media::apfs_edit::dev::Fault;
use anathema_media::apfs_edit::fs::Attrs;
use anathema_media::apfs_edit::{transaction, DATA_IN_FLIGHT_MAX};
use anathema_media::apfs_write::MemTree;
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        PEAK.fetch_max(NOW.fetch_add(l.size(), SeqCst) + l.size(), SeqCst);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), SeqCst);
        System.dealloc(p, l)
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn memory_does_not_grow_with_the_data() {
    let t = tmpdir("memory");
    let img = t.0.join("m.img");
    let mut tree = MemTree::new(T0);
    build(&img, 1 << 17, &mut tree);
    let len: u64 = 4 * DATA_IN_FLIGHT_MAX as u64;
    let before = NOW.load(SeqCst);
    PEAK.store(before, SeqCst);
    transaction(img.to_str().unwrap(), "Data", false, Fault::default(), &mut |ed| {
        ed.put_from("/one", len, &mut std::io::repeat(7).take(len), Attrs::default())?;
        for i in 0..16 {
            ed.put_from(&format!("/f{i}"), len / 32, &mut std::io::repeat(i).take(len / 32), Attrs::default())?;
        }
        Ok(())
    })
    .unwrap();
    let held = PEAK.load(SeqCst) - before;
    eprintln!("peak {held} bytes held for {} bytes of new data", len + len / 2);
    assert!(held <= DATA_IN_FLIGHT_MAX, "{held} bytes held");
    apfsck(&img);
}
