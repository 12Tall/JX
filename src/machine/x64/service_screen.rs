//! Interactive std.tui for standalone Linux x86-64 programs. The generated
//! program has one foreground execution context and owns the terminal slot.
#![no_std]
#![no_main]
include!("service_common.rs");
#[path = "../../stdlib/tui/driver.rs"]
mod driver;
use driver::{Event, Input, Native, OPS, Response};
impl Output<'_> {
    fn integer(&mut self, n: i32) -> Result<u32> {
        self.boxed(2, n as u64)
    }
    fn text(&mut self, s: &str) -> Result<u32> {
        let t = self.heap.string(s.as_bytes())?;
        self.boxed(5, t as u64)
    }
    fn info(&mut self, active: bool, w: usize, h: usize, color: bool) -> Result<u64> {
        let fields = [
            ("interactive", self.boxed(1, active as u64)?),
            ("cols", self.integer(w as i32)?),
            ("rows", self.integer(h as i32)?),
            ("color", self.boxed(1, color as u64)?),
        ];
        Ok(self.record(fields)? as u64)
    }
    fn event(&mut self, e: Event, (w, h): (usize, usize)) -> Result<u64> {
        let fields = [
            ("kind", self.text(e.kind)?),
            ("key", self.text(&e.key)?),
            ("x", self.integer(e.x)?),
            ("y", self.integer(e.y)?),
            ("button", self.integer(e.button)?),
            ("cols", self.integer(w as i32)?),
            ("rows", self.integer(h as i32)?),
        ];
        Ok(self.record(fields)? as u64)
    }
}

fn arity(code: usize) -> usize {
    OPS[code].2
}
unsafe fn destroy(addr: usize) {
    unsafe {
        (*(addr as *mut Native)).close();
    }
}
fn run(
    code: usize,
    args: &[Arg],
    pool: *const u8,
    out: &mut Output<'_>,
) -> core::result::Result<u64, String> {
    // The emitter reserves a zeroed process slot and stores the initial
    // stack pointer there before entering the first module initializer.
    let state = unsafe { &mut *(out.meta[7] as *mut Native) };
    let (op, name, _) = OPS[code];

    let input = match args.first().map(|a| a.resolve(out.meta)) {
        Some(v) => match v.kind {
            0 => Input::Int(v.bits as i32),
            1 => Input::Bool(v.bits != 0),
            2 => Input::Text(unsafe { v.text(pool)? }),
            _ => Input::Invalid,
        },
        None => Input::Invalid,
    };
    let result = state
        .call(op, input, || {
            let (len, get) = args[1]
                .resolve(out.meta)
                .array(out.meta)
                .ok_or("expected row colors")?;
            driver::palette(len, |i| {
                let v = get(i);
                (v.kind == 0).then_some(v.bits as i32)
            })
        })
        .map_err(|e| alloc::format!("{name}: {e}"))?;
    Ok(match result {
        Response::Flag(b) => b as u64,
        Response::Count(n) => n as u64,
        Response::Info(active, w, h, color) => out.info(active, w, h, color)?,
        Response::Event(e, size) => out.event(e, size)?,
    })
}
