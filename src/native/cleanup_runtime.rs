// Included for defer/errdefer and parallel groups. JX failures use
// resume_unwind to skip the Rust panic hook and report the first error once.
struct Failure(String, String);

// Rust labels cannot cross a closure boundary. Relay only transfers
// that leave a protected region, after its cleanup guards have dropped.
enum Transfer<T> { Next, Return(T), Break, Continue }
fn protect<T>(body: impl FnOnce() -> Transfer<T>) -> Result<Transfer<T>, std::rc::Rc<str>> {
    let _groups = protect_groups();
    let saved = FAILING.get();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(value) => Ok(value),
        Err(error) => match error.downcast::<Failure>() {
            Ok(failure) => {
                FAILING.set(saved);
                Err(failure.1.into())
            }
            Err(other) => std::panic::resume_unwind(other),
        }
    }
}
thread_local! {
    static FAILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OUTER_UNWIND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CLEANUP_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn fail(pos: &str, message: &str) -> ! {
    FAILING.set(true);
    std::panic::resume_unwind(Box::new(Failure(pos.to_owned(), message.to_owned())))
}

fn output(pos: &str, line: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Err(error) = writeln!(std::io::stdout().lock(), "{line}") {
        fail(pos, &error.to_string());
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

fn main() -> std::process::ExitCode {
    if let Err(error) = std::panic::catch_unwind(program) {
        match error.downcast::<Failure>() {
            Ok(e) => {
                before_diagnostic();
                let mut message = String::with_capacity(e.1.len());
                for ch in e.1.chars() {
                    if ch.is_control() {
                        message.extend(ch.escape_default());
                    } else {
                        message.push(ch);
                    }
                }
                eprintln!("{}", report(&e.0, &message));
                std::process::exit(1);
            }
            Err(other) => std::panic::resume_unwind(other),
        }
    }
    exit_status()
}
