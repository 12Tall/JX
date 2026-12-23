//! JXB1 bytecode std.net implementation backed by std::net and Linux poll/connect.
use super::{
    Result,
    system::secure_i32,
    value::{
        V::{self, *},
        array, dynamic, text,
    },
};
use std::cell::{Cell, RefCell};
use std::io::{self, BufRead, BufReader, Error, ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::time::{Duration, Instant};

const LIMIT: usize = 65536;
const MAX_OPEN: usize = 256;
const HEAD: usize = 16 * 1024;
const BODY: usize = 1024 * 1024;

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

pub enum Endpoint {
    Tcp(TcpStream),
    Listener(TcpListener),
    Udp(UdpSocket),
    Web(BufReader<Wire>),
}

pub struct Owner(Option<Endpoint>);

impl Owner {
    pub fn close(&mut self) -> bool {
        if self.0.take().is_none() {
            return false;
        }
        OPEN.set(OPEN.get() - 1);
        true
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.close();
    }
}

pub type Handle = Rc<RefCell<Owner>>;

fn new_socket(endpoint: Endpoint) -> io::Result<Handle> {
    if OPEN.get() >= MAX_OPEN {
        return Err(Error::other("socket limit exceeded (256)"));
    }
    OPEN.set(OPEN.get() + 1);
    Ok(Rc::new(RefCell::new(Owner(Some(endpoint)))))
}

fn with_socket<T>(handle: &Handle, f: impl FnOnce(&Endpoint) -> io::Result<T>) -> io::Result<T> {
    let owner = handle.borrow();
    f(owner.0.as_ref().ok_or_else(|| Error::other("socket closed"))?)
}

fn port(n: i32) -> io::Result<u16> {
    u16::try_from(n).map_err(|_| Error::other("port must be in 0..65535"))
}

fn address(ip: &str, n: i32) -> io::Result<SocketAddr> {
    Ok(SocketAddr::new(
        ip.parse()
            .map_err(|_| Error::other("expected numeric IP address"))?,
        port(n)?,
    ))
}

fn size(n: i32) -> io::Result<usize> {
    if !(1..=LIMIT as i32).contains(&n) {
        return Err(Error::other("receive limit must be in 1..65536"));
    }
    Ok(n as usize)
}

fn timeout(n: i32) -> io::Result<u32> {
    n.try_into()
        .map_err(|_| Error::other("expected nonnegative timeout in milliseconds"))
}

fn deadline(ms: i32) -> io::Result<Instant> {
    if ms <= 0 {
        return Err(Error::other("expected positive timeout in milliseconds"));
    }
    Ok(Instant::now() + Duration::from_millis(ms as u64))
}

fn remaining(until: Instant) -> io::Result<Duration> {
    until
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(ErrorKind::TimedOut.into())
}

fn bytes_array(data: &[u8]) -> V {
    array(data.iter().map(|&b| Int(b.into())).collect())
}

fn net_bytes(v: &V, max_len: usize) -> io::Result<Vec<u8>> {
    let Array(list) = v else {
        return Err(Error::other("expected array of bytes in 0..255"));
    };
    let items = list.items.borrow();
    if items.len() > max_len {
        return Err(Error::other("byte payload too large"));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items.iter() {
        let Int(b) = *item else {
            return Err(Error::other("expected i32 bytes in 0..255"));
        };
        if !(0..=255).contains(&b) {
            return Err(Error::other("expected i32 bytes in 0..255"));
        }
        out.push(b as u8);
    }
    Ok(out)
}

fn object<const N: usize>(entries: [(&str, V); N]) -> V {
    dynamic(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn wrong() -> Error {
    Error::other("invalid socket kind or arguments")
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

fn poll_fd(fd: i32, write: bool, timeout_ms: i32) -> io::Result<()> {
    let mut pfd = PollFd {
        fd,
        events: if write { 4 } else { 1 }, // POLLOUT / POLLIN
        revents: 0,
    };
    let ret: isize;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") 7isize => ret,
            in("rdi") &mut pfd as *mut PollFd,
            in("rsi") 1usize,
            in("rdx") timeout_ms as isize,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    if ret < 0 {
        return Err(io::Error::from_raw_os_error((-ret) as i32));
    }
    Ok(())
}

fn nonblocking_connect(addr: SocketAddr) -> io::Result<TcpStream> {
    use std::os::fd::FromRawFd;
    let domain: usize = if addr.is_ipv4() { 2 } else { 10 }; // AF_INET / AF_INET6
    let sock_type: usize = 1 | 0o4000 | 0o2000000; // SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC
    let fd: isize;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") 41isize => fd,
            in("rdi") domain,
            in("rsi") sock_type,
            in("rdx") 0usize,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    if fd < 0 {
        return Err(io::Error::from_raw_os_error((-fd) as i32));
    }
    let stream = unsafe { TcpStream::from_raw_fd(fd as i32) };
    let ret: isize = match addr {
        SocketAddr::V4(v4) => {
            #[repr(C)]
            struct SockAddrIn {
                family: u16,
                port: u16,
                addr: [u8; 4],
                zero: [u8; 8],
            }
            let raw = SockAddrIn {
                family: 2,
                port: v4.port().to_be(),
                addr: v4.ip().octets(),
                zero: [0; 8],
            };
            let mut r: isize;
            unsafe {
                core::arch::asm!(
                    "syscall",
                    inlateout("rax") 42isize => r,
                    in("rdi") fd as usize,
                    in("rsi") &raw as *const SockAddrIn,
                    in("rdx") core::mem::size_of::<SockAddrIn>(),
                    lateout("rcx") _,
                    lateout("r11") _,
                );
            }
            r
        }
        SocketAddr::V6(v6) => {
            #[repr(C)]
            struct SockAddrIn6 {
                family: u16,
                port: u16,
                flowinfo: u32,
                addr: [u8; 16],
                scope_id: u32,
            }
            let raw = SockAddrIn6 {
                family: 10,
                port: v6.port().to_be(),
                flowinfo: v6.flowinfo(),
                addr: v6.ip().octets(),
                scope_id: v6.scope_id(),
            };
            let mut r: isize;
            unsafe {
                core::arch::asm!(
                    "syscall",
                    inlateout("rax") 42isize => r,
                    in("rdi") fd as usize,
                    in("rsi") &raw as *const SockAddrIn6,
                    in("rdx") core::mem::size_of::<SockAddrIn6>(),
                    lateout("rcx") _,
                    lateout("r11") _,
                );
            }
            r
        }
    };
    if ret < 0 {
        let errno = (-ret) as i32;
        if errno != 115 && errno != 4 {
            // EINPROGRESS = 115, EINTR = 4
            return Err(io::Error::from_raw_os_error(errno));
        }
    }
    Ok(stream)
}

fn run_with_timeout(
    handle: &Handle,
    write_wait: bool,
    ms: u32,
    mut attempt: impl FnMut(&Endpoint) -> io::Result<V>,
) -> io::Result<V> {
    let until = Instant::now() + Duration::from_millis(ms.into());
    loop {
        if ms > 0 && Instant::now() >= until {
            return Ok(Null);
        }
        let fd = with_socket(handle, |s| {
            Ok(match s {
                Endpoint::Tcp(s) => s.as_raw_fd(),
                Endpoint::Listener(s) => s.as_raw_fd(),
                Endpoint::Udp(s) => s.as_raw_fd(),
                Endpoint::Web(_) => return Err(wrong()),
            })
        })?;
        match with_socket(handle, |s| attempt(s)) {
            Ok(v) => return Ok(v),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Null);
        }
        let wait_ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        if let Err(e) = poll_fd(fd, write_wait, wait_ms) && e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

pub struct Wire {
    stream: TcpStream,
    until: Instant,
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(remaining(self.until)?))?;
        self.stream.read(buf)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(remaining(self.until)?))?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn http_line(reader: &mut impl BufRead, left: &mut usize) -> io::Result<String> {
    let mut buf = Vec::new();
    let n = reader.take(*left as u64).read_until(b'\n', &mut buf)?;
    *left -= n;
    if !buf.ends_with(b"\r\n") {
        return Err(Error::other("incomplete or oversized HTTP line"));
    }
    buf.truncate(n - 2);
    if buf.iter().any(|&b| b != b'\t' && !(32..=126).contains(&b)) {
        return Err(Error::other("invalid HTTP line"));
    }
    Ok(String::from_utf8(buf).unwrap())
}

type Headers = Vec<(String, String)>;
fn http_headers(reader: &mut impl BufRead, left: &mut usize) -> io::Result<Headers> {
    let mut fields = vec![];
    loop {
        let s = http_line(reader, left)?;
        if s.is_empty() {
            return Ok(fields);
        }
        let (key, val) = s
            .split_once(':')
            .ok_or(Error::other("invalid HTTP header"))?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(Error::other("invalid HTTP field name"));
        }
        fields.push((key.to_ascii_lowercase(), val.trim().to_owned()));
    }
}

fn single<'a>(headers: &'a Headers, key: &str) -> io::Result<Option<&'a str>> {
    let mut items = headers.iter().filter(|(k, _)| k == key);
    let value = items.next().map(|(_, s)| s.as_str());
    if items.next().is_some() {
        return Err(Error::other("duplicate HTTP field"));
    }
    Ok(value)
}

fn http_body(reader: &mut impl BufRead, status: i32, fields: &Headers) -> io::Result<Vec<u8>> {
    let length = single(fields, "content-length")?;
    let encoding = single(fields, "transfer-encoding")?;
    if length.is_some() && encoding.is_some() {
        return Err(Error::other("ambiguous HTTP framing"));
    }
    if matches!(status, 204 | 304) {
        return Ok(vec![]);
    }
    let mut data = Vec::new();
    if let Some(te) = encoding {
        if !te.eq_ignore_ascii_case("chunked") {
            return Err(Error::other("unsupported transfer encoding"));
        }
        let mut left = HEAD;
        loop {
            let s = http_line(reader, &mut left)?;
            let hex = s.split(';').next().unwrap();
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::other("invalid HTTP chunk"));
            }
            let n =
                usize::from_str_radix(hex, 16).map_err(|_| Error::other("invalid HTTP chunk"))?;
            if n == 0 {
                http_headers(reader, &mut left)?;
                break;
            }
            if n > BODY - data.len() {
                return Err(Error::other("HTTP body too large"));
            }
            let offset = data.len();
            data.resize(offset + n, 0);
            reader.read_exact(&mut data[offset..])?;
            let mut end = [0; 2];
            reader.read_exact(&mut end)?;
            if end != *b"\r\n" {
                return Err(Error::other("invalid HTTP chunk ending"));
            }
        }
    } else if let Some(len) = length {
        let n = len
            .parse::<usize>()
            .map_err(|_| Error::other("invalid Content-Length"))?;
        if !len.bytes().all(|b| b.is_ascii_digit()) || n > BODY {
            return Err(Error::other("invalid or oversized Content-Length"));
        }
        data.resize(n, 0);
        reader.read_exact(&mut data)?;
    } else {
        reader.take(BODY as u64 + 1).read_to_end(&mut data)?;
        if data.len() > BODY {
            return Err(Error::other("HTTP body too large"));
        }
    }
    Ok(data)
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for block in data.chunks(3) {
        let mut group = [0; 4];
        group[1..=block.len()].copy_from_slice(block);
        let bits = u32::from_be_bytes(group);
        for i in 0..4 {
            out.push(if i > block.len() {
                '='
            } else {
                TABLE[((bits >> (18 - 6 * i)) & 63) as usize] as char
            });
        }
    }
    out
}

