"""Exercise the JX terminal UI with a real Linux pseudo-terminal, no device path."""
import contextlib
from functools import partial
import json
import math
import os
from pathlib import Path
import pty
import random
import re
import select
import subprocess
import sys
from tempfile import TemporaryDirectory
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
IMPORT = 'import {terminalInfo,openScreen,closeScreen,drawFrame,drawStyled,readEvent} from "std.tui"\n'
ENTER, EXIT = b"\x1b[?1049h", b"\x1b[?1049l"


class Console:
    def __init__(self, master, slave, initial):
        self.master, self.slave = master, slave
        self.initial = initial
        self.data = b""

    def send(self, data):
        assert os.write(self.master, data) == len(data)

    def until(self, token):
        deadline = time.monotonic() + 5
        while token not in self.data:
            wait = deadline - time.monotonic()
            if wait <= 0 or not select.select([self.master], [], [], wait)[0]:
                raise AssertionError((token, self.data[-300:]))
            self.data += os.read(self.master, 4096)
        end = self.data.index(token) + len(token)
        output, self.data = self.data[:end], self.data[end:]
        return output


def build(jx, source, directory, name):
    path = Path(directory) / f"{name}.jx"
    path.write_text(source, encoding="utf-8")
    subprocess.run([jx, "build", path.name, "-o", "app"], cwd=directory,
                   env={"PATH": ""}, check=True, timeout=10)
    path.unlink()
    return ["./app"]


@contextlib.contextmanager
def session(jx, standalone, name, source=None, *, env=None, error=False, exit_code=0):
    if source is None:
        source = (ROOT / "examples/tui.jx").read_text(encoding="utf-8")
    with TemporaryDirectory() as directory:
        args = build(jx, source, directory, name) if standalone else [jx, "-e", source]
        with terminal(args, directory, env, error, exit_code) as console:
            yield console


@contextlib.contextmanager
def terminal(args, directory, env, error, exit_code):
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (24, 80))
        initial = termios.tcgetattr(slave)
        initial[4:6] = [termios.B9600] * 2
        termios.tcsetattr(slave, termios.TCSANOW, initial)
        initial = termios.tcgetattr(slave)
        proc = subprocess.Popen(args, cwd=directory, stdin=slave, stdout=slave,
                                stderr=subprocess.PIPE, env={"TERM": "xterm", **(env or {})})
        try:
            yield Console(master, slave, initial)
            status = proc.wait(timeout=5)
            message = proc.stderr.read()
            assert status == (1 if error else exit_code), (status, message)
            assert (b"screen already open" in message) if error else not message, message
            assert termios.tcgetattr(slave) == initial, "TTY state changed after exit"
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            proc.stderr.close()
    finally:
        os.close(master)
        os.close(slave)


def child_and_input(jx):
    source = IMPORT + """
import {spawnProcess, tryWait} from "std.os"
import {pollStdinByte} from "std.io"
const child, err = spawnProcess("/bin/sleep", ["15"])
if err != null { throw err }
openScreen(false)
try { pollStdinByte(0) } catch (e) { drawFrame(e) }
const key = readEvent(3000).key
const _, status = tryWait(child)
closeScreen()
print(key, status)
"""
    with session(jx, False, "child-key", source) as con:
        con.until(b"screen is open")
        con.send("中".encode())
        con.until(EXIT)
        assert con.until(b"\n").strip() == "中 WouldBlock".encode()


def coroutine_child_and_input(jx):
    # Keep the screen in one task and the child in an imported task. Only
    # send input after both have started and the parent has observed the child.
    with TemporaryDirectory() as directory:
        (Path(directory) / "worker.jx").write_text("""
import {spawnProcess, tryWait, closeProcess} from "std.os"
import {drawFrame} from "std.tui"
export fn run() {
    const child, err = spawnProcess("/bin/sleep", ["15"])
    if err != null { throw err }
    defer closeProcess(child)
    sleepMs(1)
    const _, status = tryWait(child)
    if status == "WouldBlock" { drawFrame("running") }
    awaitTask(0)
    return 0
}
""", encoding="utf-8")
        (Path(directory) / "main.jx").write_text(IMPORT + """
import {run as worker} from "./worker"
import {pollStdinByte} from "std.io"
fn screen() {
    openScreen(false)
    try { pollStdinByte(0) } catch (e) { drawFrame(e) }
    try { awaitStdinByte(0) } catch (e) { drawFrame(e) }
    while true {
        const event = readEvent(0)
        if event.kind == "key" {
            closeScreen()
            print(event.key)
            return 0
        }
        sleepMs(5)
    }
}
""", encoding="utf-8")
        args = [jx, "run", "main.jx", "--coroutines", "screen", "worker"]
        with terminal(args, directory, None, False, 0) as con:
            con.until(b"pollStdinByte")
            con.until(b"awaitStdinByte")
            con.until(b"running")
            con.send("中".encode())
            con.until(EXIT)
            assert con.until(b"\n").strip() == "中".encode()


