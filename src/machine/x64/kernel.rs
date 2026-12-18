//! Emit only the already validated, closed worker tree. Neither a JX name
//! lookup nor an address supplied by the program can become a worker call.
use super::{Code, Pos, Slot};
use crate::safety::functions::kernel::{Kernel, Node, Step};
use crate::stdlib::worker::Scalar;

impl Code {
    pub(super) fn kernel(&mut self, dst: Slot, k: &Kernel, pos: Pos) -> Result<(), String> {
        let mut body = Code {
            worker_scalar: true,
            ..Code::default()
        };
        body.kernel_body(k, pos)?;
        let skip = self.offset(&[0xe9]);
        let start = self.bytes.len();
        self.emit(&body.bytes);
        self.here(skip)?;
        let addr = self.offset(&[0x48, 0x8d, 0x05]); // lea rax,[rip+entry]
        self.patch(addr, start)?;
        self.save(0, dst);
        Ok(())
    }
    fn kernel_body(&mut self, k: &Kernel, pos: Pos) -> Result<(), String> {
        // <=33 locals, <=8 frames, <=64 expression nodes across the call
        // tree. Even all outstanding operands together fit in one work page.
        self.emit(&[
            0xf3, 0x0f, 0x1e, 0xfa, 0x55, 0x48, 0x89, 0xe5, 0x48, 0x81, 0xec, 144, 0, 0, 0,
        ]);
        self.emit(&[0x89, 0x7d, 0xfc]);
        self.kernel_steps(k.steps(), pos)?;
        self.emit(&[0x0f, 0x0b]); // unreachable: the checker proves all paths return
        Ok(())
    }
    fn kernel_local(&mut self, slot: usize, store: bool) -> Result<(), String> {
        if slot >= 33 {
            return Err("invalid scalar worker slot".into());
        }
        self.emit(&[if store { 0x89 } else { 0x8b }, 0x85]);
        self.emit(&(-4 * (slot as i32 + 1)).to_le_bytes());
        Ok(())
    }
    fn kernel_steps(&mut self, steps: &[Step], pos: Pos) -> Result<(), String> {
        for step in steps {
            match step {
                Step::Bind(slot, value) => {
                    self.kernel_node(value, pos)?;
                    self.kernel_local(*slot, true)?;
                }
                Step::Block(block) => self.kernel_steps(block, pos)?,
                Step::If(test, yes, no) => {
                    self.kernel_node(test, pos)?;
                    self.emit(&[0x85, 0xc0]);
                    let other = self.offset(&[0x0f, 0x84]);
                    self.kernel_steps(yes, pos)?;
                    let end = self.offset(&[0xe9]);
                    self.here(other)?;
                    self.kernel_steps(no, pos)?;
                    self.here(end)?;
                }
                Step::Return(value) => {
                    self.kernel_node(value, pos)?;
                    self.ret();
                }
            }
        }
        Ok(())
    }
    fn kernel_node(&mut self, n: &Node, pos: Pos) -> Result<(), String> {
        use Scalar::*;
        match n {
            Node::Local(i) => self.kernel_local(*i, false)?,
            Node::Constant(i) => {
                self.emit(&[0xb8]);
                self.emit(&i.to_le_bytes());
            }
            Node::Call(k, arg) => {
                self.kernel_node(arg, pos)?;
                self.emit(&[0x89, 0xc7]);
                let skip = self.offset(&[0xe9]);
                let start = self.bytes.len();
                self.kernel_body(k, pos)?;
                self.here(skip)?;
                let at = self.offset(&[0xe8]);
                self.patch(at, start)?;
                self.propagate();
            }
            Node::Select(test, yes, no) => {
                self.kernel_node(test, pos)?;
                self.emit(&[0x85, 0xc0]);
                let other = self.offset(&[0x0f, 0x84]);
                self.kernel_node(yes, pos)?;
                let end = self.offset(&[0xe9]);
                self.here(other)?;
                self.kernel_node(no, pos)?;
                self.here(end)?;
            }
            Node::Apply(op, a, b) => {
                self.kernel_node(a, pos)?;
                self.emit(&[0x50]);
                self.kernel_node(b, pos)?;
                self.emit(&[0x89, 0xc1, 0x58]);
                let op = match op {
                    Add => "+",
                    Sub => "-",
                    Mul => "*",
                    Rem => "%",
                    And => "&",
                    Or => "|",
                    Xor => "^",
                    Eq => "==",
                    Ne => "!=",
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    Ge => ">=",
                };
                self.arithmetic(op, pos)?;
            }
        }
        Ok(())
    }
}
