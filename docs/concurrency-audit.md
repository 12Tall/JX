# 并发安全验收记录

范围：JX v0.1.6 中的 `std.resource`、`std.task`、同步清理和结构化后台任务。这里记录的是本地测试和已知边界，不是无竞态或无死锁的形式化证明。

## 发现与修复

旧实现直到执行任务组自身的清理记录时才请求停止。在此之前，后登记的 `errdefer` 若等待某个计划任务，就可能把整个批次放行。最小复现：

```typescript
import { buffer } from "std.resource"
import { slot, submit, planScan, after, join } from "std.task"
fn inspect(w) { print(join(w)); return 0 }
const q = slot()
parallel all {
    submit(q, buffer(1))
    const a = planScan(q)
    submit(q, buffer(1))
    const b = planScan(q)
    after(b, a)
    errdefer inspect(b)
    after(a, b)
}
```

最后一条规则封闭了唯一出口。旧版 VM 和严格 AOT 都会在错误清理时输出 `completed`；现在输出 `cancelled`，最终诊断仍为 `task dependency deadlock`，包含当前文件及两处登记位置。

修复将**请求停止**和**等待退出**分开。父路径失败后，在执行剩余清理前先封闭正在退出的各组并请求停止。清理保持逆序，任务组仍负责等全部线程退出。已提交的成功结果不撤销，清理中的次错不覆盖首错。清理函数确有新工作时可明确建立新组；它继承原有绝对期限与整组停止，不继承父错误的禁止准入标记。

## 测试覆盖

| 风险 | 主要证据 |
| --- | --- |
| 租约未归还便转交、旧句柄误关新所有者 | [资源测试](../src/stdlib/resource_tests.rs)、[交接示例](../examples/audit.jx) |
| 取消与接收争用同一份投递、旧票据影响槽位复用 | [信箱竞争测试](../src/stdlib/task_tests.rs) |
| 工作失败、父线程异常、计时观察者超时、线程本地析构未结束 | [工作线程测试](../src/stdlib/worker_tests.rs)、[原生构建与故障注入](../src/native.rs) |
| `afterEither` 仍有独立出口、拒绝规则后残留旧边 | [等待图测试](../src/stdlib/wait_tests.rs)、[跨模块对照](../tests/cli/waits.rs) |
| 嵌套清理、限时重试、连续换代、REPL 失败后重用 | [综合 CLI 测试](../tests/cli/audit.rs)、[两阶段基准](../examples/bench/audit.jx) |

在仓库根目录可运行以下回归。严格 AOT 需要能使用 `x86_64-unknown-linux-musl` 目标的 Rust 工具链。

```sh
cargo test --locked --offline --bin jx stdlib::worker
cargo test --locked --offline --test cli audit::
cargo test --locked --offline --test cli waits::
python3 -B -m unittest discover -s tools -p 'test_*.py'
```

本轮本地验收中，Debug 与 musl Release 各通过 201 项单元测试、384 项 CLI 测试。另用 576 组程序比较普通 VM、开启 `--check-safety` 的 VM 和严格 AOT 的退出状态、输出和诊断。其中 192 组覆盖嵌套组的错误清理，192 组覆盖依赖图，192 组覆盖期限与取消。

独立压力验证中，检查 VM 和严格 AOT 各运行 10,000 批，交错执行租约冲突重试、计划任务放行、零时等待、取消、换代和再次投递。两端都覆盖了停止先提交和计算先提交，不要求获胜次数一致。另在 96 MiB 虚拟内存限制下各运行 192 批最大缓冲区交接。通过限制可用线程栈空间分别触发工作线程和限时观察线程创建失败，验证前者保留原投递、后者仍由组负责等待工作退出。这些是另行执行的本地压力实验，不计入默认单元测试数量。

四路两阶段基准先将四个数组按依赖顺序变换，再逐一把原存储转交给扫描线程。用各路末项总和和逐项校验值检查结果，期望 `725617 749773`。[独立参考算法](../tools/test_benchmark.py)用连续奇数之和计算区间前缀，不调用两阶段变换。Node 对照使用原生工作线程和可转移数组；不把其协作取消语义与 JX 等同。

## 检查点开销

过去每 256 项都争用组锁。现在工作线程保留上一次确认的截止时间，修订号相同且本地期限未到时不必持锁。缩短期限、到期以及修订号饱和都会回到锁内确认。每个检查点仍检查停止信号，结果提交仍在锁内仲裁。测试用两个工作线程在第 256 项暂停，父线程设定更早的期限，等其到期后仅放行其中一个工作，验证它在第 257 项之前停止并通知兄弟任务。

下表为本机严格 AOT 可执行文件的进程耗时中位数（毫秒）。每组预热 3 对、交替先后顺序测量 36 对。前后程序使用相同的逻辑 CPU 集合 2–13；不计编译，计入进程、线程、分配、计算和回收。此对照不是标准库基准的单逻辑核采样，也不代表一般多核加速比。

| 每批工作数 | 批数 | 组期限 | 优化前 | 优化后 |
| ---: | ---: | --- | ---: | ---: |
| 1 | 16 | 无 | 26.24 | 25.76 |
| 1 | 16 | 60 秒 | 28.24 | 27.07 |
| 4 | 4 | 无 | 27.52 | 25.13 |
| 4 | 4 | 60 秒 | 30.30 | 25.23 |
| 16 | 2 | 无 | 61.86 | 60.94 |
| 16 | 2 | 60 秒 | 63.27 | 60.47 |

四路带期限的对照负载如下。改变 `rows` 中的任务数、批数和 `setDeadline` 即可对照其他行。每个数组含 1,048,576 个零；这里只测计算与同步开销，非零数据、溢出和交接另由上述回归覆盖。不同批数的总工作量不完全相同，只比较同一行的前后数据。

```typescript
import { buffer, read, borrowRead, close } from "std.resource"
import { slot, submit, planScan, runPlan, setDeadline, resultBuffer } from "std.task"
fn make(q) { submit(q, buffer(1048576)); return planScan(q) }
const q = slot()
let digest = 0
for batch in 0..4 {
    parallel all {
        setDeadline(60000)
        const rows = [make(q), make(q), make(q), make(q)]
        runPlan()
        for job in rows {
            const b = resultBuffer(job)
            digest += 1 + read(borrowRead(b), 1048575)
            close(b)
        }
    }
}
print(digest) // 16
```

## 不在本次验收范围内

任务函数仍是封闭的有界标量子集，不跨线程发送普通对象、任意闭包、活动租约或 VM 栈。依赖检测只覆盖同一组当前待放行批次的显式规则，不推断外部锁、网络或其他进程的等待。超时不是死锁证据，停止请求不是线程退出确认。独立并发原型不等于主程序已具有通用协程调度器。
