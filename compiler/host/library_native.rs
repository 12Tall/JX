include!("library_abi.rs");
use alloc::string::String;

// The caller passes the last argument at the top of the JX stack. On error
// discard partial results and publish only the untagged message for !raise.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(
    code: usize,
    stack: *const u64,
    cursor: *mut usize,
    bounds: *mut Bounds,
) -> Reply {
    let mut args = [0; 6];
    let args = &mut args[..arity(code)];
    for (i, v) in args.iter_mut().rev().enumerate() {
        *v = unsafe { stack.add(i).read() };
    }
    let start = unsafe { *cursor }.next_multiple_of(8);
    let mut arena = Arena {
        next: start,
        bounds: unsafe { &mut *bounds },
    };
    let reply = match run(code, args, &mut arena) {
        Ok(value) => Reply { value, error: 0 },
        Err(msg) => {
            arena.next = start;
            Reply {
                value: arena.string(msg.as_bytes()) as u32 as u64,
                error: 1,
            }
        }
    };
    unsafe { *cursor = arena.next };
    reply
}
