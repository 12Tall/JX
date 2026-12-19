"""Boot JX firmware on QEMU virt, inspect physical RAM and reset the same machine."""
import argparse
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import tempfile
import time

from backend_probe import run
from benchmark import EXAMPLES, JX
from reuse import check, digest
from virt_image import BSS, BSS_BYTES, DATA, FLASH_LIMIT, RESULT, STACK_BASE, STACK_BYTES, firmware


TARGET = "aarch64-none-virt"
BOARD = ["-machine", "virt,secure=off,virtualization=off", "-cpu", "cortex-a53", "-smp", "1",
         "-m", "128M", "-nodefaults", "-display", "none", "-serial", "stdio", "-nic", "none",
         "-qmp", "pipe:qmp", "-bios", "flash.bin"]
LAST_CELL = BSS + BSS_BYTES - 8
FIELDS = ("status", "result", "error", "line", "column", "source", "initial", "zero", "input")
ENTRY = "fn main(input:i32,initial:i32,zero:i32):i32 "
# Each sequence uses a single flash image and a running QEMU process.
CASES = (
    ("sum", (EXAMPLES / "virt.jx").read_text(encoding="utf-8"),
     [(2, b"42\n.\n", 42), (9, b"49\n.\n", 49), (2, b"42\n.\n", 42)]),
    ("cleanup", ENTRY + "{defer print(11); errdefer print(22); return initial%input}\n",
     [(0, b"22\n11\n!\n", (1002, 1, 97, 1)), (3, b"11\n.\n", 1), (0, b"22\n11\n!\n", (1002, 1, 97, 1))]),
    ("nested", "const offset:i32=1\n"
     "fn child(n:i32):i32 {defer print(33);return 40%n}\n" + ENTRY +
     "{let marker:i32=11;defer print(marker);marker=22;errdefer print(marker);"
     "return child(input)+offset}\n",
     [(3, b"33\n11\n.\n", 2), (0, b"33\n22\n11\n!\n", (1002, 2, 47, 1)),
      (255, b"33\n11\n.\n", 41)]),
    ("math", (EXAMPLES / "virt_math.jx").read_text(encoding="utf-8"),
     [(1, b"1 40 false true\n.\n", 39), (40, b"40 40 true false\n.\n", 0),
      (255, b"40 255 false true\n.\n", 40)]),
    # std.math initializes before main.jx, so the root module number is 2.
    ("math_fault", 'import {abs, clamp} from "std.math"\n' + ENTRY + '{\n'
     '    defer print(initial)\n    errdefer print(input)\n'
     '    if input == zero { return abs(-2147483648) }\n'
     '    return clamp(input, input, initial)\n}\n',
     [(0, b"0\n40\n!\n", (1001, 5, 31, 2)), (40, b"40\n.\n", 40),
      (255, b"255\n40\n!\n", (1, 6, 12, 2))]),
)


def boundaries():
    """Each pair exercises the actual emitter at capacity and just beyond it."""
    # 31 full frames, a shorter frame, the leaf and its integer formatter.
    def stack(last):
        functions = [ENTRY + "=> f0(input)\n"]
        for i in range(32):
            locals_ = "".join(f"const a{j}:i32={j};" for j in range(504 if i < 31 else last))
            functions.append(f"fn f{i}(x:i32):i32 {{{locals_}return f{i+1}(x)+1}}\n")
        return "".join(functions) + "fn f32(x:i32):i32 {print(x);return x}"

    yield ("stack", {}, stack(492), stack(495), "stack requires at least 65552 bytes, available 65536",
           [(2, b"2\n.\n", 34), (255, b"255\n.\n", 287)])

    # Keep the large block off the UART path. The final newline puts the
    # data load copy at the very end of the aligned 1 MiB flash image.
    body = ENTRY + "{if input<zero {" + "print(input);" * 32625 + "}print();"
    yield ("flash", {}, body + "return initial}", body + "print();return initial}",
           "flash requires at least 1048608 bytes, available 1048576",
           [(0, b"\n.\n", 40), (255, b"\n.\n", 40)])

    cells = "".join(f"let g{i}:i32={i}\n" for i in range(255)) + "export let last:i32=255\n"

    def globals_source(count):
        variables = "".join(f"let v{i}:i32={i}\n" for i in range(count))
        return ('import {last} from "./cells.jx"\n' + variables + ENTRY +
                f"{{v{count-1}+=input;return v{count-1}+last}}")

    yield ("globals", {"cells.jx": cells}, globals_source(256), globals_source(257),
           "module data exceeds 4096 bytes", [(2, b".\n", 512), (9, b".\n", 519)])


