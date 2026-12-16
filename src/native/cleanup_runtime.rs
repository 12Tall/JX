// Included for defer/errdefer and parallel groups. JX failures use
// resume_unwind to skip the Rust panic hook and report the first error once.
struct Failure(String);
thread_local! {
    static FAILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUTER_UNWIND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CLEANUP_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CALL_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fail(pos: &str, message: &str) -> ! {
    FAILING.set(true);
    std::panic::resume_unwind(Box::new(Failure(format!("{pos}: {message}"))))
}

fn output(pos: &str, line: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Err(error) = writeln!(std::io::stdout().lock(), "{line}") {
        fail(pos, &error.to_string());
    }
}

// A pending cleanup prevents a recursive return from using the trampoline.
// Fail while there is still stack to unwind the registered actions.
struct CallFrame(usize);
impl CallFrame {
    fn enter(pos: &str) -> Self {
        let depth = CALL_DEPTH.get();
        if depth >= 1024 {
            fail(pos, "call depth exceeded");
        }
        CALL_DEPTH.set(depth + 1);
        Self(depth)
    }
}
impl Drop for CallFrame {
    fn drop(&mut self) {
        CALL_DEPTH.set(self.0);
    }
}

struct Cleanup<F: FnOnce(bool)>(bool, Option<F>);
impl<F: FnOnce(bool)> Drop for Cleanup<F> {
    fn drop(&mut self) {
        // A Rust panic outside fail() must not let a secondary JX error
        // abort the process before the remaining groups are joined.
        let panicking = std::thread::panicking();
        let failing = FAILING.get() || (panicking && !OUTER_UNWIND.get());
        if failing {
            stop_unwinding();
        }
        if self.0 && !failing {
            return;
        }
        // A cleanup is a fresh call: its own successful scopes must not
        // run errdefer merely because an outer scope is unwinding.
        FAILING.set(false);
        let outer = OUTER_UNWIND.replace(panicking);
        let action = self.1.take().unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(failing)));
        OUTER_UNWIND.set(outer);
        if let Err(error) = result {
            if !failing {
                std::panic::resume_unwind(error);
            }
        }
        FAILING.set(failing);
    }
}

fn cleanup_call(pos: &str, f: impl FnOnce()) {
    struct Depth(usize);
    impl Drop for Depth {
        fn drop(&mut self) {
            CLEANUP_DEPTH.set(self.0);
        }
    }
    let depth = Depth(CLEANUP_DEPTH.get());
    if depth.0 >= 16 {
        fail(pos, "cleanup depth exceeded");
    }
    CLEANUP_DEPTH.set(depth.0 + 1);
    // Match the VM's fresh interpreter entry for a cleanup function, even
    // when unwinding the ordinary call-depth limit.
    let _caller = CallFrame(CALL_DEPTH.replace(1));
    f();
}

fn main() {
    if let Err(error) = std::panic::catch_unwind(program) {
        match error.downcast::<Failure>() {
            Ok(e) => {
                eprintln!("{}", e.0);
                std::process::exit(1);
            }
            Err(other) => std::panic::resume_unwind(other),
        }
    }
}
