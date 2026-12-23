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
    labels: Vec<&'a str>,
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
        let mut labels = vec![];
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
            "omit" if key.is_empty() => Some(Omitted),
            "call" | "method" | "defer" | "errdefer" => {
                let (target, argc) = key.split_once(' ').ok_or("invalid call")?;
                if let Some((size, suffix)) = argc.split_once(" :") {
                    n = count(size)?;
                    labels = suffix.split(',').collect();
                    if name != "method"
                        || labels.len() > n
                        || labels.iter().any(|v| v.is_empty() || *v == "-")
                    {
                        return Err("invalid argument labels".into());
                    }
                } else {
                    n = count(argc)?;
                }
                key = target;
                None
            }
            "array" | "object" | "exact" | "print" | "join" | "local" | "store" | "arg" | "has"
            | "jump" | "unless" | "protect" | "leave" => {
                n = count(key)?;
                None
            }
            "global" | "publish" | "raise" | "uninitialized" | "get" | "required" | "put"
            | "bin" | "un" | "new" | "record" | "guard"
                if !key.is_empty() =>
            {
                None
            }
            "throw" | "drop" | "dup" | "dup2" | "ret" | "items" | "self" | "at" | "set"
            | "unpack"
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
            labels,
        })
    }
}

struct Function<'a> {
    name: &'a str,
    result: &'a str,
    required: usize,
    total: usize,
    labels: Vec<&'a str>,
    code: Vec<Op<'a>>,
    field_types: HashMap<&'a str, &'a str>,
}

pub struct Program<'a>(HashMap<&'a str, Function<'a>>);