def read_byte(stream, deadline, phase):
    remaining = deadline - time.monotonic()
    if remaining <= 0 or not select.select([stream], [], [], remaining)[0]:
        raise TimeoutError(f"timeout waiting for {phase}")
    byte = stream.read(1)
    check(byte, f"unexpected EOF during {phase}")
    return byte


class Monitor:
    """QMP over private FIFOs. RAM is only observed with HMP xp."""

    def __init__(self, tx, rx):
        self.tx, self.rx = tx, rx
        check("QMP" in self.response(), "missing QMP greeting")
        self.command("qmp_capabilities")

    def response(self):
        deadline = time.monotonic() + 5
        while True:
            line = bytearray()
            while not line.endswith(b"\n"):
                line.extend(read_byte(self.rx, deadline, "QMP"))
            msg = json.loads(line)
            if "event" not in msg:
                return msg

    def command(self, name, **args):
        request = json.dumps(dict(execute=name, arguments=args)).encode() + b"\n"
        self.tx.write(request)
        reply = self.response()
        check("return" in reply, f"QMP {name} failed: {reply}")
        return reply["return"]

    def words(self, address, count):
        text = self.command("human-monitor-command", **{"command-line": f"xp /{count}wx {address:#x}"})
        values = []
        for line in text.splitlines():
            base, _, words = line.partition(":")
            check(int(base, 16) == address + 4 * len(values), f"bad xp address: {line}")
            values.extend(int(w, 16) for w in words.split())
        check(len(values) == count, f"bad xp length: {text}")
        return values

    def data_words(self):
        return [self.words(addr, 1)[0] for addr in (DATA, BSS)]


def expect_uart(process, monitor, expected):
    deadline = time.monotonic() + 5
    for byte in expected:
        try:
            actual = read_byte(process.stdout, deadline, "UART")
        except TimeoutError as error:
            status = monitor.words(RESULT, 1)[0]
            raise TimeoutError(f"UART timeout, status={status}, expected {expected!r}") from error
        check(actual == bytes([byte]), f"UART expected {bytes([byte])!r}, received {actual!r}")


def exercise(process, monitor, steps, boundary=None):
    boots = []
    for index, (value, serial, result) in enumerate(steps):
        if index:
            monitor.command("system_reset")
        expect_uart(process, monitor, b">")
        mailbox = monitor.words(RESULT, len(FIELDS))
        check(mailbox == [1] + [0] * (len(FIELDS) - 1), f"boot {index}: stale mailbox {mailbox}")
        ready = monitor.data_words()
        check(ready == [40, 0], f"boot {index}: data/BSS={ready}")
        if boundary == "globals":
            check(monitor.words(LAST_CELL, 2) == [0, 0], "last module cell not cleared")
        process.stdin.write(bytes([value]))
        expect_uart(process, monitor, serial)
        words = monitor.words(RESULT, len(FIELDS))
        expected = [3, 0, *result] if isinstance(result, tuple) else [2, result, 0, 0, 0, 0]
        check(words == expected + [40, 0, value], f"boot {index}: wrong result {words}")
        dirty = monitor.data_words()
        check(dirty == [0xffffffff] * 2, f"boot {index}: RAM not dirtied: {dirty}")
        row = dict(reset=index, ready_status=mailbox[0], ready_data_bss=ready, dirty_data_bss=dirty,
                   uart=">" + serial.decode(), mailbox=dict(zip(FIELDS, words)))
        if boundary == "globals":
            row["last_cell"] = monitor.words(LAST_CELL, 2)
            check(row["last_cell"] == [255 + value, 1], "wrong last module cell")
        if boundary == "stack":
            # The formatter saves its return address at the bottom of the stack.
            link, high = monitor.words(STACK_BASE, 2)
            check(high == 0 and 0 < link < FLASH_LIMIT and link % 4 == 0, "stack base not reached")
            call = monitor.words(link - 4, 1)[0]
            check(call >> 26 == 0b100101, "stack base link does not follow a BL instruction")
            row["stack_base_link"] = link
        boots.append(row)
    return boots


def boot(qemu, cwd, steps, boundary=None):
    # Separate the monitor from stdio so all eight bits of the UART input survive.
    tx, rx = cwd / "qmp.in", cwd / "qmp.out"
    os.mkfifo(tx)
    os.mkfifo(rx)
    with tx.open("r+b", buffering=0) as send, rx.open("r+b", buffering=0) as receive, \
            subprocess.Popen([qemu, *BOARD], cwd=cwd, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, bufsize=0) as process:
        try:
            monitor = Monitor(send, receive)
            rows = exercise(process, monitor, steps, boundary)
            monitor.command("quit")
            check(process.wait(timeout=5) == 0, "QEMU exit failure")
            check(not process.stdout.read(), "extra UART output")
            return rows
        finally:
            if process.poll() is None:
                process.kill()


