# std.net 网络接口（开发版）

[操作手册](manual.md#网络与回环测试开发版) · [回环示例](../examples/network.jx) · [实现](../src/stdlib/net.rs) · [CLI 验收](../tests/cli/network.rs)

本轮验证 Linux x86-64 的单线程 VM。普通脚本同步调用。用 `--coroutines` 启动时，TCP 和 UDP 的传输操作在等待期间让出执行权。隔离 VM 和两个 AOT 后端不支持此模块。

## 先跑本机回环

```sh
jx run examples/network.jx --coroutines server client compute
# computing
# 42
# done
```

服务端监听 `127.0.0.1` 的临时端口。客户端依次发送 40 和 2，再关闭写端。服务端每次最多读一个字节，读到 EOF 后输出总和。计算任务在等待连接期间运行，并在服务端清理结束后输出 `done`。

同步 UDP 样例只需一个进程。保存为 `udp.jx` 后执行 `jx run udp.jx`。

```jx
import { udpBind, udpSendTo, udpReceive, localPort, closeSocket } from "std.net"

const host = "127.0.0.1"
const receiver = udpBind(host, 0)
const sender = udpBind(host, 0)
defer closeSocket(receiver)
defer closeSocket(sender)
const sent = udpSendTo(sender, host, localPort(receiver), [0, 255], 1000)
if sent == 2 {
    const packet = udpReceive(receiver, 16, 1000)
    if packet != null { print(packet.host, packet.bytes) }
}
// 127.0.0.1 [0, 255]
```

## 句柄与地址

从 `std.net` 具名导入所需函数。套接字是只由标准库创建的句柄。同一对象的别名共享关闭状态。用 `defer closeSocket(s)` 安排清理，可能超时的调用要先检查是否返回 `null`。

| 接口 | 行为 |
| --- | --- |
| `resolve(host)` | 调用系统名称解析器，返回去重后的 IP 字符串数组，至多 64 项。可传主机名或数字地址。 |
| `tcpListen(ip, port)` | 创建监听套接字。绑定时传 0 让系统选择端口。 |
| `udpBind(ip, port)` | 创建已绑定的 UDP 套接字，同样支持端口 0。 |
| `localPort(s)` | 查询实际本地端口。 |
| `peerHost(s)`、`peerPort(s)` | 查询已连接 TCP 或 WebSocket 的对端 IP 和端口。UDP 每个包单独给出来源。 |
| `tcpShutdownWrite(s)` | TCP 半关闭。告知对端本方已发完，仍可接收回复。 |
| `closeSocket(s)` | 首次关闭返回 `true`，重复关闭返回 `false`。其他操作使用已关闭句柄会报错。 |

底层 TCP、UDP 接口的 `ip` 为数字 IPv4 或 IPv6 地址，端口为 0 至 65535 的 `i32`。每个 VM 线程最多同时保留 256 个打开的套接字。最后一个引用释放时自动回收，挂起中的请求也持有自己的引用。

## TCP 与 UDP 传输

下列函数共享超时规则。`ms` 为非负 `i32` 毫秒，0 表示立即尝试。超时返回 `null`。连接拒绝、非法参数等错误带调用位置，按正常错误路径清理。

| 接口 | 成功结果 |
| --- | --- |
| `tcpConnect(ip, port, ms)` | 已连接的 TCP 句柄。连接超时会释放等待中的套接字。 |
| `tcpAccept(listener, ms)` | 新的 TCP 句柄。监听句柄继续有效。 |
| `tcpSend(s, bytes, ms)` | 本次写入字节数，最多提交 65536 字节。可能只写入前缀，后续调用只提交剩余部分。 |
| `tcpReceive(s, limit, ms)` | 最多读取 `limit` 个字节。空数组表示对端结束写入。一次读取可能只得到部分数据。 |
| `udpSendTo(s, ip, port, bytes, ms)` | 发送一个数据报，返回字节数。上限 65507 字节。 |
| `udpReceive(s, limit, ms)` | 返回含 `host`、`port`、`bytes` 的对象。空包仍带来源信息。超长数据报被消费并报错。 |

接收上限为 1 至 65536。字节数组由 0 至 255 的 `i32` 组成。发送前检查并复制本次数据，挂起后对原数组的修改不影响已登记的请求。

[事件循环](../src/vm/coroutines/events.rs)按登记顺序尝试操作。暂不可用时，其他任务继续运行。仅在就绪队列为空时等待套接字、标准流或最近的计时器。多个等待者共享套接字时，同方向的请求保持先后顺序。

取消整组会丢弃挂起请求并执行清理，已发送或收到的字节不会回滚。清理回调允许关闭套接字，拒绝直接或经其他函数发起的网络等待。协程内调用同步名称解析或下述 Web 客户端会报错。

## HTTP 与 WebSocket 客户端

同步 VM 脚本可用明文 HTTP/1.1 和 WebSocket。没有 TLS、自动重定向、代理或协议服务端。主机名由系统同步解析，解析时间不计入超时。连接与后续请求共享一次正毫秒预算。

如果本机已有监听 8080 端口的 HTTP 服务，可在同步脚本里读取状态码和文本正文。

```jx
import { httpGet } from "std.net"
const response = httpGet("127.0.0.1", 8080, "/", 3000)
print(response.status, response.body)
```

| 接口 | 行为 |
| --- | --- |
| `httpGet(host, port, path, ms)` | 返回 `{status, body}`。状态码是整数，正文为 UTF-8。404 等响应也保留状态与正文。 |
| `wsConnect(host, port, path, ms)` | 执行客户端升级并校验握手，返回 WebSocket 句柄。 |
| `wsSendText(s, text, ms)` | 发送一个带掩码的 UTF-8 文本消息，成功返回 `true`。 |
| `wsReadText(s, ms)` | 组合文本分片，处理 Ping/Pong。收到关闭帧时回复关闭并返回 `null`。 |
| `wsClose(s, ms)` | 发送正常关闭帧并等待对端确认，成功返回 `true`。超时也会回收句柄。 |

`path` 须以 `/` 开头，使用可见 ASCII，最多 4096 字节。可含查询字符串，不接受片段标识符。HTTP 响应头和分块元数据各限 16 KiB。响应正文或单条 WebSocket 消息最多 1 MiB。

[HTTP 实现](../src/stdlib/net/web.rs)按 [RFC 9112 的消息长度规则](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3)处理定长、分块及关闭定界响应。拒绝歧义长度与截断正文。Web 请求超时以错误返回。

[WebSocket 实现](../src/stdlib/net/web/websocket.rs)按 [RFC 6455](https://www.rfc-editor.org/rfc/rfc6455.html)校验升级应答和帧边界。支持文本与控制帧，拒绝二进制消息和扩展。传输中断或协议错误会关闭句柄。

## 复验

需要允许本机回环通信。独立的 [Python 3 测试服务端](../tools/web_peer.py)只依赖标准库。它用独立的握手计算对照客户端，检查掩码、分片、控制帧、短读、超时和异常断连。

```sh
cargo test --locked --offline --bin jx -- stdlib::net::
cargo test --locked --offline --test cli -- network::
python3 -B tools/web_peer.py target/debug/jx
```

本轮额外在调试版和静态 musl 版核对 IPv4、IPv6 回环，连续创建并释放 2048 个套接字，验证第 257 个同时打开的句柄被拒绝，以及 128 个挂起读者取消后各清理一次。

短写试验让对端推迟读取。两个构建各传输 1782000 字节，其中一次 65536 字节的请求只写入 12528 字节。按每次实际写入的前缀拼接，结果与对端接收的字节完全一致。实际长度随系统缓冲区而变。
