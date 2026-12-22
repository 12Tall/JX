//! Regular expressions for the Linux x86-64 graph heap.
#![no_std]
#![no_main]
#[path = "../../../compiler/host/pattern.rs"]
mod pattern;
include!("service_common.rs");
use alloc::borrow::Cow;

#[derive(Clone)]
enum Value<'a> {
    Null,
    Bool(bool),
    Int(i32),
    Text(Cow<'a, str>),
    Pattern(&'a pattern::Program),
    Handle(Result<u32>),
}

// Stream matches into the private heap as they are found. No separate tree
// holds every capture alive. Only the text of group zero is duplicated,
// so the "text" field and groups[0] each own one graph edge.
struct Matches<'a, 'm>(&'a mut Output<'m>);
impl Matches<'_, '_> {
    fn publish(&mut self, v: Value<'_>) -> Result<u32> {
        match v {
            Value::Null => Ok(0),
            Value::Int(n) => self.0.boxed(2, n as u64),
            Value::Text(s) => {
                let text = self.0.heap.string(s.as_bytes())?;
                self.0.boxed(5, text as u64)
            }
            Value::Handle(handle) => handle,
            _ => unreachable!(),
        }
    }
    fn program(&mut self, p: pattern::Program) -> Result<u32> {
        let node = self
            .0
            .heap
            .alloc(32 + size_of::<pattern::Program>(), self.0.meta[11])?;
        // The box payload is the stable identity. Keep graph scratch words
        // separate from the aligned, immutable program and its owned buffers.
        node.put(20, node.0);
        unsafe {
            ((node.0 as usize + 32) as *mut pattern::Program).write(p);
        }
        Ok(node.handle())
    }
}
impl<'a> pattern::Sink for Matches<'a, '_> {
    type Value = Value<'a>;
    fn text(v: &Self::Value) -> Option<&str> {
        if let Value::Text(s) = v {
            Some(s)
        } else {
            None
        }
    }
    fn pattern(v: &Self::Value) -> Option<&pattern::Program> {
        if let Value::Pattern(p) = v {
            Some(p)
        } else {
            None
        }
    }
    fn compiled(&mut self, p: pattern::Program) -> Self::Value {
        Value::Handle(self.program(p))
    }
    fn int(n: i32) -> Self::Value {
        Value::Int(n)
    }
    fn null() -> Self::Value {
        Value::Null
    }
    fn boolean(&mut self, b: bool) -> Self::Value {
        Value::Bool(b)
    }
    fn string(&mut self, s: &str) -> Self::Value {
        Value::Text(Cow::Owned(s.into()))
    }
    fn array(
        &mut self,
        items: impl IntoIterator<Item = Self::Value, IntoIter: ExactSizeIterator>,
    ) -> Self::Value {
        Value::Handle((|| {
            let values = items.into_iter();
            let (handle, ptr) = self.0.array(values.len(), false)?;
            for (i, v) in values.enumerate() {
                let value = self.publish(v)?;
                unsafe {
                    (ptr as *mut u32).add(i).write(value);
                }
            }
            Ok(handle)
        })())
    }
    fn record(&mut self, fields: [(&'static str, Self::Value); 5]) -> Self::Value {
        Value::Handle((|| {
            let mut entries = [("", 0); 5];
            for (slot, (name, v)) in entries.iter_mut().zip(fields) {
                *slot = (name, self.publish(v)?);
            }
            self.0.record(entries)
        })())
    }
}

// The production compiler emits the shared operation discriminant.
const _: () = {
    let mut i = 0;
    while i < pattern::OPS.len() {
        assert!(pattern::OPS[i].0 as usize == i);
        i += 1;
    }
};
fn arity(code: usize) -> usize {
    pattern::OPS[code].1
}
unsafe fn destroy(addr: usize) {
    unsafe {
        core::ptr::drop_in_place((addr + 32) as *mut pattern::Program);
    }
}
fn run(
    code: usize,
    args: &[Arg],
    pool: *const u8,
    out: &mut Output<'_>,
) -> core::result::Result<u64, String> {
    let mut input = [Value::Null, Value::Null, Value::Null];
    for (slot, a) in input.iter_mut().zip(args) {
        let arg = a.resolve(out.meta);
        *slot = match arg.kind {
            2 => Value::Text(Cow::Borrowed(unsafe { arg.text(pool)? })),
            13 => {
                Value::Pattern(unsafe { &*((arg.bits as usize + 32) as *const pattern::Program) })
            }
            _ => Value::Null,
        };
    }
    let mut sink = Matches(out);
    let v = pattern::OPS[code].0.run(&input[..args.len()], &mut sink)?;
    Ok(match v {
        Value::Bool(b) => b as u64,
        Value::Text(s) => sink.0.heap.string(s.as_bytes())? as u64,
        other => sink.publish(other)? as u64,
    })
}
