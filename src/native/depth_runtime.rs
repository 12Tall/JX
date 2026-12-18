// Included by both strict-AOT runtimes. A logical call counts even in a
// program with no cleanup guards. Tail transitions do not call enter().
thread_local! {
    static CALL_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct CallFrame(usize);
impl CallFrame {
    fn enter(pos: &str) -> Self {
        let depth = CALL_DEPTH.get();
        if depth >= MAX_DEPTH {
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
