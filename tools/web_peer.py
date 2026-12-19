"""Independent HTTP and WebSocket loopback peer for tests/cli/network.rs."""
import base64
import hashlib
from pathlib import Path
import socket
import subprocess
import sys
import tempfile


def check(condition, message):
    if not condition:
        raise ValueError(message)


def read_frame(stream, opcode, expected):
    head = stream.read(2)
    check(len(head) == 2 and head[0] == 128 + opcode and head[1] & 128, "expected masked final frame")
    size = head[1] & 127
    if size >= 126:
        size = int.from_bytes(stream.read(2 if size == 126 else 8), "big")
    check(size == len(expected), f"unexpected frame size {size}")
    mask = stream.read(4)
    data = stream.read(size)
    check(bytes(b ^ mask[i % 4] for i, b in enumerate(data)) == expected, "wrong frame payload")


def upgrade(peer, stream, headers, mode):
    key = headers[b"sec-websocket-key"]
    check(len(base64.b64decode(key, validate=True)) == 16, "invalid client nonce")
    check(headers[b"sec-websocket-version"] == b"13" and headers[b"upgrade"].lower() == b"websocket"
          and headers[b"connection"].lower() == b"upgrade", "bad upgrade request")
    accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
    if mode == "reject":
        accept = b"wrong"
    response = (b"HTTP/1.1 101 Switching Protocols\r\nConnection: keep-alive, Upgrade\r\n"
                b"Upgrade: websocket\r\nSec-WebSocket-Accept: " + accept + b"\r\n\r\n")
    if mode == "reject":
        peer.sendall(response)
    elif mode == "mask":
        peer.sendall(response + b"\x81\x80abcd")
    elif mode == "closing":
        peer.sendall(response + b"\x88\x02\x03\xe8")
        read_frame(stream, 8, b"\x03\xe8")
    else:
        # Coalesce headers, a split UTF-8 sequence and a ping, then send
        # the final continuation only once the pong arrives.
        peer.sendall(response + b"\x01\x02A\xe6\x89\x01!")
        read_frame(stream, 1, b"x" * 130)
        read_frame(stream, 10, b"!")
        peer.sendall(b"\x80\x02\xb5\xb7")
        read_frame(stream, 8, b"\x03\xe8")
        peer.sendall(b"\x88\x02\x03\xe8")


def exchange(jx, cwd, mode, script, expected, error=None):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(5)
        port = listener.getsockname()[1]
        (cwd / "web.jx").write_text(script.replace("PORT", str(port)), encoding="utf-8")
        with subprocess.Popen([jx, "run", "web.jx"], cwd=cwd, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
            try:
                peer, _ = listener.accept()
                with peer, peer.makefile("rb") as stream:
                    peer.settimeout(5)
                    check(stream.readline(256) == b"GET /test?q=1 HTTP/1.1\r\n", "bad request line")
                    headers = {}
                    while True:
                        line = stream.readline(1024)
                        if line == b"\r\n":
                            break
                        key, value = line.split(b":", 1)
                        headers[key.lower()] = value.strip()
                    check(headers[b"host"] == f"127.0.0.1:{port}".encode(), "bad Host")
                    if mode == "stall":
                        check(not stream.read(1), "expected close after timeout")
                    elif isinstance(mode, bytes):
                        for offset in range(0, len(mode), 7):
                            peer.sendall(mode[offset:offset + 7])
                    else:
                        upgrade(peer, stream, headers, mode)
                out, err = child.communicate(timeout=5)
            finally:
                if child.poll() is None:
                    child.kill()
            check(child.returncode == int(bool(error)) and out == expected and
                  (error in err if error else not err), f"{mode}: {out!r} {err!r}")


def run(jx, cwd):
    get = '''import {httpGet} from "std.net"
const r=httpGet("127.0.0.1",PORT,"/test?q=1",3000)
print(r.status,r.body)'''
    ok = b"HTTP/1.1 200 OK\r\n"
    exchange(jx, cwd, ok + b"Content-Length: 2\r\n\r\n42", get, b"200 42\n")
    exchange(jx, cwd, b"HTTP/1.1 404 Missing\r\n\r\nmissing", get, b"404 missing\n")
    exchange(jx, cwd, b"HTTP/1.1 100 Continue\r\n\r\n" + ok + b"Transfer-Encoding: chunked\r\n\r\n"
             b"1\r\n4\r\n1;part=2\r\n2\r\n0\r\nX-End: yes\r\n\r\n", get, b"200 42\n")
    exchange(jx, cwd, ok + b"Content-Length: 4\r\n\r\n42", get, b"", b"httpGet:")
    exchange(jx, cwd, ok + b"Content-Length: 1048577\r\n\r\n", get, b"", b"oversized Content-Length")
    exchange(jx, cwd, "stall", get.replace("3000", "250"), b"", b"network timeout")
    ws = '''import {wsConnect,wsSendText,wsReadText,wsClose,closeSocket} from "std.net"
const w=wsConnect("127.0.0.1",PORT,"/test?q=1",3000)
'''
    exchange(jx, cwd, "reject", ws, b"", b"invalid WebSocket upgrade")
    exchange(jx, cwd, "mask", ws + "print(wsReadText(w,3000))", b"", b"invalid WebSocket frame")
    exchange(jx, cwd, "closing", ws + "print(wsReadText(w,3000)==null,closeSocket(w))", b"true false\n")
    exchange(jx, cwd, "text", ws + f'print(wsSendText(w,"{"x" * 130}",3000))\n'
             'print(wsReadText(w,3000))\nprint(wsClose(w,3000),closeSocket(w))',
             "true\nA海\ntrue false\n".encode())


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
