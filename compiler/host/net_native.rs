//! Freestanding Linux x86-64 std.net adapter for self-hosted ELF binaries.
#![no_std]
#![no_main]
include!("library_abi.rs");

use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

const MAX_OPEN: usize = 256;
const LIMIT: usize = 65536;
const HEAD: usize = 16 * 1024;
const BODY: usize = 1024 * 1024;
const SOCKET_TAG: u64 = 65541;

const AF_INET: i32 = 2;
const AF_INET6: i32 = 10;
const SOCK_STREAM: i32 = 1;
const SOCK_DGRAM: i32 = 2;
const SOCK_NONBLOCK: i32 = 0o4000;
const SOCK_CLOEXEC: i32 = 0o2000000;
const SOL_SOCKET: i32 = 1;
const SO_REUSEADDR: i32 = 2;
const SO_ERROR: i32 = 4;
const SHUT_WR: i32 = 1;
const MSG_NOSIGNAL: usize = 0x4000;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0o4000;

const EAGAIN: i32 = 11;
const EINTR: i32 = 4;
const EINPROGRESS: i32 = 115;

const KIND_EMPTY: u16 = 0;
const KIND_TCP: u16 = 1;
const KIND_LISTENER: u16 = 2;
const KIND_UDP: u16 = 3;
const KIND_WEB: u16 = 4;

static OPS: [(&str, usize); 19] = [
    ("resolve", 1),
    ("tcpListen", 2),
    ("tcpConnect", 3),
    ("tcpAccept", 2),
    ("tcpSend", 3),
    ("tcpReceive", 3),
    ("udpBind", 2),
    ("udpSendTo", 5),
    ("udpReceive", 3),
    ("localPort", 1),
    ("peerHost", 1),
    ("peerPort", 1),
    ("tcpShutdownWrite", 1),
    ("closeSocket", 1),
    ("httpGet", 4),
    ("wsConnect", 4),
    ("wsSendText", 3),
    ("wsReadText", 2),
    ("wsClose", 2),
];

#[repr(C)]
struct WsBuf {
    buf: Vec<u8>,
    pos: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Slot {
    fd: i32,
    kind: u16,
    serial: u16,
    ws: *mut WsBuf,
}

#[repr(C)]
struct NetState {
    slots: [Slot; MAX_OPEN],
    open: usize,
    next_gen: u16,
}

#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrIn {
    family: u16,
    port: u16,
    addr: [u8; 4],
    zero: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrIn6 {
    family: u16,
    port: u16,
    flowinfo: u32,
    addr: [u8; 16],
    scope_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union SockAddrRaw {
    family: u16,
    v4: SockAddrIn,
    v6: SockAddrIn6,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ip {
    V4([u8; 4]),
    V6([u8; 16]),
}

impl Ip {
    fn format(&self) -> String {
        match self {
            Ip::V4(b) => format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]),
            Ip::V6(b) => {
                let mut groups = [0u16; 8];
                for i in 0..8 {
                    groups[i] = u16::from_be_bytes([b[2 * i], b[2 * i + 1]]);
                }
                let mut best_start = 8;
                let mut best_len = 0;
                let mut cur_start = 0;
                let mut cur_len = 0;
                for i in 0..8 {
                    if groups[i] == 0 {
                        if cur_len == 0 {
                            cur_start = i;
                        }
                        cur_len += 1;
                        if cur_len > best_len {
                            best_start = cur_start;
                            best_len = cur_len;
                        }
                    } else {
                        cur_len = 0;
                    }
                }
                if best_len < 2 {
                    best_start = 8;
                    best_len = 0;
                }
                let mut out = String::new();
                let mut i = 0;
                while i < 8 {
                    if i == best_start {
                        out.push_str("::");
                        i += best_len;
                        continue;
                    }
                    if i > 0 && !(i == best_start + best_len && best_len > 0) {
                        out.push(':');
                    }
                    out.push_str(&format!("{:x}", groups[i]));
                    i += 1;
                }
                out
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Addr {
    ip: Ip,
    port: u16,
}

impl Addr {
    fn to_raw(self) -> (SockAddrRaw, u32) {
        match self.ip {
            Ip::V4(addr) => (
                SockAddrRaw {
                    v4: SockAddrIn {
                        family: AF_INET as u16,
                        port: self.port.to_be(),
                        addr,
                        zero: [0; 8],
                    },
                },
                core::mem::size_of::<SockAddrIn>() as u32,
            ),
            Ip::V6(addr) => (
                SockAddrRaw {
                    v6: SockAddrIn6 {
                        family: AF_INET6 as u16,
                        port: self.port.to_be(),
                        flowinfo: 0,
                        addr,
                        scope_id: 0,
                    },
                },
                core::mem::size_of::<SockAddrIn6>() as u32,
            ),
        }
    }

    fn from_raw(raw: &SockAddrRaw) -> Result<Self, &'static str> {
        unsafe {
            match raw.family as i32 {
                AF_INET => Ok(Addr {
                    ip: Ip::V4(raw.v4.addr),
                    port: u16::from_be(raw.v4.port),
                }),
                AF_INET6 => Ok(Addr {
                    ip: Ip::V6(raw.v6.addr),
                    port: u16::from_be(raw.v6.port),
                }),
                _ => Err("unsupported address family"),
            }
        }
    }

    fn authority(self) -> String {
        match self.ip {
            Ip::V4(_) => format!("{}:{}", self.ip.format(), self.port),
            Ip::V6(_) => format!("[{}]:{}", self.ip.format(), self.port),
        }
    }
}

unsafe fn sys1(n: usize, a1: usize) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}
unsafe fn sys2(n: usize, a1: usize, a2: usize) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, in("rsi") a2, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}
unsafe fn sys3(n: usize, a1: usize, a2: usize, a3: usize) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, in("rsi") a2, in("rdx") a3, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}
unsafe fn sys4(n: usize, a1: usize, a2: usize, a3: usize, a4: usize) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, in("rsi") a2, in("rdx") a3, in("r10") a4, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}
unsafe fn sys5(n: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, in("rsi") a2, in("rdx") a3, in("r10") a4, in("r8") a5, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}
unsafe fn sys6(
    n: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
) -> isize {
    let r: isize;
    unsafe {
        asm!("syscall", inlateout("rax") n => r, in("rdi") a1, in("rsi") a2, in("rdx") a3, in("r10") a4, in("r8") a5, in("r9") a6, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}

fn now_ns() -> u64 {
    let mut ts = Timespec { sec: 0, nsec: 0 };
    unsafe { sys2(228, 1, &mut ts as *mut Timespec as usize) };
    (ts.sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.nsec as u64)
}

fn err_msg(errno: i32) -> &'static str {
    match errno {
        11 => "would block",
        13 => "permission denied",
        98 => "address in use",
        99 => "address not available",
        104 => "connection reset",
        110 => "timed out",
        111 => "connection refused",
        113 => "host unreachable",
        32 => "broken pipe",
        _ => "network system error",
    }
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut count = 0;
    for part in s.split('.') {
        if count >= 4 || part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        let v: u8 = part.parse().ok()?;
        out[count] = v;
        count += 1;
    }
    (count == 4).then_some(out)
}

fn parse_ipv6(s: &str) -> Option<[u8; 16]> {
    if !s.contains(':') {
        return None;
    }
    let (left, right) = match s.split_once("::") {
        Some((l, r)) => {
            if r.contains("::") {
                return None;
            }
            (l, Some(r))
        }
        None => (s, None),
    };
    let mut lvals = Vec::new();
    if !left.is_empty() {
        for p in left.split(':') {
            if p.is_empty() || p.len() > 4 {
                return None;
            }
            lvals.push(u16::from_str_radix(p, 16).ok()?);
        }
    }
    let mut rvals = Vec::new();
    if let Some(r) = right {
        if !r.is_empty() {
            for p in r.split(':') {
                if p.is_empty() || p.len() > 4 {
                    return None;
                }
                rvals.push(u16::from_str_radix(p, 16).ok()?);
            }
        }
        if lvals.len() + rvals.len() > 7 {
            return None;
        }
    } else if lvals.len() != 8 {
        return None;
    }
    let mut out = [0u8; 16];
    let zeros = 8 - lvals.len() - rvals.len();
    let mut idx = 0;
    for v in lvals {
        let b = v.to_be_bytes();
        out[idx * 2] = b[0];
        out[idx * 2 + 1] = b[1];
        idx += 1;
    }
    idx += zeros;
    for v in rvals {
        let b = v.to_be_bytes();
        out[idx * 2] = b[0];
        out[idx * 2 + 1] = b[1];
        idx += 1;
    }
    Some(out)
}

fn parse_ip(s: &str) -> Option<Ip> {
    if let Some(v4) = parse_ipv4(s) {
        Some(Ip::V4(v4))
    } else {
        parse_ipv6(s).map(Ip::V6)
    }
}

fn port(n: i32) -> Result<u16, &'static str> {
    u16::try_from(n).map_err(|_| "port must be in 0..65535")
}