impl Function<'_> {
    // Only named calls need a permutation. A pattern consumes a positional
    // slot marked "-" and never exposes its individual bindings as labels.
    fn bind_named(&self, name: &str, args: Vec<V>, names: &[&str]) -> Result<Vec<V>> {
        let prefix = args.len() - names.len();
        if prefix > self.total {
            return Err(format!(
                "too many positional arguments for '{name}': expected at most {}, got {prefix}",
                self.total
            ));
        }
        if self.labels.len() != self.total {
            return Err("missing parameter labels".into());
        }
        let mut slots = vec![Omitted; self.total];
        for (i, value) in args.into_iter().enumerate() {
            let pos = if i < prefix {
                i
            } else {
                let key = names[i - prefix];
                let pos = self
                    .labels
                    .iter()
                    .position(|&s| s == key)
                    .ok_or_else(|| format!("unknown argument '{key}' for '{name}'"))?;
                if !matches!(slots[pos], Omitted) {
                    return Err(format!("duplicate argument '{key}' for '{name}'"));
                }
                pos
            };
            slots[pos] = value;
        }
        for (i, value) in slots.iter().take(self.required).enumerate() {
            if matches!(value, Omitted) {
                let desc = match self.labels[i] {
                    "-" => format!("positional argument {}", i + 1),
                    label => format!("argument '{label}'"),
                };
                return Err(format!("missing required {desc} for '{name}'"));
            }
        }
        Ok(slots)
    }

    // Check each reachable instruction once. A join must have the same
    // operand stack depth on all incoming edges, including loop backedges.
    fn verify(&self) -> Result<()> {
        let mut depths = vec![None; self.code.len()];
        let mut work = vec![(0, 0usize, 0usize)];
        while let Some((pc, before, mut pending)) = work.pop() {
            if let Some(prior) = depths[pc] {
                if (before, pending) != prior {
                    return Err(format!("inconsistent stack in {} at {pc}", self.name));
                }
                continue;
            }
            depths[pc] = Some((before, pending));
            let op = &self.code[pc];
            let (consume, produce) = match op.name {
                "protect" => {
                    // The handler resumes with one message, after unlinking
                    // itself and discarding any interrupted expression.
                    if before != 0 {
                        return Err("nonempty stack at try entry".into());
                    }
                    work.push((op.n, 1, pending));
                    pending += 1;
                    (0, 0)
                }
                "throw" => {
                    if before != 1 {
                        return Err("expected one throw operand".into());
                    }
                    continue;
                }
                "defer" | "errdefer" => {
                    pending += 1;
                    (op.n, 0)
                }
                "leave" => {
                    pending = pending.checked_sub(op.n).ok_or("cleanup stack underflow")?;
                    (0, 0)
                }
                "ret" => {
                    if pending != 0 {
                        return Err(format!("pending cleanup in {}", self.name));
                    }
                    if before != 1 {
                        return Err(format!("unbalanced return in {}", self.name));
                    }
                    continue;
                }
                "uninitialized" | "raise" => continue,
                "jump" | "new" | "record" => (0, 0),
                "drop" | "exact" | "unless" | "store" | "publish" => (1, 0),
                "get" | "required" | "items" | "un" | "guard" => (1, 1),
                "dup" | "unpack" => (1, 2),
                "dup2" => (2, 4),
                "put" => (2, 0),
                "set" => (3, 0),
                "bin" | "at" => (2, 1),
                "call" | "array" | "join" => (op.n, 1),
                "object" => (2 * op.n, 1),
                "method" => (op.n + 1, 1),
                "print" => (op.n, 0),
                _ => (0, 1),
            };
            let after = before
                .checked_sub(consume)
                .ok_or_else(|| format!("stack underflow in {} at {pc}", self.name))?
                + produce;
            if matches!(op.name, "jump" | "unless") {
                work.push((op.n, after, pending))
            }
            if op.name != "jump" {
                work.push((pc + 1, after, pending))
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
            let (signature, labels) = match header.split_once(" :") {
                Some((sig, list)) => (sig, list.split(',').collect::<Vec<_>>()),
                None => (header, vec![]),
            };
            let mut words = signature.split(' ');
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
            if !labels.is_empty() && (labels.len() != total || labels.iter().any(|s| s.is_empty()))
            {
                return Err("invalid parameter labels".into());
            }
            let mut code = vec![];
            while lines.peek().is_some_and(|s| !s.starts_with("fn ")) {
                code.push(Op::parse(lines.next().unwrap())?);
            }
            if code.last().is_none_or(|op| op.name != "ret") {
                return Err(format!("unterminated function {name}"));
            }
            // Constructor guards are adjacent to the corresponding put.
            let mut field_types = HashMap::new();
            if matches!(code[0].name, "new" | "record") {
                for pair in code.windows(2) {
                    if pair[0].name == "guard" && pair[1].name == "put" {
                        field_types.insert(pair[1].key, pair[0].key);
                    }
                }
            }
            if functions
                .insert(
                    name,
                    Function {
                        name,
                        result,
                        required,
                        total,
                        labels,
                        code,
                        field_types,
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
                if matches!(op.name, "jump" | "unless" | "protect") && op.n >= f.code.len() {
                    return Err(format!("invalid jump in {}", f.name));
                }
                if matches!(op.name, "defer" | "errdefer")
                    || op.name == "call" && !op.key.starts_with('@')
                {
                    p.lookup(op.key, op.n)?;
                }
            }
            f.verify()?;
        }
        Ok(p)
    }
    fn method(&self, lineage: &str, key: &str) -> Result<&Function<'a>> {
        // A super call names the declaring ancestor. Ordinary calls start
        // from the concrete class, including calls inside inherited methods.
        let mut owners = lineage.split(':').filter(|name| !name.starts_with('@'));
        if let Some(target) = key.strip_prefix('#') {
            let owner = target.rsplit_once('.').map(|(owner, _)| owner);
            if owners.skip(1).any(|name| Some(name) == owner) {
                return self
                    .0
                    .get(target)
                    .ok_or_else(|| format!("unknown method '{target}'"));
            }
            return Err(format!("invalid super method '{target}'"));
        }
        owners
            .find_map(|owner| self.0.get(format!("{owner}.{key}").as_str()))
            .ok_or_else(|| format!("unknown method '{key}'"))
    }

    fn lookup(&self, name: &str, n: usize) -> Result<&Function<'a>> {
        let f = self
            .0
            .get(name)
            .ok_or_else(|| format!("unknown function {name}"))?;
        if !(f.required..=f.total).contains(&n) {
            // Like the seed VM, name the function or method and its arity.
            let short = name.rsplit('.').next().unwrap_or(name);
            let expected = if f.required != f.total {
                format!("{} to {} arguments", f.required, f.total)
            } else if f.total == 1 {
                "1 argument".to_owned()
            } else {
                format!("{} arguments", f.total)
            };
            return Err(format!("'{short}' expects {expected}, got {n}"));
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
    fn argument(&self, n: usize) -> Option<&V> {
        self.args.get(n).filter(|v| !matches!(v, Omitted))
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

struct Cleanup<'a> {
    function: &'a Function<'a>,
    args: Vec<V>,
    on_error: bool,
}

enum Exit<'a> {
    Action(Cleanup<'a>),
    Handler { frames: usize, pc: usize },
}

impl Program<'_> {
    pub fn run(&self) -> Result<()> {
        let f = Frame::new(self.lookup("entry", 0)?, Null, vec![]);
        let mut origin = String::new();
        self.execute(f, &mut HashMap::new(), 0, &mut origin)
            .map_err(|e| format!("{origin}: {e}"))
    }

    fn clean<'a>(
        &'a self,
        action: Cleanup<'a>,
        globals: &mut HashMap<&'a str, V>,
        depth: usize,
        origin: &mut String,
    ) -> Result<()> {
        // A final print does not call a user function. Bound even malformed
        // images that try to disguise recursive functions as print actions.
        if depth >= 16 && !(depth == 16 && action.function.name.starts_with("#print")) {
            return Err("cleanup depth exceeded".into());
        }
        self.execute(
            Frame::new(action.function, Null, action.args),
            globals,
            depth + 1,
            origin,
        )
    }

    // Ordinary calls share a LIFO registration list. Each cleanup gets
    // fresh frames and its own exit reason while retaining module globals.
    fn execute<'a>(
        &'a self,
        mut f: Frame<'a>,
        globals: &mut HashMap<&'a str, V>,
        depth: usize,
        origin: &mut String,
    ) -> Result<()> {
        // Like the seed VM, allow 1024 nested user calls. The main run keeps
        // its entry frame below the module body. A cleanup starts fresh but
        // counts as the first level itself, leaving room for 1023 more.
        let limit = if depth == 0 { 1025 } else { 1023 };
        let dispatch = |f: &mut Frame<'a>,
                        frames: &mut Vec<Frame<'a>>,
                        pending: &mut Vec<Exit<'a>>,
                        globals: &mut HashMap<&'a str, V>,
                        origin: &mut String|
         -> Result<()> {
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
                    "arg" => f.argument(n).ok_or("missing argument")?.clone(),
                    "has" => Bool(f.argument(n).is_some()),
                    "new" | "record" => {
                        f.receiver = object(key);
                        continue;
                    }
                    "self" => f.receiver.clone(),
                    "protect" => {
                        pending.push(Exit::Handler {
                            frames: frames.len(),
                            pc: n,
                        });
                        continue;
                    }
                    "throw" => {
                        let Text(message) = f.pop()? else {
                            return Err("throw expects a string".into());
                        };
                        return Err(message.to_string());
                    }
                    "raise" => return Err(key.into()),
                    "uninitialized" => {
                        return Err(format!("cannot access '{key}' before initialization"));
                    }
                    "global" => globals
                        .get(key)
                        .ok_or_else(|| {
                            let name = key.rsplit('.').next().unwrap_or(key);
                            format!("cannot access '{name}' before initialization")
                        })?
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
                    "object" => {
                        let mut fields = Vec::with_capacity(n);
                        for pair in f.take(2 * n)?.chunks_exact(2) {
                            let Text(key) = &pair[0] else {
                                return Err("expected object key".into());
                            };
                            fields.push((key.to_string(), pair[1].clone()));
                        }
                        super::value::dynamic(fields)
                    }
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
                    "required" | "exact" => {
                        let v = f.pop()?;
                        let Object(obj) = &v else {
                            return Err("JSON.parse expected an object".into());
                        };
                        if !obj.parsed {
                            return Err("JSON.parse expected an object".into());
                        }
                        // A decoder is named #json plus the struct target.
                        let record = f.function.name.rsplit('.').next().unwrap_or("");
                        if op.name == "exact" {
                            if obj.field_count() != n {
                                return Err(format!("JSON.parse unexpected field for '{record}'"));
                            }
                            continue;
                        }
                        if !obj.has(key) {
                            return Err(format!("JSON.parse missing field '{record}.{key}'"));
                        }
                        v.get(key)?
                    }
                    "get" => f.pop()?.get(key)?,
                    "put" => {
                        let v = f.pop()?;
                        let base = f.pop()?;
                        let Object(obj) = &base else {
                            return Err("expected instance".into());
                        };
                        if !obj.class().is_empty()
                            && obj.class() != f.function.name
                            && !obj.has_slot(key)
                        {
                            return Err(format!("property '{key}' not found"));
                        }
                        if obj.class() != f.function.name {
                            v.check_edge(&base, "property assignment")?;
                        }
                        let v = match self
                            .0
                            .get(obj.class())
                            .and_then(|ctor| ctor.field_types.get(key))
                        {
                            Some(kind) => v.checked(kind)?,
                            None => v,
                        };
                        obj.put(key, v);
                        continue;
                    }
                    "at" => {
                        let index = f.pop()?;
                        let base = f.pop()?;
                        if let (Object(obj), Text(key)) = (&base, &index)
                            && obj.parsed
                        {
                            base.get(key)?
                        } else {
                            // Like the seed VM, reject the receiver before the index.
                            if !matches!(base, Array(_) | Text(_)) {
                                return Err("cannot index non-array".into());
                            }
                            let invalid = if matches!(base, Text(_)) {
                                "string index must be an integer"
                            } else {
                                "array index must be an integer"
                            };
                            base.at(index.index(invalid)?)?
                        }
                    }
                    "set" => {
                        let value = f.pop()?;
                        let index = f.pop()?;
                        let base = f.pop()?;
                        if let (Object(obj), Text(key)) = (&base, &index)
                            && obj.parsed
                        {
                            value.check_edge(&base, "property assignment")?;
                            obj.put(key, value);
                            continue;
                        }
                        let Array(a) = &base else {
                            return Err(if matches!(base, Text(_)) {
                                "cannot assign to string index"
                            } else {
                                "cannot index non-array"
                            }
                            .into());
                        };
                        let i = index.index("array index must be an integer")?;
                        if i as usize >= a.items.borrow().len() {
                            return Err("index out of bounds".into());
                        }
                        value.check_edge(&base, "array assignment")?;
                        let value = a.check_item(value)?;
                        a.items.borrow_mut()[i as usize] = value;
                        continue;
                    }
                    "guard" => f.pop()?.checked(key)?,
                    "bin" => {
                        let rhs = f.pop()?;
                        let lhs = f.pop()?;
                        // A trailing ! marks an update or a borrow-restricted expression.
                        let (key, restricted) =
                            key.strip_suffix('!').map_or((key, false), |k| (k, true));
                        let order = matches!(key, "<" | "<=" | ">" | ">=");
                        if let Object(o) = &lhs
                            && (order || matches!(key, "+" | "-" | "*" | "/" | "%"))
                        {
                            if restricted {
                                return Err("operator overloads are not allowed in updates or restricted borrow expressions".into());
                            }
                            let method = if order { "compareTo" } else { key };
                            let fun = self.lookup(self.method(&o.lineage, method)?.name, 1)?;
                            // Like a call, an arithmetic operator in tail position
                            // reuses the frame. A comparison still converts its result.
                            if !order
                                && f.stack.is_empty()
                                && f.function.code.get(f.pc).is_some_and(|op| op.name == "ret")
                                && (f.function.result.is_empty() || f.function.result == fun.result)
                            {
                                *f = Frame::new(fun, lhs, vec![rhs]);
                                continue;
                            }
                            f.order = order.then_some(key);
                            if frames.len() >= limit {
                                return Err("call depth exceeded".into());
                            }
                            frames.push(std::mem::replace(f, Frame::new(fun, lhs, vec![rhs])));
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
                    "defer" | "errdefer" => {
                        pending.push(Exit::Action(Cleanup {
                            function: self.lookup(key, n)?,
                            args: f.take(n)?,
                            on_error: op.name == "errdefer",
                        }));
                        continue;
                    }
                    "leave" => {
                        for _ in 0..n {
                            if let Exit::Action(action) =
                                pending.pop().ok_or("cleanup stack underflow")?
                                && !action.on_error
                            {
                                self.clean(action, globals, depth, origin)?;
                            }
                        }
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
                            *f = caller;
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
                        let mut args = f.take(n)?;
                        let (target, receiver) = if !op.labels.is_empty() {
                            let v = f.pop()?;
                            let unsupported =
                                || format!("method '{key}' does not accept named arguments");
                            let Object(o) = &v else {
                                return Err(unsupported());
                            };
                            if !self
                                .0
                                .get(o.class())
                                .is_some_and(|ctor| ctor.code[0].name == "new")
                            {
                                return Err(unsupported());
                            }
                            let method = self.method(&o.lineage, key)?;
                            args = method.bind_named(key, args, &op.labels)?;
                            (method, v)
                        } else if op.name == "method" {
                            let v = f.pop()?;
                            let Object(o) = &v else {
                                let result = v.method(key, &args)?;
                                f.stack.push(result);
                                continue;
                            };
                            (self.lookup(self.method(&o.lineage, key)?.name, n)?, v)
                        } else {
                            (self.lookup(key, n)?, Null)
                        };
                        if f.stack.is_empty()
                            && f.function.code.get(f.pc).is_some_and(|op| op.name == "ret")
                            && (f.function.result.is_empty() || f.function.result == target.result
                                // A recurring interface bridge already has this exact
                                // return check waiting below the untyped tail chain.
                                || (target.result.is_empty() && frames.last().is_some_and(|caller| {
                                    std::ptr::eq(caller.function, f.function) && caller.pc == f.pc
                                        && caller.order.is_none() && caller.stack.is_empty()
                                })))
                        {
                            *f = Frame::new(target, receiver, args);
                            continue;
                        }
                        if frames.len() >= limit {
                            return Err("call depth exceeded".into());
                        }
                        frames.push(std::mem::replace(f, Frame::new(target, receiver, args)));
                        continue;
                    }
                    _ => return Err("invalid opcode".into()),
                };
                f.stack.push(result);
            }
        };
        let mut frames = Vec::new();
        let mut pending = Vec::new();
        'resume: loop {
            let Err(message) = dispatch(&mut f, &mut frames, &mut pending, globals, origin) else {
                return Ok(());
            };
            if origin.is_empty() {
                *origin = format!("{}:{}", f.function.name, f.pc);
            }
            // Seal only groups crossed by this error. A catch inside the
            // current group preserves its draft, even in a deferred call.
            let exiting = pending
                .iter()
                .rev()
                .take_while(|exit| !matches!(exit, Exit::Handler { .. }))
                .filter(
                    |exit| matches!(exit, Exit::Action(a) if a.function.name.starts_with("#group")),
                )
                .count();
            if exiting != 0 {
                super::scan::abort(exiting);
            }
            while let Some(exit) = pending.pop() {
                match exit {
                    Exit::Action(action) => {
                        // A failed cleanup cannot replace the original error.
                        let _ = self.clean(action, globals, depth, &mut String::new());
                    }
                    Exit::Handler { frames: saved, pc } => {
                        while frames.len() > saved {
                            f = frames.pop().unwrap();
                        }
                        f.pc = pc;
                        f.order = None;
                        f.stack.clear();
                        f.stack.push(text(message));
                        origin.clear();
                        continue 'resume;
                    }
                }
            }
            return Err(message);
        }
    }
}
fn fs_output(line: &str) -> [std::rc::Rc<str>; 2] {
    super::fs::write_stdout(&format!("{line}\n").into())
}