def events(launch):
    program = '''
const info = terminalInfo()
const opened = openScreen(true)
const a = drawStyled("Ready 1", [15])
const b = drawStyled("Ready 1", [15])
const c = drawStyled("Ready 2", [15])
const idle = readEvent(15)
drawFrame("GO")
const events: string[] = []
for i in 0..10 { events.push(JSON.stringify(readEvent(3000))) }
const closed = closeScreen()
print(info.interactive,info.cols,info.rows,info.color,opened,closed,closeScreen())
print(a, b, c, idle.kind)
print(JSON.stringify(events))
'''
    with launch("tui-events", IMPORT + program, env={"NO_COLOR": "1"}) as con:
        raw = con.until(b"GO")
        assert ENTER in raw and b"\x1b[?1006h" in raw and b"\x1b[?1002h" in raw
        assert b"Ready 1\x1b[1;7H2" in raw and b"\x1b[1;36m" not in raw
        attrs = termios.tcgetattr(con.slave)
        assert attrs[4:6] == [termios.B9600] * 2
        assert not attrs[3] & (termios.ECHO | termios.ICANON | termios.ISIG)
        # Split both UTF-8 and CSI sequences and coalesce the final events.
        for part in [b"\xe4", b"\xb8\xad", b"\x1b[", b"C\x1b[<0;6", b"0;5M",
                     b"\x1b[<32;61;6M\x1b[<0;61;6m\x1b[<64;60;5M\x1b[<65;60;5M\t\x03\x1b"]:
            con.send(part)
            time.sleep(0.01)
        end = con.until(EXIT)
        assert b"\x1b[?1002l" in end and b"\x1b[?1006l" in end and b"\x1b[?25h" in end
        assert con.until(b"\n").strip() == b"true 80 24 false true true false"
        counts = con.until(b"\n").split()
        assert counts == [b"13", b"0", b"7", b"timeout"], counts
        rows = [json.loads(item) for item in json.loads(con.until(b"\n"))]
        assert [e["key"] for e in rows] == [
            "中", "right", "down", "drag", "up", "wheelUp", "wheelDown", "tab", "ctrlC", "escape"
        ], rows
        assert (rows[2]["kind"], rows[2]["x"], rows[2]["y"], rows[2]["button"]) == ("mouse", 60, 5, 0)
    print("9600 baud settings preserved. UTF-8, CSI, mouse, timeout and cleanup OK")
    print("Frame bytes (initial / same / one ASCII cell changed): 13 / 0 / 7")


def dashboard(launch):
    with launch("tui-dashboard") as con:
        first = con.until(b"wheel")
        assert ENTER in first and b"RPM 3300 / line" in first and b"3D / housing" in first
        assert b"\x1b[1;36m" in first
        con.send(b"\x1b[<0;7;4M")
        con.until(b"bar")
        con.send(b"\x1b[C")
        con.until(b"===")
        termios.tcsetwinsize(con.slave, (12, 36))
        con.until(b"\x1b[2J")
        compact = con.until(b"q quit")
        assert b"housing" in compact and b"RPM" not in compact
        con.send(b"\t")
        con.until(b"RPM")
        termios.tcsetwinsize(con.slave, (3, 16))
        con.until(b"resize")
        con.send(b"q")
        con.until(EXIT)
    # No defer or explicit close. Both exit paths must leave raw mode, restore
    # the cursor and alternate screen, and disable any enabled mouse tracking.
    with launch("tui-implicit", IMPORT + 'openScreen(true)\ndrawFrame("implicit")') as con:
        data = con.until(EXIT)
        assert ENTER in data and b"implicit" in data and b"\x1b[?25h" in data
        assert b"\x1b[?1002l" in data and b"\x1b[?1006l" in data
    with launch("tui-error", IMPORT + "openScreen(false)\nopenScreen(true)", error=True) as con:
        data = con.until(EXIT)
        assert ENTER in data and b"1006" not in data and b"\x1b[?25h" in data
    with launch("tui-dashboard", env={"TERM": "dumb"}) as con:
        assert b"\x1b" not in con.until(b"wheel")
    print("Example focus, resize, dumb terminal, normal and error recovery OK")


def reopen(launch):
    program = '''
import {setExitCode} from "std.process"
import {readStdin} from "std.io"
for i in 0..3 {
    openScreen(true)
    try { openScreen(false) } catch(e) { drawFrame(e) }
    drawFrame("resumed")
    if i < 2 {
        print(closeScreen())
        const text, err = readStdin(1)
        if err != null { throw err }
    }
}
setExitCode(23)
'''
    with launch("tui-reopen", IMPORT + program, exit_code=23) as con:
        for i in range(3):
            data = con.until(EXIT)
            assert data.count(ENTER) == 1 and b"openScreen: screen already open" in data, data
            assert b"resumed" in data and b"\x1b[?25h" in data, data
            assert b"\x1b[?1002l" in data and b"\x1b[?1006l" in data, data
            if i < 2:
                # Block the next open until the restored line discipline is checked.
                assert con.until(b"\n").strip() == b"true"
                assert termios.tcgetattr(con.slave) == con.initial
                con.send(con.initial[6][termios.VEOF])