fn address(ip: &str, n: i32) -> Result<Addr, &'static str> {
    Ok(Addr {
        ip: parse_ip(ip).ok_or("expected numeric IP address")?,
        port: port(n)?,
    })
}

fn size(n: i32) -> Result<usize, &'static str> {
    if !(1..=LIMIT as i32).contains(&n) {
        return Err("receive limit must be in 1..65536");
    }
    Ok(n as usize)
}

fn timeout_ms(n: i32) -> Result<u32, &'static str> {
    n.try_into()
        .map_err(|_| "expected nonnegative timeout in milliseconds")
}

fn deadline_ns(ms: i32) -> Result<u64, &'static str> {
    if ms <= 0 {
        return Err("expected positive timeout in milliseconds");
    }
    Ok(now_ns().saturating_add((ms as u64).saturating_mul(1_000_000)))
}

fn set_nonblocking(fd: i32, nb: bool) {
    let flags = unsafe { sys2(72, fd as usize, F_GETFL as usize) };
    if flags >= 0 {
        let next = if nb {
            (flags as i32) | O_NONBLOCK
        } else {
            (flags as i32) & !O_NONBLOCK
        };
        unsafe { sys3(72, fd as usize, F_SETFL as usize, next as usize) };
    }
}

fn poll_fd(fd: i32, write: bool, wait_ms: i32) -> Result<(), &'static str> {
    let mut pfd = PollFd {
        fd,
        events: if write { 4 } else { 1 },
        revents: 0,
    };
    let r = unsafe { sys3(7, &mut pfd as *mut PollFd as usize, 1, wait_ms as usize) };
    if r < 0 {
        let e = (-r) as i32;
        if e != EINTR {
            return Err(err_msg(e));
        }
    }
    Ok(())
}

