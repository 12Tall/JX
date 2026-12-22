struct Pages;
#[global_allocator]
static ALLOC: Pages = Pages;

unsafe impl GlobalAlloc for Pages {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() <= 4096 {
            if let Some(p) = map_pages(layout.size(), false) {
                return p as *mut u8;
            }
        }
        let msg = b"standard library allocation failed\n";
        unsafe {
            asm!("syscall",inlateout("rax")1usize=>_,in("rdi")2usize,in("rsi")msg.as_ptr(),in("rdx")msg.len(),lateout("rcx")_,lateout("r11")_,options(nostack));
            asm!("syscall",in("rax")60usize,in("rdi")1usize,options(noreturn));
        }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unmap(ptr as usize, layout.size());
    }
}

// The seed's prebuilt alloc::fmt references unwind hooks even with panic=abort.
// Neither hook can be reached in this image, whose panic handler traps.
#[unsafe(no_mangle)]
extern "C" fn rust_eh_personality() -> ! {
    unsafe { asm!("ud2", options(noreturn)) }
}
#[unsafe(no_mangle)]
extern "C" fn _Unwind_Resume() -> ! {
    unsafe { asm!("ud2", options(noreturn)) }
}
