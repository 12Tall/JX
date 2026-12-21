include!("freestanding.rs");

#[path = "../../value/json_syntax.rs"]
mod syntax;
use core::slice;
use syntax::{Atom, MAX_BYTES, MAX_VALUES, Sink};

// The grammar emits a bounded preorder tree. Scratch memory lives outside
// the low address range reserved for graph handles. Never publish a partial
// graph: even a late type mismatch or mmap failure rolls back the whole tree.
const BOOL: usize = 1;
const INT: usize = 2;
const LONG: usize = 3;
const FLOAT: usize = 4;
const TEXT: usize = 5;
const OBJECT: usize = 6;
const ARRAY: usize = 7;
const OOM: &str = "JSON.parse allocation failed";
type Result<T> = core::result::Result<T, &'static str>;

fn map(len: usize, low: bool) -> Result<usize> {
    map_pages(len, low).ok_or(OOM)
}

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}
#[derive(Clone, Copy)]
struct Node {
    parent: usize,
    next_key: usize,
    key: Span,
    kind: usize,
    bits: u64,
    text: Span,
    end: usize,
    count: usize,
}
struct Tree<'a> {
    nodes: &'a mut [Node],
    buckets: &'a mut [usize],
    bytes: &'a mut [u8],
    start: usize,
    used: usize,
    next: usize,
    parent: usize,
}
impl Tree<'_> {
    fn span(&mut self) -> Span {
        let start = self.start;
        self.start = self.used;
        Span {
            start,
            end: self.used,
        }
    }
    fn bytes(&self, s: Span) -> &[u8] {
        &self.bytes[s.start..s.end]
    }
    fn bucket(&self, parent: usize, key: &[u8]) -> usize {
        key.iter()
            .fold(parent, |h, b| (h ^ *b as usize).wrapping_mul(16777619))
            % self.buckets.len()
    }
    fn lookup(&self, parent: usize, key: &[u8], bucket: usize) -> Option<usize> {
        let mut i = self.buckets[bucket];
        while i != 0 {
            let n = &self.nodes[i];
            if n.parent == parent && self.bytes(n.key) == key {
                return Some(i);
            }
            i = n.next_key;
        }
        None
    }
    fn add(&mut self, kind: usize, bits: u64) {
        self.nodes[self.parent].count += 1;
        let n = &mut self.nodes[self.next];
        n.parent = self.parent;
        n.kind = kind;
        n.bits = bits;
        self.next += 1;
        n.end = self.next;
    }
}
impl Sink for Tree<'_> {
    fn part(&mut self, text: &str) {
        let end = self.used + text.len();
        self.bytes[self.used..end].copy_from_slice(text.as_bytes());
        self.used = end;
    }
    fn key(&mut self) -> bool {
        let key = self.span();
        let bucket = self.bucket(self.parent, self.bytes(key));
        if self.lookup(self.parent, self.bytes(key), bucket).is_some() {
            return false;
        }
        self.nodes[self.next].key = key;
        self.nodes[self.next].next_key = self.buckets[bucket];
        self.buckets[bucket] = self.next;
        true
    }
    fn atom(&mut self, value: Atom) {
        match value {
            Atom::Null => self.add(0, 0),
            Atom::Bool(b) => self.add(BOOL, b as u64),
            Atom::Int(n) => self.add(INT, n as u64),
            Atom::Long(n) => self.add(LONG, n as u64),
            Atom::Number(n) => self.add(FLOAT, n.to_bits()),
            Atom::Text => {
                self.nodes[self.next].text = self.span();
                self.add(TEXT, 0)
            }
        }
    }
    fn open(&mut self, object: bool) {
        self.add(if object { OBJECT } else { ARRAY }, 0);
        self.parent = self.next - 1;
    }
    fn close(&mut self) {
        let n = &mut self.nodes[self.parent];
        n.end = self.next;
        self.parent = n.parent;
    }
}

include!("service_message.rs");
impl Message {
    fn number(&mut self, n: usize) {
        if n >= 10 {
            self.number(n / 10)
        }
        self.append(&[b'0' + (n % 10) as u8]);
    }
}

fn read_tree(
    input: &str,
    error: &mut Message,
    build: impl FnOnce(&Tree<'_>, &mut Message) -> Result<u64>,
) -> Result<u64> {
    if input.len() > MAX_BYTES {
        return Err("JSON input exceeds 16 MiB");
    }
    // One sentinel and one spare slot for a key before the value-limit check.
    let count = input.len().min(MAX_VALUES) + 2;
    let size = count * (size_of::<Node>() + size_of::<usize>()) + input.len();
    let addr = map(size, false)?;
    let mut tree = unsafe {
        let nodes = addr as *mut Node;
        let buckets = nodes.add(count).cast::<usize>();
        Tree {
            nodes: slice::from_raw_parts_mut(nodes, count),
            buckets: slice::from_raw_parts_mut(buckets, count),
            bytes: slice::from_raw_parts_mut(buckets.add(count).cast(), input.len()),
            start: 0,
            used: 0,
            next: 1,
            parent: 0,
        }
    };
    let result = match syntax::read(input, &mut tree) {
        Err((at, reason)) => {
            error.append(b"JSON.parse at byte ");
            error.number(at);
            error.append(b": ");
            Err(reason)
        }
        Ok(()) => build(&tree, error),
    };
    unmap(addr, size);
    result
}
