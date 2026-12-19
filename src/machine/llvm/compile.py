"""One-shot, optional LLVM 19 process. stdin is IR, stdout is a linked ELF."""
import ctypes as c
from pathlib import Path
import subprocess
import sys
import tempfile


def compile_module(ir, obj):
    llvm = c.CDLL("libLLVM-19.so")
    ptr, string, integer = c.c_void_p, c.c_char_p, c.c_int
    out, message = c.POINTER(ptr), c.POINTER(string)

    def api(name, result, *params):
        function = getattr(llvm, "LLVM" + name)
        function.restype = result
        function.argtypes = params
        return function

    error = string()

    def check(status):
        if status:
            raise RuntimeError((error.value or b"LLVM operation failed").decode(errors="replace"))

    for part in ("TargetInfo", "Target", "TargetMC", "AsmPrinter", "AsmParser"):
        api("InitializeX86" + part, None)()
    triple = b"x86_64-unknown-linux-gnu"
    target = ptr()
    check(api("GetTargetFromTriple", integer, string, out, message)(
        triple, c.byref(target), c.byref(error)))
    # Aggressive codegen, PIC, default code model. Do not specialize to host ISA.
    machine = api("CreateTargetMachine", ptr, ptr, string, string, string, integer, integer, integer)(
        target, triple, b"x86-64", b"", 3, 2, 0)
    if not machine:
        raise RuntimeError("cannot create LLVM x86-64 target machine")
    context = api("ContextCreate", ptr)()
    buf = api("CreateMemoryBufferWithMemoryRangeCopy", ptr, string, c.c_size_t, string)(
        ir, len(ir), b"jx")
    module = ptr()
    check(api("ParseIRInContext", integer, ptr, ptr, out, message)(
        context, buf, c.byref(module), c.byref(error)))
    verify = api("VerifyModule", integer, ptr, integer, message)
    check(verify(module, 2, c.byref(error)))
    layout = api("CreateTargetDataLayout", ptr, ptr)(machine)
    api("SetModuleDataLayout", None, ptr, ptr)(module, layout)
    options = api("CreatePassBuilderOptions", ptr)()
    problem = api("RunPasses", ptr, ptr, string, ptr, ptr)(module, b"default<O3>", machine, options)
    if problem:
        raise RuntimeError(api("GetErrorMessage", string, ptr)(problem).decode(errors="replace"))
    check(verify(module, 2, c.byref(error)))
    check(api("TargetMachineEmitToFile", integer, ptr, ptr, string, integer, message)(
        machine, module, bytes(obj), 1, c.byref(error)))


def main():
    ir = sys.stdin.buffer.read()
    with tempfile.TemporaryDirectory(prefix="jx-llvm-") as tmp:
        obj = Path(tmp) / "jx.o"
        exe = Path(tmp) / "jx"
        compile_module(ir, obj)
        link = subprocess.run(["cc", "-m64", "-pie", "-Wl,-z,noexecstack", obj, "-lm", "-o", exe],
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        if link.returncode:
            raise RuntimeError("cc failed to link LLVM object")
        sys.stdout.buffer.write(exe.read_bytes())


if __name__ == "__main__":
    try:
        main()
    except (AttributeError, OSError, RuntimeError) as exc:
        sys.exit(str(exc))
