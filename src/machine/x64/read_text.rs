//! Standalone Linux file operations transfer an owned pair of text handles.
use super::{Code, Pos, Runtime, Slot};
use crate::machine::ir::PackItem;
use crate::stdlib::{Builtin, fs};

impl Code {
    pub(super) fn file_tools(
        &mut self,
        dst: Slot,
        b: Builtin,
        args: &[Slot],
        pos: Pos,
    ) -> Result<(), String> {
        // Root the pair before opening the file. Both initial handles are
        // pool literals, so replacing them needs no release or allocation.
        self.array_new(
            dst,
            &[PackItem::Text("".into()), PackItem::Text("".into())],
            pos,
        )?;
        // Selector and argument registers match read_text.S.
        use Builtin::*;
        let selector = match b {
            ReadText | ReadDir => {
                self.load(7, args[0]);
                self.text_address();
                self.load(2, args[1]);
                if b == ReadDir { 9 } else { 0 }
            }
            ReadStdin | Arg => {
                self.load(2, args[0]);
                if b == ReadStdin { 1 } else { 2 }
            }
            JoinPath | WriteTextNew => {
                self.load(7, args[1]);
                self.text_address();
                self.emit(&[0x48, 0x89, 0xf2]); // rdx = second text
                self.load(7, args[0]);
                self.text_address();
                if b == JoinPath { 3 } else { 4 }
            }
            CurrentDir => 10,
            RunProcess => {
                self.load(7, args[0]);
                self.text_address();
                self.load(2, args[1]);
                self.emit(&[0xf7, 0xda]); // edx = string array descriptor
                let pool = self.offset(&[0x4c, 0x8d, 0x0d]); // lea r9,[rip+pool]
                self.pool.references.push(pool);
                12
            }
            MakeDir | RemoveDir | GetEnv => {
                self.load(7, args[0]);
                self.text_address();
                match b {
                    MakeDir => 7,
                    RemoveDir => 8,
                    _ => 11,
                }
            }
            WriteStdout | WriteStderr => {
                self.load(7, args[0]);
                self.text_address();
                if b == WriteStdout { 5 } else { 6 }
            }
            _ => unreachable!(),
        };
        if matches!(b, Arg | GetEnv | WriteStderr) {
            self.data_address(10, self.process_state.expect("process state"));
        }
        self.emit(&[0xbf, selector, 0, 0, 0]);
        let at = self.offset(&[0xe8]);
        self.read_text_calls.push(at);
        if matches!(
            b,
            MakeDir | RemoveDir | WriteTextNew | WriteStdout | WriteStderr
        ) {
            // Retain the original path for directory edits, or the original
            // payload for the write byte-count projection.
            self.load(0, *args.last().unwrap());
            self.retain_text();
        }
        self.load(7, dst);
        self.emit(&[0xf7, 0xdf, 0x48, 0x8b, 0x7f, 24]); // rdi = pair data
        self.emit(&[0x89, 0x07, 0x89, 0x57, 4]); // transfer eax, edx
        Ok(())
    }

    pub(super) fn emit_read_text(&mut self, runtime: &Runtime) -> Result<(), String> {
        if self.read_text_calls.is_empty() {
            return Ok(());
        }
        for at in std::mem::take(&mut self.read_text_calls) {
            self.here(at)?;
        }
        let table = self.offset(&[0x48, 0x8d, 0x0d]); // lea rcx,[rip+table]
        let allocate = self.offset(&[0x48, 0x8d, 0x05]); // lea rax,[rip+allocate]
        self.emit(Runtime::helper(runtime.read_text, "readText")?);
        self.here(allocate)?;
        self.alloc_text();
        self.emit(&[0xc3]);
        self.here(table)?;
        // Indexed by the status returned in EDX in read_text.S.
        for status in [
            "",
            fs::INVALID_LIMIT,
            fs::INVALID_PATH,
            fs::NOT_FOUND,
            fs::PERMISSION_DENIED,
            fs::IO_ERROR,
            fs::TOO_LARGE,
            fs::INVALID_UTF8,
            fs::ALREADY_EXISTS,
            fs::ARG_OUT_OF_RANGE,
            fs::WOULD_BLOCK,
            fs::BROKEN_PIPE,
            fs::INVALID_NAME,
            fs::NOT_EMPTY,
            fs::INVALID_ARGUMENT,
            fs::SIGNALED,
        ] {
            let offset = self.pool.intern(status)?;
            self.emit(&offset.to_le_bytes());
        }
        Ok(())
    }
}
