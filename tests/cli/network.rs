//! Public std.net contracts. Peers use loopback and ephemeral ports only.
use super::*;

#[test]
fn tcp_partial_reads_timeout_half_close_and_shared_identity() {
    let p = Project::new("net-tcp");
    let out=p.run(r#"
import {tcpListen,tcpConnect,tcpAccept,tcpReceive,tcpSend,localPort,peerHost,peerPort,tcpShutdownWrite,closeSocket} from "std.net"
const host="127.0.0.1"
const listener=tcpListen(host,0)
print(tcpAccept(listener,0)==null)
const client=tcpConnect(host,localPort(listener),2000)
const server=tcpAccept(listener,2000)
print(peerHost(client),peerPort(server)==localPort(client))
print(tcpReceive(server,2,5)==null)
print(tcpSend(client,[0,128,255],2000),tcpShutdownWrite(client))
for i in 0..4 {print(tcpReceive(server,1,2000))}
print(tcpSend(server,[42],2000),tcpReceive(client,8,2000))
const alias=client
print(alias==client,closeSocket(alias),closeSocket(client))
"#);
    assert_eq!(
        success(out),
        "true\n127.0.0.1 true\ntrue\n3 true\n[0]\n[128]\n[255]\n[]\n1 [42]\ntrue true false\n"
    );
}

#[test]
fn udp_empty_datagram_has_a_peer_and_is_distinct_from_timeout() {
    let p = Project::new("net-udp");
    let out = p.run(
        r#"
import {resolve,udpBind,udpSendTo,udpReceive,localPort} from "std.net"
const host="127.0.0.1"
print(resolve("localhost").length>0,resolve(host)[0])
const a=udpBind(host,0)
const b=udpBind(host,0)
print(udpReceive(b,4,0)==null)
print(udpSendTo(a,host,localPort(b),[],500))
const r=udpReceive(b,8,500)
print(r.host,r.port==localPort(a),r.bytes)
print(udpSendTo(b,r.host,r.port,[65,0,255],500))
print(udpReceive(a,3,500).bytes)
"#,
    );
    assert_eq!(
        success(out),
        "true 127.0.0.1\ntrue\n0\n127.0.0.1 true []\n3\n[65, 0, 255]\n"
    );
}

#[test]
fn network_arguments_datagram_limits_and_closed_handles_fail_at_the_call() {
    let p = Project::new("net-errors");
    for (expr, reason) in [
        ("udpSendTo(s,h,n,[256],5)", "i32 bytes"),
        ("udpSendTo(s,h,n,[-1],5)", "i32 bytes"),
        (
            "udpSendTo(s,h,n,[1,2],1000);udpReceive(s,1,1000)",
            "datagram exceeds",
        ),
        ("udpReceive(s,0,50)", "receive limit"),
        ("udpReceive(s,65537,50)", "receive limit"),
        ("udpReceive(s,1,-1)", "nonnegative timeout"),
        ("udpBind(h,65536)", "port must be"),
        ("closeSocket(1)", "invalid socket"),
        ("closeSocket(s);localPort(s)", "socket closed"),
        ("tcpSend(s,[42],5)", "invalid socket"),
        ("httpGet(h,n,'/x\\r\\nX: y',50)", "origin-form"),
    ] {
        let out=p.run(&format!("import {{tcpSend,udpBind,udpSendTo,udpReceive,localPort,closeSocket,httpGet}} from 'std.net'\nconst h='127.0.0.1';const s=udpBind(h,0);const n=localPort(s)\n{expr}"));
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("main.jx:3:"),
            "{out:?}"
        );
        failure(out, reason);
    }
}

#[test]
fn coroutine_tcp_and_udp_share_the_event_loop_with_timers() {
    let p = Project::new("net-co");
    p.write("main.jx", include_str!("../../examples/network.jx"));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.jx(&[
            "run",
            "main.jx",
            "--coroutines",
            "server",
            "client",
            "compute"
        ])),
        "computing\n42\ndone\n"
    );
    p.write(
        "main.jx",
        r#"
import {udpBind,udpSendTo,udpReceive,localPort} from "std.net"
const h="127.0.0.1"
const s=udpBind(h,0)
fn receive(){print(udpReceive(s,1,3000).bytes);return 0}
fn send(){sleepMs(1);print("ready");udpSendTo(s,h,localPort(s),[42],2000);return 0}
fn timeout(){awaitTask(0);print(udpReceive(s,10,1)==null);return 0}
"#,
    );
    assert_eq!(
        success(p.jx(&[
            "run",
            "main.jx",
            "--coroutines",
            "receive",
            "send",
            "timeout"
        ])),
        "ready\n[42]\ntrue\n"
    );
}

#[test]
fn cancellation_unwinds_pending_accept_and_blocks_waits_in_cleanup() {
    let p = Project::new("net-cancel");
    p.write(
        "main.jx",
        r#"
import {tcpListen,tcpAccept,closeSocket} from "std.net"
const listener=tcpListen("127.0.0.1",0)
fn cleanup(){print(closeSocket(listener));return 0}
fn wait(){defer cleanup();errdefer print(7);tcpAccept(listener,3000);print(99);return 0}
fn stop(){cancelTasks();return 0}
fn indirect(){tcpAccept(listener,2000);return 0}
fn nested(){defer cleanup();defer indirect();return 0}
fn bad(){defer cleanup();defer tcpAccept(listener,2000);return 0}
"#,
    );
    let out = p.jx(&["run", "main.jx", "--coroutines", "wait", "stop"]);
    assert_eq!(out.stdout, b"7\ntrue\n");
    failure(out, "coroutine group cancelled");
    for name in ["bad", "nested"] {
        let out = p.jx(&["run", "main.jx", "--coroutines", name]);
        assert_eq!(out.stdout, b"true\n");
        failure(out, "network waits cannot run during coroutine cleanup");
    }
}

#[test]
fn synchronous_services_and_builds_reject_unsupported_modes() {
    let p = Project::new("net-mode");
    p.write(
        "main.jx",
        "import {resolve as dns} from 'std.net'\nfn work(){dns('localhost');return 0}",
    );
    failure(
        p.jx(&["run", "main.jx", "--coroutines", "work"]),
        "synchronous VM",
    );
    failure(
        p.jx(&["run", "main.jx", "--isolated=1", "work"]),
        "without imports or borrows",
    );
    for backend in ["--backend=jx", "--backend=rust"] {
        failure(
            p.jx(&["build", "main.jx", backend, "-o", "app"]),
            "std.net requires the VM",
        );
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn http_and_websocket_interoperate_with_an_independent_peer() {
    let p = Project::new("net-web");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/web_peer.py");
    let out = Command::new("python3")
        .arg("-B")
        .arg(script)
        .arg(JX)
        .current_dir(&p.0)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}
