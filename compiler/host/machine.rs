//! Executor for the line-oriented JXB1 format. No JX source parser.
use super::{
    Result, services,
    value::{
        V::{self, *},
        array, object, text,
    },
};
use std::collections::HashMap;

struct Op<'a> {
    name: &'a str,
    key: &'a str,
    n: usize,
    literal: Option<V>,
}

fn decode(s: &str) -> Result<V> {
    let mut t = String::new();
    let mut input = s.chars();
    while let Some(ch) = input.next() {
        t.push(if ch != '\\' {
            ch
        } else {
            match input.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('\\') => '\\',
                _ => return Err("invalid escape".into()),
            }
        })
    }
    Ok(text(t))
}
fn count(s: &str) -> Result<usize> {
    s.parse::<usize>()
        .ok()
        .filter(|n| *n <= 16777216)
        .ok_or_else(|| "invalid bytecode operand".into())
}
impl<'a> Op<'a> {
    fn parse(line: &'a str) -> Result<Self> {
        let (name, mut key) = line.split_once(' ').unwrap_or((line, ""));
        let mut n = 0;
        let literal = match name {
            "number" => Some(if key.contains(['.', 'e']) {
                Float(key.parse().map_err(|_| "invalid number")?)
            } else {
                let v = key.parse::<i64>().map_err(|_| "invalid integer")?;
                i32::try_from(v).map(Int).unwrap_or(Long(v))
            }),
            "bits" => Some(Int(key.parse::<u32>().map_err(|_| "invalid bits")? as i32)),
            "text" => Some(decode(key)?),
            "true" | "false" => Some(Bool(name == "true")),
            "null" => Some(Null),
            "call" | "method" => {
                let (target, argc) = key.split_once(' ').ok_or("invalid call")?;
                n = count(argc)?;
                key = target;
                None
            }
            "array" | "print" | "join" | "local" | "store" | "arg" | "has" | "jump" | "unless" => {
                n = count(key)?;
                None
            }
            "global" | "publish" | "get" | "put" | "bin" | "un" | "new" | "guard"
                if !key.is_empty() =>
            {
                None
            }
            "drop" | "dup" | "dup2" | "ret" | "items" | "self" | "at" | "set" | "unpack"
                if key.is_empty() =>
            {
                None
            }
            _ => return Err(format!("invalid instruction '{name}'")),
        };
        Ok(Self {
            name,
            key,
            n,
            literal,
        })
    }
}

struct Function<'a> {
    name: &'a str,
    result: &'a str,
    required: usize,
    total: usize,
    code: Vec<Op<'a>>,
}

pub struct Program<'a>(HashMap<&'a str, Function<'a>>);

impl Function<'_> {
    // Check each reachable instruction once. A join must have the same
    // operand stack depth on all incoming edges, including loop backedges.
    fn verify(&self) -> Result<()> {
        let mut depths = vec![None; self.code.len()];
        let mut work = vec![(0, 0usize)];
        while let Some((pc, before)) = work.pop() {
            if let Some(prior) = depths[pc] {
                if before != prior {
                    return Err(format!("inconsistent stack in {} at {pc}", self.name));
                }
                continue;
            }
            depths[pc] = Some(before);
            let op = &self.code[pc];
            let (consume, produce) = match op.name {
                "ret" => {
                    if before != 1 {
                        return Err(format!("unbalanced return in {}", self.name));
                    }
                    continue;
                }
                "jump" | "new" => (0, 0),
                "drop" | "unless" | "store" | "publish" => (1, 0),
                "get" | "items" | "un" | "guard" => (1, 1),
                "dup" | "unpack" => (1, 2),
                "dup2" => (2, 4),
                "put" => (2, 0),
                "set" => (3, 0),
                "bin" | "at" => (2, 1),
                "call" | "array" | "join" => (op.n, 1),
                "method" => (op.n + 1, 1),
                "print" => (op.n, 0),
                _ => (0, 1),
            };
            let after = before
                .checked_sub(consume)
                .ok_or_else(|| format!("stack underflow in {} at {pc}", self.name))?
                + produce;
            if matches!(op.name, "jump" | "unless") {
                work.push((op.n, after))
            }
            if op.name != "jump" {
                work.push((pc + 1, after))
            }
        }
        Ok(())
    }
}

