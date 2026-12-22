// Linux x86-64 helpers shared by the freestanding readers and comparator.
use core::arch::asm;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
#[unsafe(no_mangle)]
#[inline(never)]
unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, len: usize) -> *mut u8 {
    unsafe {
        core::arch::asm!("rep movsb",inout("rdi") dst=>_,inout("rsi") src=>_,inout("rcx") len=>_,options(nostack))
    };
    dst
}
#[unsafe(no_mangle)]
#[inline(never)]
unsafe extern "C" fn memset(dst: *mut u8, n: i32, len: usize) -> *mut u8 {
    unsafe {
        core::arch::asm!("rep stosb",inout("rdi") dst=>_,in("al") n as u8,inout("rcx") len=>_,options(nostack))
    };
    dst
}

fn map_pages(len: usize, low: bool) -> Option<usize> {
    let addr: usize;
    unsafe {
        // mmap(NULL, len, READ|WRITE, PRIVATE|ANONYMOUS[|32BIT], -1, 0)
        asm!("syscall",
             inlateout("rax") 9usize => addr,
             in("rdi") 0usize, in("rsi") len, in("rdx") 3usize,
             in("r10") if low {0x62usize} else {0x22usize},
             in("r8") usize::MAX, in("r9") 0usize,
             lateout("rcx") _, lateout("r11") _, options(nostack))
    }
    if addr == 0 || addr > isize::MAX as usize {
        None
    } else {
        Some(addr)
    }
}
fn unmap(addr: usize, len: usize) {
    unsafe {
        asm!("syscall",inlateout("rax")11usize=>_,in("rdi")addr,in("rsi")len,lateout("rcx") _,lateout("r11") _,options(nostack))
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        let d = unsafe { *a.add(i) as i32 - *b.add(i) as i32 };
        if d != 0 {
            return d;
        }
    }
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    unsafe { bcmp(a, b, n) }
}