fn read_small_file(path: &[u8]) -> Option<Vec<u8>> {
    let fd = unsafe { sys4(257, (-100isize) as usize, path.as_ptr() as usize, 0, 0) };
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = unsafe { sys3(0, fd as usize, buf.as_mut_ptr() as usize, buf.len()) };
        if n <= 0 || out.len() > 65536 {
            break;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    unsafe { sys1(3, fd as usize) };
    Some(out)
}

fn resolve_host(host: &str) -> Result<Vec<Ip>, String> {
    if let Some(ip) = parse_ip(host) {
        return Ok(vec![ip]);
    }
    let mut ips = Vec::new();
    if let Some(bytes) = read_small_file(b"/etc/hosts\0") {
        let text = core::str::from_utf8(&bytes).unwrap_or("");
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(ip_str) = parts.next() else {
                continue;
            };
            let Some(ip) = parse_ip(ip_str) else {
                continue;
            };
            if parts.any(|name| name.eq_ignore_ascii_case(host)) && !ips.contains(&ip) {
                ips.push(ip);
                if ips.len() >= 64 {
                    return Ok(ips);
                }
            }
        }
    }
    if !ips.is_empty() {
        return Ok(ips);
    }
    let mut servers = Vec::new();
    if let Some(bytes) = read_small_file(b"/etc/resolv.conf\0") {
        let text = core::str::from_utf8(&bytes).unwrap_or("");
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let mut parts = line.split_whitespace();
            if parts.next() == Some("nameserver")
                && let Some(ip_str) = parts.next()
                && let Some(ip) = parse_ip(ip_str)
            {
                servers.push(ip);
            }
        }
    }
    if servers.is_empty() {
        servers.push(Ip::V4([127, 0, 0, 1]));
    }
    for qtype in [1u16, 28u16] {
        if ips.len() >= 64 {
            break;
        }
        let mut pkt = Vec::with_capacity(64);
        let id = (now_ns() as u16) ^ (qtype * 17);
        pkt.extend_from_slice(&id.to_be_bytes());
        pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // RD=1
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
        pkt.extend_from_slice(&[0; 6]);
        let mut valid_name = !host.is_empty() && host.len() <= 253;
        for label in host.trim_end_matches('.').split('.') {
            if label.is_empty() || label.len() > 63 {
                valid_name = false;
                break;
            }
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        if !valid_name {
            return Err("invalid host name".into());
        }
        pkt.push(0);
        pkt.extend_from_slice(&qtype.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
        for &srv in &servers {
            let dom = match srv {
                Ip::V4(_) => AF_INET,
                Ip::V6(_) => AF_INET6,
            };
            let fd = unsafe {
                sys3(
                    41,
                    dom as usize,
                    (SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC) as usize,
                    0,
                )
            };
            if fd < 0 {
                continue;
            }
            let (raw, raw_len) = Addr { ip: srv, port: 53 }.to_raw();
            let sent = unsafe {
                sys6(
                    44,
                    fd as usize,
                    pkt.as_ptr() as usize,
                    pkt.len(),
                    0,
                    &raw as *const SockAddrRaw as usize,
                    raw_len as usize,
                )
            };
            if sent == pkt.len() as isize {
                let _ = poll_fd(fd as i32, false, 1500);
                let mut resp = [0u8; 512];
                let n = unsafe { sys6(45, fd as usize, resp.as_mut_ptr() as usize, resp.len(), 0, 0, 0) };
                if n >= 12 && u16::from_be_bytes([resp[0], resp[1]]) == id {
                    let qd = u16::from_be_bytes([resp[4], resp[5]]) as usize;
                    let an = u16::from_be_bytes([resp[6], resp[7]]) as usize;
                    let mut pos = 12;
                    let skip_name = |p: &mut usize| -> bool {
                        let mut steps = 0;
                        while *p < n as usize && steps < 128 {
                            let len = resp[*p];
                            if len == 0 {
                                *p += 1;
                                return true;
                            }
                            if len & 0xc0 == 0xc0 {
                                *p += 2;
                                return *p <= n as usize;
                            }
                            *p += 1 + len as usize;
                            steps += 1;
                        }
                        false
                    };
                    let mut ok = true;
                    for _ in 0..qd {
                        if !skip_name(&mut pos) || pos + 4 > n as usize {
                            ok = false;
                            break;
                        }
                        pos += 4;
                    }
                    if ok {
                        for _ in 0..an {
                            if !skip_name(&mut pos) || pos + 10 > n as usize {
                                break;
                            }
                            let rtype = u16::from_be_bytes([resp[pos], resp[pos + 1]]);
                            let rdlen = u16::from_be_bytes([resp[pos + 8], resp[pos + 9]]) as usize;
                            pos += 10;
                            if pos + rdlen > n as usize {
                                break;
                            }
                            if rtype == 1 && rdlen == 4 {
                                let ip = Ip::V4([resp[pos], resp[pos + 1], resp[pos + 2], resp[pos + 3]]);
                                if !ips.contains(&ip) && ips.len() < 64 {
                                    ips.push(ip);
                                }
                            } else if rtype == 28 && rdlen == 16 {
                                let mut b = [0u8; 16];
                                b.copy_from_slice(&resp[pos..pos + 16]);
                                let ip = Ip::V6(b);
                                if !ips.contains(&ip) && ips.len() < 64 {
                                    ips.push(ip);
                                }
                            }
                            pos += rdlen;
                        }
                    }
                }
            }
            unsafe { sys1(3, fd as usize) };
            if !ips.is_empty() {
                break;
            }
        }
    }
    if ips.is_empty() {
        return Err("failed to resolve host".into());
    }
    Ok(ips)
}

fn int_val(n: i32) -> u64 {
    n as u32 as u64
}
fn bool_val(b: bool) -> u64 {
    (1u64 << 32) | (b as u64)
}
fn null_val() -> u64 {
    2u64 << 32
}
fn str_arg<'a>(v: u64) -> Result<&'a str, &'static str> {
    if v >> 32 != 3 {
        return Err("expected string argument");
    }
    let p = v as u32 as usize;
    unsafe {
        let n = ((p + 4) as *const u32).read_unaligned() as usize;
        let bytes = core::slice::from_raw_parts((p + 8) as *const u8, n);
        core::str::from_utf8(bytes).map_err(|_| "invalid UTF-8 string")
    }
}
fn int_arg(v: u64) -> Result<i32, &'static str> {
    if v >> 32 != 0 {
        return Err("expected i32 argument");
    }
    Ok(v as i32)
}
fn bytes_arg(v: u64, max_len: usize) -> Result<Vec<u8>, &'static str> {
    if v >> 32 != 4 {
        return Err("expected byte array");
    }
    let p = v as u32 as usize;
    unsafe {
        let n = (p as *const u32).read_unaligned() as usize;
        if n > max_len {
            return Err("byte payload too large");
        }
        let items = ((p + 8) as *const *const u64).read_unaligned();
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let item = items.add(i).read_unaligned();
            if item >> 32 != 0 {
                return Err("expected byte in 0..255");
            }
            let b = item as i32;
            if !(0..=255).contains(&b) {
                return Err("expected byte in 0..255");
            }
            out.push(b as u8);
        }
        Ok(out)
    }
}

impl NetState {
    fn alloc_slot(&mut self, fd: i32, kind: u16, ws: *mut WsBuf) -> Result<u64, &'static str> {
        if self.open >= MAX_OPEN {
            unsafe { sys1(3, fd as usize) };
            return Err("socket limit exceeded (256)");
        }
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.kind == KIND_EMPTY {
                self.next_gen = self.next_gen.wrapping_add(1).max(1);
                slot.fd = fd;
                slot.kind = kind;
                slot.serial = self.next_gen;
                slot.ws = ws;
                self.open += 1;
                return Ok((SOCKET_TAG << 32) | ((slot.serial as u64) << 8) | (i as u64));
            }
        }
        unsafe { sys1(3, fd as usize) };
        Err("socket limit exceeded (256)")
    }

    fn get_slot(&mut self, v: u64) -> Result<&mut Slot, &'static str> {
        if v >> 32 != SOCKET_TAG {
            return Err("expected socket");
        }
        let idx = (v & 0xff) as usize;
        let serial = ((v >> 8) & 0xffff) as u16;
        let slot = &mut self.slots[idx];
        if slot.kind == KIND_EMPTY || slot.serial != serial {
            return Err("socket closed");
        }
        Ok(slot)
    }

    fn close_val(&mut self, v: u64) -> Result<bool, &'static str> {
        if v >> 32 != SOCKET_TAG {
            return Err("expected socket");
        }
        let idx = (v & 0xff) as usize;
        let serial = ((v >> 8) & 0xffff) as u16;
        let slot = &mut self.slots[idx];
        if slot.kind == KIND_EMPTY || slot.serial != serial {
            return Ok(false);
        }
        unsafe { sys1(3, slot.fd as usize) };
        if !slot.ws.is_null() {
            unsafe { drop(alloc::boxed::Box::from_raw(slot.ws)) };
        }
        slot.fd = -1;
        slot.kind = KIND_EMPTY;
        slot.ws = core::ptr::null_mut();
        self.open -= 1;
        Ok(true)
    }

    fn close_all(&mut self) {
        for slot in self.slots.iter_mut() {
            if slot.kind != KIND_EMPTY {
                unsafe { sys1(3, slot.fd as usize) };
                if !slot.ws.is_null() {
                    unsafe { drop(alloc::boxed::Box::from_raw(slot.ws)) };
                }
                slot.kind = KIND_EMPTY;
                slot.fd = -1;
                slot.ws = core::ptr::null_mut();
            }
        }
        self.open = 0;
    }
}