def build(jx, cwd, source):
    (cwd / "main.jx").write_text(source, encoding="utf-8")
    return run([jx, "build", "main.jx", "--backend=jx", f"--target={TARGET}", "-o", "app.elf"], cwd)[0]


def images():
    for name, source, steps in CASES:
        yield name, {}, source, None, None, steps
    yield from boundaries()


def math_inputs(jx, cwd, source):
    """Check the VM against the integer formula before using it as a UART reference."""
    driver = source + "\nfor n in 0..256 { print(main(n,40,0)) }\n"
    (cwd / "vm.jx").write_text(driver, encoding="utf-8")
    vm, _ = run([jx, "run", "vm.jx"], cwd)
    check(vm.returncode == 0 and not vm.stderr, f"math VM failed: {vm.stderr!r}")
    lines = vm.stdout.splitlines(keepends=True)
    check(len(lines) == 512, "expected two VM lines per byte")
    steps = []
    for value in range(256):
        bounds = f"{min(value, 40)} {max(value, 40)} ".encode()
        parity = b"false true\n" if value % 2 else b"true false\n"
        result = min(abs(value - 40), 40)
        serial, answer = lines[2 * value:2 * value + 2]
        check(serial == bounds + parity and answer == f"{result}\n".encode(),
              f"math VM mismatch for input {value}: {serial!r} {answer!r}")
        steps.append((value, serial + b".\n", result))
    return steps


def probe(jx, qemu, all_inputs=False):
    cli_sha, qemu_sha = digest(jx.read_bytes()), digest(qemu.read_bytes())
    version = subprocess.run([qemu, "--version"], capture_output=True, text=True, timeout=5, check=True)
    check(version.stdout.startswith("QEMU emulator version "), "expected qemu-system-aarch64")
    rows = []
    for name, modules, source, excess, reason, steps in images():
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp)
            for path, contents in modules.items():
                (cwd / path).write_text(contents, encoding="utf-8")
            row = dict(name=name)
            if excess is not None:
                rejected = build(jx, cwd, excess)
                check(rejected.returncode == 1 and not rejected.stdout and reason.encode() in rejected.stderr
                      and not (cwd / "app.elf").exists(), f"{name}: wrong rejection: {rejected}")
                row.update(rejection=rejected.stderr.decode().strip(), excess_sha256=digest(excess.encode()),
                           source_sha256=digest(source.encode()), modules=modules)
            else:
                row["source"] = source
            built = build(jx, cwd, source)
            check((built.returncode, built.stdout, built.stderr) == (0, b"", b""),
                  f"{name}: build failed: {built}")
            elf = (cwd / "app.elf").read_bytes()
            bios, layout = firmware(elf)
            if name == "stack":
                check(layout["stack_required"] == STACK_BYTES, "expected a full stack")
            if name == "flash":
                check(len(bios) == FLASH_LIMIT, "expected a full flash image")
            if name == "math" and all_inputs:
                steps = math_inputs(jx, cwd, source)
                row["vm_inputs"] = len(steps)
            (cwd / "flash.bin").write_bytes(bios)
            boots = boot(qemu, cwd, steps, name)
            rows.append(dict(row, elf_sha256=digest(elf), bios_sha256=digest(bios), layout=layout, boots=boots))
    check(cli_sha == digest(jx.read_bytes()) and qemu_sha == digest(qemu.read_bytes()),
          "CLI or QEMU changed during probe")
    host = os.uname()
    return dict(target=TARGET, host=[host.sysname, host.release, host.machine], cli_sha256=cli_sha,
                qemu=version.stdout.splitlines()[0], qemu_sha256=qemu_sha, arguments=BOARD, cases=rows,
                counts=dict(images=len(rows), boots=sum(len(r["boots"]) for r in rows)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("--all-inputs", action="store_true", help="compare all 256 math inputs with the VM")
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    try:
        qemu = shutil.which(args.qemu)
        check(qemu, f"cannot find executable {args.qemu}")
        report = probe(args.jx.resolve(strict=True), Path(qemu).resolve(strict=True), args.all_inputs)
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"virt probe failed: {error}\n")
    print(report["counts"])


if __name__ == "__main__":
    main()
