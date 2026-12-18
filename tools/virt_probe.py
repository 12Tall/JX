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


TARGET = "aarch64-none-virt"
BOARD = ["-machine", "virt,secure=off,virtualization=off", "-cpu", "cortex-a53", "-smp", "1",
         "-m", "128M", "-nodefaults", "-display", "none", "-serial", "stdio", "-nic", "none",
         "-qmp", "pipe:qmp", "-bios", "flash.bin"]
RESULT, DATA, BSS = 0x40100000, 0x40101000, 0x40101010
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
)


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


def exercise(process, monitor, steps):
    boots = []
    for index, (value, serial, result) in enumerate(steps):
        if index:
            monitor.command("system_reset")
        expect_uart(process, monitor, b">")
        status = monitor.words(RESULT, 1)[0]
        ready = monitor.data_words()
        check(status == 1 and ready == [40, 0], f"boot {index}: status={status}, data/BSS={ready}")
        process.stdin.write(bytes([value]))
        expect_uart(process, monitor, serial)
        words = monitor.words(RESULT, len(FIELDS))
        expected = [3, 0, *result] if isinstance(result, tuple) else [2, result, 0, 0, 0, 0]
        check(words == expected + [40, 0, value], f"boot {index}: wrong result {words}")
        dirty = monitor.data_words()
        check(dirty == [0xffffffff] * 2, f"boot {index}: RAM not dirtied: {dirty}")
        boots.append(dict(reset=index, ready_status=status, ready_data_bss=ready, dirty_data_bss=dirty,
                          uart=">" + serial.decode(), mailbox=dict(zip(FIELDS, words))))
    return boots


def boot(qemu, cwd, steps):
    # Separate the monitor from stdio so all eight bits of the UART input survive.
    tx, rx = cwd / "qmp.in", cwd / "qmp.out"
    os.mkfifo(tx)
    os.mkfifo(rx)
    with tx.open("r+b", buffering=0) as send, rx.open("r+b", buffering=0) as receive, \
            subprocess.Popen([qemu, *BOARD], cwd=cwd, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, bufsize=0) as process:
        try:
            monitor = Monitor(send, receive)
            rows = exercise(process, monitor, steps)
            monitor.command("quit")
            check(process.wait(timeout=5) == 0, "QEMU exit failure")
            check(not process.stdout.read(), "extra UART output")
            return rows
        finally:
            if process.poll() is None:
                process.kill()


def probe(jx, qemu):
    from virt_image import firmware

    cli_sha, qemu_sha = digest(jx.read_bytes()), digest(qemu.read_bytes())
    version = subprocess.run([qemu, "--version"], capture_output=True, text=True, timeout=5, check=True)
    check(version.stdout.startswith("QEMU emulator version "), "expected qemu-system-aarch64")
    rows = []
    for name, source, steps in CASES:
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp)
            (cwd / "main.jx").write_text(source, encoding="utf-8")
            built, _ = run([jx, "build", "main.jx", "--backend=jx", f"--target={TARGET}",
                            "-o", "app.elf"], cwd)
            check((built.returncode, built.stdout, built.stderr) == (0, b"", b""),
                  f"{name}: build failed: {built}")
            elf = (cwd / "app.elf").read_bytes()
            bios, layout = firmware(elf)
            (cwd / "flash.bin").write_bytes(bios)
            boots = boot(qemu, cwd, steps)
            rows.append(dict(name=name, source=source, elf_sha256=digest(elf), bios_sha256=digest(bios),
                             layout=layout, boots=boots))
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
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    try:
        qemu = shutil.which(args.qemu)
        check(qemu, f"cannot find executable {args.qemu}")
        report = probe(args.jx.resolve(strict=True), Path(qemu).resolve(strict=True))
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"virt probe failed: {error}\n")
    print(report["counts"])


if __name__ == "__main__":
    main()
