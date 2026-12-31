use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use potoo_c0_interpreter::{CheckOptions, RunOptions, RuntimeHost, Source, parse};

struct CountingAllocator;
static TRACK: AtomicBool = AtomicBool::new(false);
static BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK.load(Ordering::Relaxed) {
            BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct QuietHost;

impl RuntimeHost for QuietHost {
    fn write(&mut self, _: &[u8]) -> std::io::Result<()> {
        Ok(())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn repeated_block_declarations_do_not_allocate_temporary_name_lists() {
    let source = "int main() { int i=0; int total=0; while(i<1000) { int x=total+1; total=x; i=i+1; } return total; }";
    let parsed = parse([Source::new("<source>", source)], &[], &mut ()).unwrap();
    let checked = parsed.check(CheckOptions::default()).unwrap();
    TRACK.store(true, Ordering::Relaxed);
    let result = checked.run(&mut QuietHost, RunOptions::default());
    TRACK.store(false, Ordering::Relaxed);
    let allocated = BYTES.load(Ordering::Relaxed);
    assert_eq!(result.unwrap(), 1000);
    assert!(
        allocated < 270_000,
        "repeated blocks allocated {allocated} bytes"
    );
}