fn wire_read_exact(fd: i32, ws: &mut WsBuf, until: u64, dst: &mut [u8]) -> Result<(), &'static str> {
    let mut off = 0;
    while off < dst.len() {
        if ws.pos < ws.buf.len() {
            let avail = ws.buf.len() - ws.pos;
            let take = (dst.len() - off).min(avail);
            dst[off..off + take].copy_from_slice(&ws.buf[ws.pos..ws.pos + take]);
            ws.pos += take;
            off += take;
            if ws.pos == ws.buf.len() {
                ws.buf.clear();
                ws.pos = 0;
            }
            continue;
        }
        let now = now_ns();
        if now >= until {
            return Err("timed out");
        }
        let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
        poll_fd(fd, false, wait_ms)?;
        let n = unsafe { sys3(0, fd as usize, dst[off..].as_mut_ptr() as usize, dst.len() - off) };
        if n < 0 {
            let e = (-n) as i32;
            if e == EAGAIN || e == EINTR {
                continue;
            }
            return Err(err_msg(e));
        }
        if n == 0 {
            return Err("unexpected EOF");
        }
        off += n as usize;
    }
    Ok(())
}

fn wire_read_byte(fd: i32, ws: &mut WsBuf, until: u64) -> Result<u8, &'static str> {
    if ws.pos < ws.buf.len() {
        let b = ws.buf[ws.pos];
        ws.pos += 1;
        if ws.pos == ws.buf.len() {
            ws.buf.clear();
            ws.pos = 0;
        }
        return Ok(b);
    }
    let mut tmp = [0u8; 2048];
    loop {
        let now = now_ns();
        if now >= until {
            return Err("timed out");
        }
        let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
        poll_fd(fd, false, wait_ms)?;
        let n = unsafe { sys3(0, fd as usize, tmp.as_mut_ptr() as usize, tmp.len()) };
        if n < 0 {
            let e = (-n) as i32;
            if e == EAGAIN || e == EINTR {
                continue;
            }
            return Err(err_msg(e));
        }
        if n == 0 {
            return Err("unexpected EOF");
        }
        ws.buf.extend_from_slice(&tmp[..n as usize]);
        let b = ws.buf[0];
        ws.pos = 1;
        if ws.pos == ws.buf.len() {
            ws.buf.clear();
            ws.pos = 0;
        }
        return Ok(b);
    }
}

fn wire_read_to_end(fd: i32, ws: &mut WsBuf, until: u64, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    if ws.pos < ws.buf.len() {
        let rem = &ws.buf[ws.pos..];
        if rem.len() > limit {
            return Err("HTTP body too large");
        }
        out.extend_from_slice(rem);
        ws.buf.clear();
        ws.pos = 0;
    }
    let mut tmp = [0u8; 4096];
    loop {
        let now = now_ns();
        if now >= until {
            return Err("timed out");
        }
        let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
        poll_fd(fd, false, wait_ms)?;
        let n = unsafe { sys3(0, fd as usize, tmp.as_mut_ptr() as usize, tmp.len()) };
        if n < 0 {
            let e = (-n) as i32;
            if e == EAGAIN || e == EINTR {
                continue;
            }
            return Err(err_msg(e));
        }
        if n == 0 {
            return Ok(out);
        }
        if out.len() + (n as usize) > limit {
            return Err("HTTP body too large");
        }
        out.extend_from_slice(&tmp[..n as usize]);
    }
}

fn wire_write_all(fd: i32, until: u64, mut data: &[u8]) -> Result<(), &'static str> {
    while !data.is_empty() {
        let now = now_ns();
        if now >= until {
            return Err("timed out");
        }
        let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
        poll_fd(fd, true, wait_ms)?;
        let n = unsafe {
            sys6(
                44,
                fd as usize,
                data.as_ptr() as usize,
                data.len(),
                MSG_NOSIGNAL,
                0,
                0,
            )
        };
        if n < 0 {
            let e = (-n) as i32;
            if e == EAGAIN || e == EINTR {
                continue;
            }
            return Err(err_msg(e));
        }
        if n == 0 {
            return Err("write zero");
        }
        data = &data[n as usize..];
    }
    Ok(())
}

fn http_line(fd: i32, ws: &mut WsBuf, until: u64, left: &mut usize) -> Result<String, &'static str> {
    let mut buf = Vec::new();
    while *left > 0 {
        let b = match wire_read_byte(fd, ws, until) {
            Ok(b) => b,
            Err("unexpected EOF") => break,
            Err(e) => return Err(e),
        };
        *left -= 1;
        buf.push(b);
        if b == b'\n' {
            break;
        }
    }
    if !buf.ends_with(b"\r\n") {
        return Err("incomplete or oversized HTTP line");
    }
    buf.truncate(buf.len() - 2);
    if buf.iter().any(|&b| b != b'\t' && !(32..=126).contains(&b)) {
        return Err("invalid HTTP line");
    }
    Ok(String::from_utf8(buf).unwrap())
}

fn http_headers(
    fd: i32,
    ws: &mut WsBuf,
    until: u64,
    left: &mut usize,
) -> Result<Vec<(String, String)>, &'static str> {
    let mut fields = Vec::new();
    loop {
        let s = http_line(fd, ws, until, left)?;
        if s.is_empty() {
            return Ok(fields);
        }
        let (key, val) = s.split_once(':').ok_or("invalid HTTP header")?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err("invalid HTTP field name");
        }
        fields.push((key.to_ascii_lowercase(), val.trim().to_string()));
    }
}

fn single_hdr<'a>(fields: &'a [(String, String)], key: &str) -> Result<Option<&'a str>, &'static str> {
    let mut items = fields.iter().filter(|(k, _)| k == key);
    let value = items.next().map(|(_, s)| s.as_str());
    if items.next().is_some() {
        return Err("duplicate HTTP field");
    }
    Ok(value)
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

fn getrandom_bytes(dst: &mut [u8]) -> Result<(), &'static str> {
    let r = unsafe { sys3(318, dst.as_mut_ptr() as usize, dst.len(), 0) };
    if r != dst.len() as isize {
        return Err("getrandom failed");
    }
    Ok(())
}

fn ws_accept(key: &str) -> String {
    let mut blocks = [0u8; 128];
    blocks[..24].copy_from_slice(key.as_bytes());
    blocks[24..60].copy_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    blocks[60] = 0x80;
    blocks[120..].copy_from_slice(&480u64.to_be_bytes());
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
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
    let mut digest = [0u8; 20];
    for (i, w) in state.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    base64(&digest)
}