impl<'a> Program<'a> {
    pub fn load(input: &'a str) -> Result<Self> {
        let mut lines = input.split_terminator('\n').peekable();
        if lines.next() != Some("JXB1") {
            return Err("expected JXB1 image".into());
        }
        let mut functions = HashMap::new();
        while let Some(header) = lines.next() {
            let mut words = header.split(' ');
            if words.next() != Some("fn") {
                return Err("expected function".into());
            }
            let name = words.next().ok_or("expected name")?;
            let required = count(words.next().ok_or("expected arity")?)?;
            let total = count(words.next().ok_or("expected arity")?)?;
            let result = words.next().unwrap_or("");
            if name.is_empty() || required > total || words.next().is_some() {
                return Err("invalid signature".into());
            }
            let mut code = vec![];
            while lines.peek().is_some_and(|s| !s.starts_with("fn ")) {
                code.push(Op::parse(lines.next().unwrap())?);
            }
            if code.last().is_none_or(|op| op.name != "ret") {
                return Err(format!("unterminated function {name}"));
            }
            if functions
                .insert(
                    name,
                    Function {
                        name,
                        result,
                        required,
                        total,
                        code,
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate function {name}"));
            }
        }
        let p = Self(functions);
        p.lookup("entry", 0)?;
        for f in p.0.values() {
            for op in &f.code {
                if matches!(op.name, "jump" | "unless") && op.n >= f.code.len() {
                    return Err(format!("invalid jump in {}", f.name));
                }
                if op.name == "call" && !op.key.starts_with('@') {
                    p.lookup(op.key, op.n)?;
                }
            }
            f.verify()?;
        }
        Ok(p)
    }
    fn lookup(&self, name: &str, n: usize) -> Result<&Function<'a>> {
        let f = self
            .0
            .get(name)
            .ok_or_else(|| format!("unknown function {name}"))?;
        if !(f.required..=f.total).contains(&n) {
            return Err(format!("wrong argument count for '{name}'"));
        }
        Ok(f)
    }
}

struct Frame<'a> {
    function: &'a Function<'a>,
    pc: usize,
    receiver: V,
    // Apply a relational operator to compareTo's result after the call,
    // including when the callee tail-calls another method.
    order: Option<&'a str>,
    args: Vec<V>,
    locals: Vec<V>,
    stack: Vec<V>,
}

impl<'a> Frame<'a> {
    fn new(function: &'a Function<'a>, receiver: V, args: Vec<V>) -> Self {
        Self {
            function,
            pc: 0,
            receiver,
            order: None,
            args,
            locals: vec![],
            stack: vec![],
        }
    }
    fn pop(&mut self) -> Result<V> {
        self.stack.pop().ok_or_else(|| "empty operand stack".into())
    }
    fn take(&mut self, n: usize) -> Result<Vec<V>> {
        let start = self
            .stack
            .len()
            .checked_sub(n)
            .ok_or("operand stack underflow")?;
        Ok(self.stack.split_off(start))
    }
}