def updates(launch):
    """Replay changed ASCII cells and compare each screen to the full frame."""
    rng = random.Random(717)
    frames = ["Hello\nWorld", "Hello\nWorld", "Hello\nWorl!", "Hello\nWorl", "", ""]
    for _ in range(96):
        frames.append("\n".join(
            "".join(rng.choices("ABC .", k=rng.randint(0, 92)))
            for _ in range(rng.randint(0, 8))
        ))
    commands = [IMPORT, "openScreen(false)", "const counts: i32[] = []"]
    commands.extend(f"counts.push(drawFrame({json.dumps(frame)}))" for frame in frames)
    commands.extend(["closeScreen()", "print(JSON.stringify(counts))"])
    marker = b"\x1b[0m\x1b[?25h" + EXIT
    with launch("tui-updates", "\n".join(commands)) as con:
        assert ENTER in con.until(b"\x1b[H")
        blocks = con.until(marker)
        counts = json.loads(con.until(b"\n"))
    assert counts[1] == counts[5] == 0
    screen = [list(" " * 80) for _ in range(24)]
    command = re.compile(rb"\x1b\[(\d+);(\d+)H|\x1b\[K|([ -~]+)")
    for length, frame in zip(counts, frames, strict=True):
        block, blocks = blocks[:length], blocks[length:]
        pos = 0
        while pos < length:
            match = command.match(block, pos)
            assert match is not None, (block, pos)
            if match[1]:
                y, x = int(match[1]) - 1, int(match[2]) - 1
                assert 0 <= y < 24 and 0 <= x < 80
            elif match[3]:
                data = match[3].decode("ascii")
                assert x + len(data) <= 80
                screen[y][x:x + len(data)] = data
                x += len(data)
            else:
                screen[y][x:] = [" "] * (80 - x)
            pos = match.end()
        expected = [row[:80].ljust(80) for row in frame.split("\n")]
        expected += [" " * 80] * (24 - len(expected))
        assert ["".join(row) for row in screen] == expected
    assert blocks == marker
    print(f"{len(frames)} incremental frames match full redraws")


def projections(jx):
    """Check cube vertices using a combined transform and a known radius."""
    rng = random.Random(317)
    xyz = [-1, -1, -1, 1, -1, -1, 1, 1, -1, -1, 1, -1,
           -1, -1, 1, 1, -1, 1, 1, 1, 1, -1, 1, 1]
    edges = [0, 1, 1, 2, 2, 3, 3, 0, 4, 5, 5, 6, 6, 7, 7, 4, 0, 4, 1, 5, 2, 6, 3, 7]
    commands = ['import {wireframe} from "std.tui"', f"const v={xyz}", f"const e={edges}"]
    cases = []
    for _ in range(40):
        yaw, pitch = rng.uniform(-5, 5), rng.uniform(-5, 5)
        w, h = rng.randint(2, 100), rng.randint(2, 46)
        commands.append(f"print(JSON.stringify(wireframe(v,e,{yaw},{pitch},{w},{h})))")
        sy, cy = math.sin(yaw), math.cos(yaw)
        sp, cp = math.sin(pitch), math.cos(pitch)
        expected = set()
        for x, y, z in zip(xyz[::3], xyz[1::3], xyz[2::3], strict=True):
            horizontal = x * cy + z * sy
            vertical = x * sp * sy + y * cp - z * sp * cy
            depth = 3 * math.sqrt(3) + x * cp * sy - y * sp - z * cy * cp
            k = min(w - 1, 2 * (h - 1)) * 0.7 / depth
            expected.add((int(w / 2 + 2 * horizontal * k), int(h / 2 - vertical * k)))
        cases.append((expected, w, h))
    source = "\n".join(commands)
    out = subprocess.check_output([jx, "-e", source], timeout=10)
    for (expected, w, h), text in zip(cases, out.splitlines(), strict=True):
        grid = json.loads(text).splitlines()
        assert len(grid) == h and all(len(line) == w for line in grid)
        got = {(x, y) for y, line in enumerate(grid) for x, c in enumerate(line) if c == "o"}
        assert got == expected, (got, expected)
    with TemporaryDirectory() as directory:
        elf = subprocess.run(build(jx, source, directory, "projections"), cwd=directory, env={},
                             capture_output=True, check=True, timeout=10)
        assert not elf.stderr, elf.stderr
        assert elf.stdout == out, "standalone wireframes differ from VM output"
    print(f"{len(cases)} independent 3D vertex projections match")


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    extended = "--extended" in sys.argv[2:]
    child_and_input(binary)
    coroutine_child_and_input(binary)
    for standalone, name in [(False, "VM"), (True, "Standalone ELF")]:
        launch = partial(session, binary, standalone)
        events(launch)
        dashboard(launch)
        if extended:
            reopen(launch)
            updates(launch)
        print(f"{name} terminal checks passed")
    if extended:
        projections(binary)