fn random4() -> io::Result<[u8; 4]> {
    secure_i32()
        .map(i32::to_ne_bytes)
        .map_err(|e| Error::other(e.to_string()))
}

fn ws_key() -> io::Result<String> {
    let mut bytes = [0; 16];
    for part in bytes.chunks_exact_mut(4) {
        part.copy_from_slice(&random4()?);
    }
    Ok(base64(&bytes))
}

fn ws_accept(key: &str) -> String {
    let mut blocks = [0u8; 128];
    blocks[..24].copy_from_slice(key.as_bytes());
    blocks[24..60].copy_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    blocks[60] = 0x80;
    blocks[120..].copy_from_slice(&480u64.to_be_bytes());
    let mut state = [
        0x67452301u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    for block in blocks.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (dst, chunk) in w.iter_mut().zip(block.chunks_exact(4)) {
            *dst = u32::from_be_bytes(chunk.try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in w.into_iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5a827999),
                20..40 => (b ^ c ^ d, 0x6ed9eba1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            [a, b, c, d, e] = [next, a, b.rotate_left(30), c, d];
        }
        for (v, n) in state.iter_mut().zip([a, b, c, d, e]) {
            *v = v.wrapping_add(n);
        }
    }
    base64(
        &state
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>(),
    )
}

fn ws_verify(status: i32, fields: &Headers, key: &str) -> io::Result<()> {
    let token = |name: &str, value: &str| {
        fields
            .iter()
            .any(|(k, v)| k == name && v.split(',').any(|w| w.trim().eq_ignore_ascii_case(value)))
    };
    if status != 101
        || !token("connection", "upgrade")
        || !token("upgrade", "websocket")
        || single(fields, "sec-websocket-accept")? != Some(ws_accept(key).as_str())
        || single(fields, "sec-websocket-extensions")?.is_some()
        || single(fields, "sec-websocket-protocol")?.is_some()
    {
        return Err(Error::other("invalid WebSocket upgrade"));
    }
    Ok(())
}

fn ws_send(w: &mut Wire, opcode: u8, data: &[u8]) -> io::Result<()> {
    if data.len() > BODY {
        return Err(Error::other("WebSocket message too large"));
    }
    let mut frame = Vec::with_capacity(data.len() + 14);
    frame.push(0x80 | opcode);
    match data.len() {
        0..=125 => frame.push(0x80 | data.len() as u8),
        126..=65535 => {
            frame.push(0xfe);
            frame.extend((data.len() as u16).to_be_bytes());
        }
        _ => {
            frame.push(0xff);
            frame.extend((data.len() as u64).to_be_bytes());
        }
    }
    let mask = random4()?;
    frame.extend(mask);
    frame.extend(data.iter().enumerate().map(|(i, &b)| b ^ mask[i % 4]));
    w.write_all(&frame)
}

fn ws_read(reader: &mut BufReader<Wire>, closing: bool) -> io::Result<V> {
    let mut message = Vec::new();
    let mut fragment = false;
    loop {
        remaining(reader.get_ref().until)?;
        let mut head = [0; 2];
        reader.read_exact(&mut head)?;
        let fin = head[0] & 128 != 0;
        let op = head[0] & 15;
        let code = head[1] & 127;
        if head[0] & 112 != 0 || head[1] & 128 != 0 || (op >= 8 && (!fin || code > 125)) {
            return Err(Error::other("invalid WebSocket frame"));
        }
        let len = match code {
            126 => {
                let mut b = [0; 2];
                reader.read_exact(&mut b)?;
                u16::from_be_bytes(b) as u64
            }
            127 => {
                let mut b = [0; 8];
                reader.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            _ => u64::from(code),
        };
        if (code == 126 && len < 126) || (code == 127 && len < 65536) || len > BODY as u64 {
            return Err(Error::other("invalid WebSocket frame length"));
        }
        if op >= 8 {
            let mut data = vec![0; len as usize];
            reader.read_exact(&mut data)?;
            match op {
                8 => {
                    if data.len() == 1
                        || (data.len() >= 2
                            && (!matches!(
                                u16::from_be_bytes([data[0], data[1]]),
                                1000..=1003 | 1007..=1014 | 3000..=4999
                            ) || std::str::from_utf8(&data[2..]).is_err()))
                    {
                        return Err(Error::other("invalid WebSocket close"));
                    }
                    if !closing {
                        ws_send(reader.get_mut(), 8, &data)?;
                    }
                    return Ok(Null);
                }
                9 => ws_send(reader.get_mut(), 10, &data)?,
                10 => (),
                _ => return Err(Error::other("unknown WebSocket control frame")),
            }
            continue;
        }
        if op != u8::from(!fragment) {
            return Err(Error::other("expected WebSocket text or continuation"));
        }
        let offset = message.len();
        if len as usize > BODY - offset {
            return Err(Error::other("WebSocket message too large"));
        }
        message.resize(offset + len as usize, 0);
        reader.read_exact(&mut message[offset..])?;
        fragment = !fin;
        if fin {
            let s = String::from_utf8(message)
                .map_err(|_| Error::other("invalid WebSocket UTF-8"))?;
            if !closing {
                return Ok(text(s));
            }
            message = Vec::new();
        }
    }
}

fn web_request(host: &str, n: i32, path: &str, ms: i32, upgrade: bool) -> io::Result<V> {
    let port = port(n)?;
    let authority = if let Ok(ip) = host.parse::<IpAddr>() {
        SocketAddr::new(ip, port).to_string()
    } else {
        if host.is_empty()
            || host.len() > 253
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
        {
            return Err(Error::other("invalid HTTP host"));
        }
        format!("{host}:{port}")
    };
    if !path.starts_with('/')
        || path.len() > 4096
        || !path.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
    {
        return Err(Error::other(
            "expected an ASCII origin-form path up to 4096 bytes",
        ));
    }
    let until = deadline(ms)?;
    let addresses: Vec<_> = (host, port).to_socket_addrs()?.collect();
    let mut stream = None;
    let mut last_err = None;
    for addr in addresses {
        match TcpStream::connect_timeout(&addr, remaining(until)?) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let stream = stream.ok_or_else(|| last_err.unwrap_or_else(|| Error::other("connect failed")))?;
    let mut wire = Wire { stream, until };
    let key = if upgrade { Some(ws_key()?) } else { None };
    let req = if let Some(key) = &key {
        format!(
            "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
    } else {
        format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
    };
    wire.write_all(req.as_bytes())?;
    let mut reader = BufReader::new(wire);
    let mut left = HEAD;
    let status_line = http_line(&mut reader, &mut left)?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let code_str = parts.next().unwrap_or("");
    if version != "HTTP/1.1"
        || code_str.len() != 3
        || !code_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::other("invalid HTTP status line"));
    }
    let status: i32 = code_str.parse().unwrap();
    let fields = http_headers(&mut reader, &mut left)?;
    if let Some(key) = key {
        ws_verify(status, &fields, &key)?;
        return Ok(Socket(new_socket(Endpoint::Web(reader))?));
    }
    let body_bytes = http_body(&mut reader, status, &fields)?;
    let body_str =
        String::from_utf8(body_bytes).map_err(|_| Error::other("invalid UTF-8 HTTP body"))?;
    Ok(object([("status", Int(status)), ("body", text(body_str))]))
}

pub fn call(op: &str, args: &[V]) -> Result<V> {
    execute(op, args).map_err(|e| format!("{op}: {e}"))
}

fn execute(op: &str, args: &[V]) -> io::Result<V> {
    match (op, args) {
        ("resolve", [Text(host)]) => {
            let mut ips = Vec::<IpAddr>::new();
            for a in (host.as_ref(), 0).to_socket_addrs()? {
                if !ips.contains(&a.ip()) {
                    ips.push(a.ip());
                }
                if ips.len() >= 64 {
                    break;
                }
            }
            Ok(array(
                ips.into_iter().map(|ip| text(ip.to_string())).collect(),
            ))
        }
        ("tcpListen", [Text(host), Int(n)]) => {
            let s = TcpListener::bind(address(host, *n)?)?;
            s.set_nonblocking(true)?;
            Ok(Socket(new_socket(Endpoint::Listener(s))?))
        }
        ("tcpConnect", [Text(host), Int(n), Int(ms)]) => {
            let addr = address(host, *n)?;
            let ms = timeout(*ms)?;
            let stream = nonblocking_connect(addr)?;
            let handle = new_socket(Endpoint::Tcp(stream))?;
            run_with_timeout(&handle, true, ms, |ep| match ep {
                Endpoint::Tcp(s) => {
                    if let Some(err) = s.take_error()? {
                        return Err(err);
                    }
                    match s.peer_addr() {
                        Ok(_) => Ok(Socket(handle.clone())),
                        Err(e) if e.kind() == ErrorKind::NotConnected => {
                            Err(ErrorKind::WouldBlock.into())
                        }
                        Err(e) => Err(e),
                    }
                }
                _ => Err(wrong()),
            })
        }
        ("tcpAccept", [Socket(handle), Int(ms)]) => {
            let ms = timeout(*ms)?;
            run_with_timeout(handle, false, ms, |ep| match ep {
                Endpoint::Listener(l) => {
                    let (s, _) = l.accept()?;
                    s.set_nonblocking(true)?;
                    Ok(Socket(new_socket(Endpoint::Tcp(s))?))
                }
                _ => Err(wrong()),
            })
        }
        ("tcpSend", [Socket(handle), data, Int(ms)]) => {
            let buf = net_bytes(data, LIMIT)?;
            let ms = timeout(*ms)?;
            run_with_timeout(handle, true, ms, |ep| match ep {
                Endpoint::Tcp(s) => {
                    let mut stream = s;
                    let n = stream.write(&buf)?;
                    if n == 0 && !buf.is_empty() {
                        return Err(ErrorKind::WriteZero.into());
                    }
                    Ok(Int(n as i32))
                }
                _ => Err(wrong()),
            })
        }
        ("tcpReceive", [Socket(handle), Int(limit), Int(ms)]) => {
            let limit = size(*limit)?;
            let ms = timeout(*ms)?;
            run_with_timeout(handle, false, ms, |ep| match ep {
                Endpoint::Tcp(s) => {
                    let mut buf = vec![0; limit];
                    let mut stream = s;
                    let n = stream.read(&mut buf)?;
                    Ok(bytes_array(&buf[..n]))
                }
                _ => Err(wrong()),
            })
        }
        ("udpBind", [Text(host), Int(n)]) => {
            let s = UdpSocket::bind(address(host, *n)?)?;
            s.set_nonblocking(true)?;
            Ok(Socket(new_socket(Endpoint::Udp(s))?))
        }
        ("udpSendTo", [Socket(handle), Text(host), Int(n), data, Int(ms)]) => {
            let addr = address(host, *n)?;
            let buf = net_bytes(data, 65507)?;
            let ms = timeout(*ms)?;
            run_with_timeout(handle, true, ms, |ep| match ep {
                Endpoint::Udp(s) => Ok(Int(s.send_to(&buf, addr)? as i32)),
                _ => Err(wrong()),
            })
        }
        ("udpReceive", [Socket(handle), Int(limit), Int(ms)]) => {
            let limit = size(*limit)?;
            let ms = timeout(*ms)?;
            run_with_timeout(handle, false, ms, |ep| match ep {
                Endpoint::Udp(s) => {
                    let mut buf = vec![0; limit + 1];
                    let (n, from) = s.recv_from(&mut buf)?;
                    if n > limit {
                        return Err(Error::other("datagram exceeds receive limit"));
                    }
                    Ok(object([
                        ("host", text(from.ip().to_string())),
                        ("port", Int(from.port().into())),
                        ("bytes", bytes_array(&buf[..n])),
                    ]))
                }
                _ => Err(wrong()),
            })
        }
        ("localPort", [Socket(handle)]) => with_socket(handle, |ep| {
            let addr = match ep {
                Endpoint::Listener(s) => s.local_addr(),
                Endpoint::Tcp(s) => s.local_addr(),
                Endpoint::Web(s) => s.get_ref().stream.local_addr(),
                Endpoint::Udp(s) => s.local_addr(),
            }?;
            Ok(Int(addr.port().into()))
        }),
        ("peerHost" | "peerPort", [Socket(handle)]) => with_socket(handle, |ep| {
            let s = match ep {
                Endpoint::Tcp(s) => s,
                Endpoint::Web(w) => &w.get_ref().stream,
                _ => return Err(wrong()),
            };
            let addr = s.peer_addr()?;
            Ok(if op == "peerPort" {
                Int(addr.port().into())
            } else {
                text(addr.ip().to_string())
            })
        }),
        ("tcpShutdownWrite", [Socket(handle)]) => with_socket(handle, |ep| {
            let Endpoint::Tcp(stream) = ep else {
                return Err(wrong());
            };
            stream.shutdown(Shutdown::Write)?;
            Ok(Bool(true))
        }),
        ("closeSocket", [Socket(handle)]) => Ok(Bool(handle.borrow_mut().close())),
        ("httpGet", [Text(host), Int(n), Text(path), Int(ms)]) => {
            web_request(host, *n, path, *ms, false)
        }
        ("wsConnect", [Text(host), Int(n), Text(path), Int(ms)]) => {
            web_request(host, *n, path, *ms, true)
        }
        ("wsSendText" | "wsReadText" | "wsClose", args) => {
            let (handle, txt, ms) = match (op, args) {
                ("wsSendText", [Socket(h), Text(t), Int(ms)]) => (h, t.as_ref(), *ms),
                ("wsReadText", [Socket(h), Int(ms)]) => (h, "", *ms),
                ("wsClose", [Socket(h), Int(ms)]) => (h, "", *ms),
                _ => return Err(wrong()),
            };
            let until = deadline(ms)?;
            let mut owner = handle.borrow_mut();
            let Some(Endpoint::Web(reader)) = &mut owner.0 else {
                return Err(wrong());
            };
            reader.get_mut().until = until;
            let result = match op {
                "wsSendText" => {
                    ws_send(reader.get_mut(), 1, txt.as_bytes()).map(|_| Bool(true))
                }
                "wsReadText" => ws_read(reader, false),
                "wsClose" => ws_send(reader.get_mut(), 8, &1000u16.to_be_bytes())
                    .and_then(|_| ws_read(reader, true))
                    .map(|_| Bool(true)),
                _ => unreachable!(),
            };
            if matches!(result, Err(_) | Ok(Null)) || op == "wsClose" {
                owner.close();
            }
            result
        }
        _ => Err(wrong()),
    }
}