impl Program<'_> {
    pub fn run(&self) -> Result<()> {
        let mut globals = HashMap::<&str, V>::new();
        let mut frames = Vec::<Frame>::new();
        let mut f = Frame::new(self.lookup("entry", 0)?, Null, vec![]);
        let result = (|| -> Result<()> {
            loop {
                let op = f
                    .function
                    .code
                    .get(f.pc)
                    .ok_or("instruction out of range")?;
                f.pc += 1;
                let (key, n) = (op.key, op.n);
                if let Some(v) = &op.literal {
                    f.stack.push(v.clone());
                    continue;
                }
                let result = match op.name {
                    "arg" => f.args.get(n).ok_or("missing argument")?.clone(),
                    "has" => Bool(n < f.args.len()),
                    "new" => {
                        f.receiver = object(key);
                        continue;
                    }
                    "self" => f.receiver.clone(),
                    "global" => globals
                        .get(key)
                        .ok_or_else(|| format!("uninitialized {key}"))?
                        .clone(),
                    "publish" => {
                        globals.insert(key, f.pop()?);
                        continue;
                    }
                    "local" => f.locals.get(n).ok_or("unknown local")?.clone(),
                    "store" => {
                        let value = f.pop()?;
                        if n >= 65536 {
                            return Err("local limit".into());
                        }
                        if n >= f.locals.len() {
                            f.locals.resize(n + 1, Null)
                        }
                        f.locals[n] = value;
                        continue;
                    }
                    "array" => array(f.take(n)?),
                    "items" => f.pop()?.items()?,
                    "drop" => {
                        f.pop()?;
                        continue;
                    }
                    "dup" | "dup2" => {
                        let start = f
                            .stack
                            .len()
                            .checked_sub(if op.name == "dup" { 1 } else { 2 })
                            .ok_or("operand stack underflow")?;
                        f.stack.extend_from_within(start..);
                        continue;
                    }
                    "unpack" => {
                        let pair = f.pop()?;
                        f.stack.push(pair.at(1)?);
                        pair.at(0)?
                    }
                    "get" => f.pop()?.get(key)?,
                    "put" => {
                        let v = f.pop()?;
                        let Object(obj) = f.pop()? else {
                            return Err("expected instance".into());
                        };
                        obj.put(key, v);
                        continue;
                    }
                    "at" => {
                        let i = f.pop()?.integer()?;
                        f.pop()?.at(i)?
                    }
                    "set" => {
                        let value = f.pop()?;
                        let i = f.pop()?.integer()?;
                        let Array(a) = f.pop()? else {
                            return Err("expected array".into());
                        };
                        *a.borrow_mut()
                            .get_mut(i as usize)
                            .ok_or("index outside array")? = value;
                        continue;
                    }
                    "guard" => f.pop()?.checked(key)?,
                    "bin" => {
                        let rhs = f.pop()?;
                        let lhs = f.pop()?;
                        let order = matches!(key, "<" | "<=" | ">" | ">=");
                        if let Object(o) = &lhs
                            && (order || matches!(key, "+" | "-" | "*" | "/" | "%"))
                        {
                            let method = if order { "compareTo" } else { key };
                            let fun = self.lookup(&format!("{}.{method}", o.class), 1)?;
                            f.order = order.then_some(key);
                            if frames.len() >= 4096 {
                                return Err("call depth limit".into());
                            }
                            frames.push(std::mem::replace(&mut f, Frame::new(fun, lhs, vec![rhs])));
                            continue;
                        }
                        lhs.binary(key, &rhs)?
                    }
                    "un" => f.pop()?.unary(key)?,
                    "unless" => {
                        if !f.pop()?.truth()? {
                            f.pc = n
                        }
                        continue;
                    }
                    "jump" => {
                        f.pc = n;
                        continue;
                    }
                    "join" | "print" => {
                        let values = f.take(n)?;
                        let parts = values.iter().map(V::show).collect::<Result<Vec<_>>>()?;
                        if op.name == "print" {
                            let [_, e] = fs_output(&parts.join(" "));
                            if !e.is_empty() {
                                return Err(e.to_string());
                            }
                            continue;
                        }
                        text(parts.concat())
                    }
                    "ret" => {
                        let result = f.pop()?.checked(f.function.result)?;
                        if !f.stack.is_empty() {
                            return Err("unbalanced stack".into());
                        }
                        if let Some(caller) = frames.pop() {
                            f = caller;
                            if let Some(op) = f.order.take() {
                                result.checked("i32")?.binary(op, &Int(0))?
                            } else {
                                result
                            }
                        } else {
                            return Ok(());
                        }
                    }
                    "call" if key.starts_with('@') => services::call(key, &f.take(n)?)?,
                    "method" | "call" => {
                        let args = f.take(n)?;
                        let (target, receiver) = if op.name == "method" {
                            let v = f.pop()?;
                            let Object(o) = &v else {
                                let result = v.method(key, &args)?;
                                f.stack.push(result);
                                continue;
                            };
                            (self.lookup(&format!("{}.{key}", o.class), n)?, v)
                        } else {
                            (self.lookup(key, n)?, Null)
                        };
                        if f.stack.is_empty()
                            && f.function.code.get(f.pc).is_some_and(|op| op.name == "ret")
                            && (f.function.result.is_empty() || f.function.result == target.result)
                        {
                            f = Frame::new(target, receiver, args);
                            continue;
                        }
                        if frames.len() >= 4096 {
                            return Err("call depth limit".into());
                        }
                        frames.push(std::mem::replace(
                            &mut f,
                            Frame::new(target, receiver, args),
                        ));
                        continue;
                    }
                    _ => return Err("invalid opcode".into()),
                };
                f.stack.push(result);
            }
        })();
        result.map_err(|e| format!("{}:{}: {e}", f.function.name, f.pc))
    }
}
fn fs_output(line: &str) -> [std::rc::Rc<str>; 2] {
    super::fs::write_stdout(&format!("{line}\n").into())
}