fn ws_send_frame(fd: i32, until: u64, opcode: u8, data: &[u8]) -> Result<(), &'static str> {
    if data.len() > BODY {
        return Err("WebSocket message too large");
    }
    let mut frame = Vec::with_capacity(data.len() + 14);
    frame.push(0x80 | opcode);
    match data.len() {
        0..=125 => frame.push(0x80 | data.len() as u8),
        126..=65535 => {
            frame.push(0xfe);
            frame.extend_from_slice(&(data.len() as u16).to_be_bytes());
        }
        _ => {
            frame.push(0xff);
            frame.extend_from_slice(&(data.len() as u64).to_be_bytes());
        }
    }
    let mut mask = [0u8; 4];
    getrandom_bytes(&mut mask)?;
    frame.extend_from_slice(&mask);
    for (i, &b) in data.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    wire_write_all(fd, until, &frame)
}

fn ws_read_frame(
    fd: i32,
    ws: &mut WsBuf,
    until: u64,
    closing: bool,
) -> Result<Option<String>, &'static str> {
    let mut message = Vec::new();
    let mut fragment = false;
    loop {
        if now_ns() >= until {
            return Err("timed out");
        }
        let mut head = [0u8; 2];
        wire_read_exact(fd, ws, until, &mut head)?;
        let fin = head[0] & 128 != 0;
        let op = head[0] & 15;
        let code = head[1] & 127;
        if head[0] & 112 != 0 || head[1] & 128 != 0 || (op >= 8 && (!fin || code > 125)) {
            return Err("invalid WebSocket frame");
        }
        let len = match code {
            126 => {
                let mut b = [0u8; 2];
                wire_read_exact(fd, ws, until, &mut b)?;
                u16::from_be_bytes(b) as u64
            }
            127 => {
                let mut b = [0u8; 8];
                wire_read_exact(fd, ws, until, &mut b)?;
                u64::from_be_bytes(b)
            }
            _ => code as u64,
        };
        if (code == 126 && len < 126) || (code == 127 && len < 65536) || len > BODY as u64 {
            return Err("invalid WebSocket frame length");
        }
        if op >= 8 {
            let mut data = vec![0u8; len as usize];
            wire_read_exact(fd, ws, until, &mut data)?;
            match op {
                8 => {
                    if data.len() == 1
                        || (data.len() >= 2
                            && (!matches!(
                                u16::from_be_bytes([data[0], data[1]]),
                                1000..=1003 | 1007..=1014 | 3000..=4999
                            ) || core::str::from_utf8(&data[2..]).is_err()))
                    {
                        return Err("invalid WebSocket close");
                    }
                    if !closing {
                        ws_send_frame(fd, until, 8, &data)?;
                    }
                    return Ok(None);
                }
                9 => ws_send_frame(fd, until, 10, &data)?,
                10 => {}
                _ => return Err("unknown WebSocket control frame"),
            }
            continue;
        }
        if op != u8::from(!fragment) {
            return Err("expected WebSocket text or continuation");
        }
        let offset = message.len();
        if len as usize > BODY - offset {
            return Err("WebSocket message too large");
        }
        message.resize(offset + len as usize, 0);
        wire_read_exact(fd, ws, until, &mut message[offset..])?;
        fragment = !fin;
        if fin {
            let s = String::from_utf8(message).map_err(|_| "invalid WebSocket UTF-8")?;
            if !closing {
                return Ok(Some(s));
            }
            message = Vec::new();
        }
    }
}

fn connect_blocking(addr: Addr, until: u64) -> Result<i32, &'static str> {
    let dom = match addr.ip {
        Ip::V4(_) => AF_INET,
        Ip::V6(_) => AF_INET6,
    };
    let fd = unsafe {
        sys3(
            41,
            dom as usize,
            (SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC) as usize,
            0,
        )
    };
    if fd < 0 {
        return Err(err_msg((-fd) as i32));
    }
    let fd = fd as i32;
    let (raw, raw_len) = addr.to_raw();
    let r = unsafe {
        sys3(
            42,
            fd as usize,
            &raw as *const SockAddrRaw as usize,
            raw_len as usize,
        )
    };
    if r < 0 {
        let e = (-r) as i32;
        if e != EINPROGRESS && e != EINTR {
            unsafe { sys1(3, fd as usize) };
            return Err(err_msg(e));
        }
    }
    loop {
        let mut so_err: i32 = 0;
        let mut len: u32 = 4;
        unsafe {
            sys5(
                54,
                fd as usize,
                SOL_SOCKET as usize,
                SO_ERROR as usize,
                &mut so_err as *mut i32 as usize,
                &mut len as *mut u32 as usize,
            );
        }
        if so_err != 0 {
            unsafe { sys1(3, fd as usize) };
            return Err(err_msg(so_err));
        }
        let mut peer = SockAddrRaw { family: 0 };
        let mut plen = core::mem::size_of::<SockAddrRaw>() as u32;
        let pr = unsafe {
            sys3(
                52,
                fd as usize,
                &mut peer as *mut SockAddrRaw as usize,
                &mut plen as *mut u32 as usize,
            )
        };
        if pr == 0 {
            return Ok(fd);
        }
        let now = now_ns();
        if now >= until {
            unsafe { sys1(3, fd as usize) };
            return Err("timed out");
        }
        let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
        if let Err(e) = poll_fd(fd, true, wait_ms) {
            unsafe { sys1(3, fd as usize) };
            return Err(e);
        }
    }
}

fn run_op(
    code: usize,
    args: &[u64],
    arena: &mut Arena<'_>,
    net: &mut NetState,
) -> Result<u64, String> {
    let name = OPS[code].0;
    match name {
        "resolve" => {
            let host = str_arg(args[0]).map_err(|e| format!("{name}: {e}"))?;
            let ips = resolve_host(host).map_err(|e| format!("{name}: {e}"))?;
            let strs: Vec<u64> = ips
                .into_iter()
                .map(|ip| arena.string(ip.format().as_bytes()))
                .collect();
            Ok(arena.list(strs.len(), false, strs.into_iter()))
        }
        "tcpListen" | "udpBind" => {
            let host = str_arg(args[0]).map_err(|e| format!("{name}: {e}"))?;
            let p = int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?;
            let addr = address(host, p).map_err(|e| format!("{name}: {e}"))?;
            let dom = match addr.ip {
                Ip::V4(_) => AF_INET,
                Ip::V6(_) => AF_INET6,
            };
            let is_tcp = name == "tcpListen";
            let stype = (if is_tcp { SOCK_STREAM } else { SOCK_DGRAM }) | SOCK_NONBLOCK | SOCK_CLOEXEC;
            let fd = unsafe { sys3(41, dom as usize, stype as usize, 0) };
            if fd < 0 {
                return Err(format!("{name}: {}", err_msg((-fd) as i32)));
            }
            let fd = fd as i32;
            if is_tcp {
                let one: i32 = 1;
                unsafe {
                    sys5(
                        54,
                        fd as usize,
                        SOL_SOCKET as usize,
                        SO_REUSEADDR as usize,
                        &one as *const i32 as usize,
                        4,
                    );
                }
            }
            let (raw, raw_len) = addr.to_raw();
            let br = unsafe {
                sys3(
                    49,
                    fd as usize,
                    &raw as *const SockAddrRaw as usize,
                    raw_len as usize,
                )
            };
            if br < 0 {
                unsafe { sys1(3, fd as usize) };
                return Err(format!("{name}: {}", err_msg((-br) as i32)));
            }
            if is_tcp {
                let lr = unsafe { sys2(50, fd as usize, 128) };
                if lr < 0 {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {}", err_msg((-lr) as i32)));
                }
            }
            net.alloc_slot(
                fd,
                if is_tcp { KIND_LISTENER } else { KIND_UDP },
                core::ptr::null_mut(),
            )
            .map_err(|e| format!("{name}: {e}"))
        }
        "tcpConnect" => {
            let host = str_arg(args[0]).map_err(|e| format!("{name}: {e}"))?;
            let p = int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?;
            let ms = timeout_ms(int_arg(args[2]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let addr = address(host, p).map_err(|e| format!("{name}: {e}"))?;
            let dom = match addr.ip {
                Ip::V4(_) => AF_INET,
                Ip::V6(_) => AF_INET6,
            };
            let fd = unsafe {
                sys3(
                    41,
                    dom as usize,
                    (SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC) as usize,
                    0,
                )
            };
            if fd < 0 {
                return Err(format!("{name}: {}", err_msg((-fd) as i32)));
            }
            let fd = fd as i32;
            let (raw, raw_len) = addr.to_raw();
            let r = unsafe {
                sys3(
                    42,
                    fd as usize,
                    &raw as *const SockAddrRaw as usize,
                    raw_len as usize,
                )
            };
            if r < 0 {
                let e = (-r) as i32;
                if e != EINPROGRESS && e != EINTR {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {}", err_msg(e)));
                }
            }
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    unsafe { sys1(3, fd as usize) };
                    return Ok(null_val());
                }
                let mut so_err: i32 = 0;
                let mut len: u32 = 4;
                unsafe {
                    sys5(
                        54,
                        fd as usize,
                        SOL_SOCKET as usize,
                        SO_ERROR as usize,
                        &mut so_err as *mut i32 as usize,
                        &mut len as *mut u32 as usize,
                    );
                }
                if so_err != 0 {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {}", err_msg(so_err)));
                }
                let mut peer = SockAddrRaw { family: 0 };
                let mut plen = core::mem::size_of::<SockAddrRaw>() as u32;
                let pr = unsafe {
                    sys3(
                        52,
                        fd as usize,
                        &mut peer as *mut SockAddrRaw as usize,
                        &mut plen as *mut u32 as usize,
                    )
                };
                if pr == 0 {
                    return net
                        .alloc_slot(fd, KIND_TCP, core::ptr::null_mut())
                        .map_err(|e| format!("{name}: {e}"));
                }
                let now = now_ns();
                if now >= until {
                    unsafe { sys1(3, fd as usize) };
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                if let Err(e) = poll_fd(fd, true, wait_ms) {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {e}"));
                }
            }
        }
        "tcpAccept" => {
            let ms = timeout_ms(int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind) = {
                let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind)
            };
            if kind != KIND_LISTENER {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    return Ok(null_val());
                }
                let r = unsafe {
                    sys4(
                        288,
                        fd as usize,
                        0,
                        0,
                        (SOCK_NONBLOCK | SOCK_CLOEXEC) as usize,
                    )
                };
                if r >= 0 {
                    return net
                        .alloc_slot(r as i32, KIND_TCP, core::ptr::null_mut())
                        .map_err(|e| format!("{name}: {e}"));
                }
                let e = (-r) as i32;
                if e != EAGAIN && e != EINTR {
                    return Err(format!("{name}: {}", err_msg(e)));
                }
                let now = now_ns();
                if now >= until {
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                poll_fd(fd, false, wait_ms).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        "tcpSend" => {
            let buf = bytes_arg(args[1], LIMIT).map_err(|e| format!("{name}: {e}"))?;
            let ms = timeout_ms(int_arg(args[2]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind) = {
                let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind)
            };
            if kind != KIND_TCP {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    return Ok(null_val());
                }
                let r = unsafe {
                    sys6(
                        44,
                        fd as usize,
                        buf.as_ptr() as usize,
                        buf.len(),
                        MSG_NOSIGNAL,
                        0,
                        0,
                    )
                };
                if r >= 0 {
                    if r == 0 && !buf.is_empty() {
                        return Err(format!("{name}: write zero"));
                    }
                    return Ok(int_val(r as i32));
                }
                let e = (-r) as i32;
                if e != EAGAIN && e != EINTR {
                    return Err(format!("{name}: {}", err_msg(e)));
                }
                let now = now_ns();
                if now >= until {
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                poll_fd(fd, true, wait_ms).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        "tcpReceive" => {
            let limit = size(int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let ms = timeout_ms(int_arg(args[2]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind) = {
                let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind)
            };
            if kind != KIND_TCP {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let mut buf = vec![0u8; limit];
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    return Ok(null_val());
                }
                let r = unsafe { sys3(0, fd as usize, buf.as_mut_ptr() as usize, limit) };
                if r >= 0 {
                    let n = r as usize;
                    return Ok(arena.list(n, false, buf[..n].iter().map(|&b| int_val(b as i32))));
                }
                let e = (-r) as i32;
                if e != EAGAIN && e != EINTR {
                    return Err(format!("{name}: {}", err_msg(e)));
                }
                let now = now_ns();
                if now >= until {
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                poll_fd(fd, false, wait_ms).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        "udpSendTo" => {
            let host = str_arg(args[1]).map_err(|e| format!("{name}: {e}"))?;
            let p = int_arg(args[2]).map_err(|e| format!("{name}: {e}"))?;
            let addr = address(host, p).map_err(|e| format!("{name}: {e}"))?;
            let buf = bytes_arg(args[3], 65507).map_err(|e| format!("{name}: {e}"))?;
            let ms = timeout_ms(int_arg(args[4]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind) = {
                let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind)
            };
            if kind != KIND_UDP {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let (raw, raw_len) = addr.to_raw();
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    return Ok(null_val());
                }
                let r = unsafe {
                    sys6(
                        44,
                        fd as usize,
                        buf.as_ptr() as usize,
                        buf.len(),
                        0,
                        &raw as *const SockAddrRaw as usize,
                        raw_len as usize,
                    )
                };
                if r >= 0 {
                    return Ok(int_val(r as i32));
                }
                let e = (-r) as i32;
                if e != EAGAIN && e != EINTR {
                    return Err(format!("{name}: {}", err_msg(e)));
                }
                let now = now_ns();
                if now >= until {
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                poll_fd(fd, true, wait_ms).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        "udpReceive" => {
            let limit = size(int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let ms = timeout_ms(int_arg(args[2]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind) = {
                let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind)
            };
            if kind != KIND_UDP {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let mut buf = vec![0u8; limit + 1];
            let until = now_ns().saturating_add((ms as u64).saturating_mul(1_000_000));
            loop {
                if ms > 0 && now_ns() >= until {
                    return Ok(null_val());
                }
                let mut raw = SockAddrRaw { family: 0 };
                let mut raw_len = core::mem::size_of::<SockAddrRaw>() as u32;
                let r = unsafe {
                    sys6(
                        45,
                        fd as usize,
                        buf.as_mut_ptr() as usize,
                        limit + 1,
                        0,
                        &mut raw as *mut SockAddrRaw as usize,
                        &mut raw_len as *mut u32 as usize,
                    )
                };
                if r >= 0 {
                    let n = r as usize;
                    if n > limit {
                        return Err(format!("{name}: datagram exceeds receive limit"));
                    }
                    let from = Addr::from_raw(&raw).map_err(|e| format!("{name}: {e}"))?;
                    let host_val = arena.string(from.ip.format().as_bytes());
                    let bytes_val =
                        arena.list(n, false, buf[..n].iter().map(|&b| int_val(b as i32)));
                    return Ok(arena.object([
                        ("host", host_val),
                        ("port", int_val(from.port as i32)),
                        ("bytes", bytes_val),
                    ]));
                }
                let e = (-r) as i32;
                if e != EAGAIN && e != EINTR {
                    return Err(format!("{name}: {}", err_msg(e)));
                }
                let now = now_ns();
                if now >= until {
                    return Ok(null_val());
                }
                let wait_ms = ((until - now).div_ceil(1_000_000)).min(i32::MAX as u64) as i32;
                poll_fd(fd, false, wait_ms).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        "localPort" | "peerHost" | "peerPort" => {
            let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
            let fd = slot.fd;
            let is_local = name == "localPort";
            if !is_local && slot.kind != KIND_TCP && slot.kind != KIND_WEB {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let mut raw = SockAddrRaw { family: 0 };
            let mut raw_len = core::mem::size_of::<SockAddrRaw>() as u32;
            let sysno = if is_local { 51 } else { 52 };
            let r = unsafe {
                sys3(
                    sysno,
                    fd as usize,
                    &mut raw as *mut SockAddrRaw as usize,
                    &mut raw_len as *mut u32 as usize,
                )
            };
            if r < 0 {
                return Err(format!("{name}: {}", err_msg((-r) as i32)));
            }
            let addr = Addr::from_raw(&raw).map_err(|e| format!("{name}: {e}"))?;
            if name == "peerHost" {
                Ok(arena.string(addr.ip.format().as_bytes()))
            } else {
                Ok(int_val(addr.port as i32))
            }
        }
        "tcpShutdownWrite" => {
            let slot = net.get_slot(args[0]).map_err(|e| format!("{name}: {e}"))?;
            if slot.kind != KIND_TCP {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let r = unsafe { sys2(48, slot.fd as usize, SHUT_WR as usize) };
            if r < 0 {
                return Err(format!("{name}: {}", err_msg((-r) as i32)));
            }
            Ok(bool_val(true))
        }
        "closeSocket" => net
            .close_val(args[0])
            .map(bool_val)
            .map_err(|e| format!("{name}: {e}")),
        "httpGet" | "wsConnect" => {
            let upgrade = name == "wsConnect";
            let host = str_arg(args[0]).map_err(|e| format!("{name}: {e}"))?;
            let p = port(int_arg(args[1]).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let path = str_arg(args[2]).map_err(|e| format!("{name}: {e}"))?;
            let ms = int_arg(args[3]).map_err(|e| format!("{name}: {e}"))?;
            let authority = if let Some(ip) = parse_ip(host) {
                Addr { ip, port: p }.authority()
            } else {
                if host.is_empty()
                    || host.len() > 253
                    || !host
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
                {
                    return Err(format!("{name}: invalid HTTP host"));
                }
                format!("{host}:{p}")
            };
            if !path.starts_with('/')
                || path.len() > 4096
                || !path.bytes().all(|b| b.is_ascii_graphic() && b != b'#')
            {
                return Err(format!(
                    "{name}: expected an ASCII origin-form path up to 4096 bytes"
                ));
            }
            let until = deadline_ns(ms).map_err(|e| format!("{name}: {e}"))?;
            let ips = resolve_host(host).map_err(|e| format!("{name}: {e}"))?;
            let mut connected_fd = None;
            let mut last_err = "connect failed";
            for ip in ips {
                match connect_blocking(Addr { ip, port: p }, until) {
                    Ok(fd) => {
                        connected_fd = Some(fd);
                        break;
                    }
                    Err(e) => last_err = e,
                }
            }
            let fd = connected_fd.ok_or_else(|| format!("{name}: {last_err}"))?;
            let mut ws = WsBuf {
                buf: Vec::new(),
                pos: 0,
            };
            let key = if upgrade {
                let mut kbytes = [0u8; 16];
                if let Err(e) = getrandom_bytes(&mut kbytes) {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {e}"));
                }
                Some(base64(&kbytes))
            } else {
                None
            };
            let req = if let Some(k) = &key {
                format!(
                    "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {k}\r\nSec-WebSocket-Version: 13\r\n\r\n"
                )
            } else {
                format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n")
            };
            if let Err(e) = wire_write_all(fd, until, req.as_bytes()) {
                unsafe { sys1(3, fd as usize) };
                return Err(format!("{name}: {e}"));
            }
            let mut left = HEAD;
            let status_line = match http_line(fd, &mut ws, until, &mut left) {
                Ok(s) => s,
                Err(e) => {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {e}"));
                }
            };
            let mut parts = status_line.splitn(3, ' ');
            let version = parts.next().unwrap_or("");
            let code_str = parts.next().unwrap_or("");
            if version != "HTTP/1.1"
                || code_str.len() != 3
                || !code_str.bytes().all(|b| b.is_ascii_digit())
            {
                unsafe { sys1(3, fd as usize) };
                return Err(format!("{name}: invalid HTTP status line"));
            }
            let status: i32 = code_str.parse().unwrap();
            let fields = match http_headers(fd, &mut ws, until, &mut left) {
                Ok(f) => f,
                Err(e) => {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: {e}"));
                }
            };
            if let Some(k) = key {
                let token = |hname: &str, val: &str| {
                    fields.iter().any(|(fk, fv)| {
                        fk == hname && fv.split(',').any(|w| w.trim().eq_ignore_ascii_case(val))
                    })
                };
                let ok = status == 101
                    && token("connection", "upgrade")
                    && token("upgrade", "websocket")
                    && single_hdr(&fields, "sec-websocket-accept").ok().flatten()
                        == Some(ws_accept(&k).as_str())
                    && single_hdr(&fields, "sec-websocket-extensions")
                        .ok()
                        .flatten()
                        .is_none()
                    && single_hdr(&fields, "sec-websocket-protocol")
                        .ok()
                        .flatten()
                        .is_none();
                if !ok {
                    unsafe { sys1(3, fd as usize) };
                    return Err(format!("{name}: invalid WebSocket upgrade"));
                }
                let ws_ptr = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(ws));
                return net
                    .alloc_slot(fd, KIND_WEB, ws_ptr)
                    .map_err(|e| format!("{name}: {e}"));
            }
            let body_res: Result<Vec<u8>, &'static str> = (|| {
                let length = single_hdr(&fields, "content-length")?;
                let encoding = single_hdr(&fields, "transfer-encoding")?;
                if length.is_some() && encoding.is_some() {
                    return Err("ambiguous HTTP framing");
                }
                if matches!(status, 204 | 304) {
                    return Ok(Vec::new());
                }
                let mut data = Vec::new();
                if let Some(te) = encoding {
                    if !te.eq_ignore_ascii_case("chunked") {
                        return Err("unsupported transfer encoding");
                    }
                    let mut cleft = HEAD;
                    loop {
                        let s = http_line(fd, &mut ws, until, &mut cleft)?;
                        let hex = s.split(';').next().unwrap();
                        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return Err("invalid HTTP chunk");
                        }
                        let n = usize::from_str_radix(hex, 16).map_err(|_| "invalid HTTP chunk")?;
                        if n == 0 {
                            http_headers(fd, &mut ws, until, &mut cleft)?;
                            break;
                        }
                        if n > BODY - data.len() {
                            return Err("HTTP body too large");
                        }
                        let off = data.len();
                        data.resize(off + n, 0);
                        wire_read_exact(fd, &mut ws, until, &mut data[off..])?;
                        let mut end = [0u8; 2];
                        wire_read_exact(fd, &mut ws, until, &mut end)?;
                        if end != *b"\r\n" {
                            return Err("invalid HTTP chunk ending");
                        }
                    }
                } else if let Some(len) = length {
                    let n = len.parse::<usize>().map_err(|_| "invalid Content-Length")?;
                    if !len.bytes().all(|b| b.is_ascii_digit()) || n > BODY {
                        return Err("invalid or oversized Content-Length");
                    }
                    data.resize(n, 0);
                    wire_read_exact(fd, &mut ws, until, &mut data)?;
                } else {
                    data = wire_read_to_end(fd, &mut ws, until, BODY)?;
                }
                Ok(data)
            })();
            unsafe { sys1(3, fd as usize) };
            let body_bytes = body_res.map_err(|e| format!("{name}: {e}"))?;
            let body_str = String::from_utf8(body_bytes)
                .map_err(|_| format!("{name}: invalid UTF-8 HTTP body"))?;
            let body_val = arena.string(body_str.as_bytes());
            Ok(arena.object([("status", int_val(status)), ("body", body_val)]))
        }
        "wsSendText" | "wsReadText" | "wsClose" => {
            let (handle_val, txt, ms_val) = match name {
                "wsSendText" => (args[0], str_arg(args[1]).map_err(|e| format!("{name}: {e}"))?, args[2]),
                _ => (args[0], "", args[1]),
            };
            let until = deadline_ns(int_arg(ms_val).map_err(|e| format!("{name}: {e}"))?)
                .map_err(|e| format!("{name}: {e}"))?;
            let (fd, kind, ws_ptr) = {
                let slot = net.get_slot(handle_val).map_err(|e| format!("{name}: {e}"))?;
                (slot.fd, slot.kind, slot.ws)
            };
            if kind != KIND_WEB || ws_ptr.is_null() {
                return Err(format!("{name}: invalid socket kind or arguments"));
            }
            let ws = unsafe { &mut *ws_ptr };
            let res: Result<Option<u64>, &'static str> = match name {
                "wsSendText" => ws_send_frame(fd, until, 1, txt.as_bytes()).map(|_| Some(bool_val(true))),
                "wsReadText" => ws_read_frame(fd, ws, until, false).map(|opt| {
                    opt.map(|s| arena.string(s.as_bytes()))
                }),
                "wsClose" => ws_send_frame(fd, until, 8, &1000u16.to_be_bytes())
                    .and_then(|_| ws_read_frame(fd, ws, until, true))
                    .map(|_| Some(bool_val(true))),
                _ => unreachable!(),
            };
            match res {
                Ok(Some(v)) => Ok(v),
                Ok(None) => {
                    let _ = net.close_val(handle_val);
                    Ok(if name == "wsClose" { bool_val(true) } else { null_val() })
                }
                Err(e) => {
                    let _ = net.close_val(handle_val);
                    Err(format!("{name}: {e}"))
                }
            }
        }
        _ => Err(format!("{name}: invalid std.net call")),
    }
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.entry")]
unsafe extern "C" fn parse(
    code: usize,
    stack: *const u64,
    cursor: *mut usize,
    bounds: *mut Bounds,
    state: *mut usize,
) -> Reply {
    if stack.is_null() {
        let ptr = unsafe { *state };
        if ptr != 0 {
            let net = unsafe { &mut *(ptr as *mut NetState) };
            net.close_all();
            unmap(ptr, 8192);
            unsafe { *state = 0 };
        }
        return Reply { value: 0, error: 0 };
    }
    let mut ptr = unsafe { *state };
    if ptr == 0 {
        let Some(p) = map_pages(8192, false) else {
            let start = unsafe { *cursor }.next_multiple_of(8);
            let mut arena = Arena {
                next: start,
                bounds: unsafe { &mut *bounds },
            };
            let msg = arena.string(b"net: out of memory") as u32 as u64;
            unsafe { *cursor = arena.next };
            return Reply { value: msg, error: 1 };
        };
        unsafe { core::ptr::write_bytes(p as *mut u8, 0, 8192) };
        ptr = p;
        unsafe { *state = ptr };
    }
    let net = unsafe { &mut *(ptr as *mut NetState) };
    let mut args = [0u64; 5];
    let arity = OPS[code].1;
    let args = &mut args[..arity];
    for (i, v) in args.iter_mut().rev().enumerate() {
        *v = unsafe { stack.add(i).read() };
    }
    let start = unsafe { *cursor }.next_multiple_of(8);
    let mut arena = Arena {
        next: start,
        bounds: unsafe { &mut *bounds },
    };
    let reply = match run_op(code, args, &mut arena, net) {
        Ok(value) => Reply { value, error: 0 },
        Err(msg) => {
            arena.next = start;
            Reply {
                value: arena.string(msg.as_bytes()) as u32 as u64,
                error: 1,
            }
        }
    };
    unsafe { *cursor = arena.next };
    reply
}
