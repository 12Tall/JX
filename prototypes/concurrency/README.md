# JX 并发安全原型

这是独立的 Rust 实验，不是 `jx` 命令、语法或调度器。没有接入 VM、严格 AOT 或发行包。仅使用标准库，禁止 `unsafe`。在仓库根目录执行：

```sh
cd prototypes/concurrency
cargo test --offline --locked
cargo clippy --offline --locked --all-targets -- -D warnings
cargo build --offline --locked --release --examples --target x86_64-unknown-linux-musl
bin=target/x86_64-unknown-linux-musl/release/examples
timeout 45 "$bin/stress" 25000
timeout 45 "$bin/migration" 10000
timeout 45 "$bin/transit" 2500
timeout 45 "$bin/scopes" 10000
timeout 45 taskset -c 2,4 "$bin/scheduled" > /tmp/jx-scheduled.csv
timeout 45 taskset -c 2,4 "$bin/scheduled" 16384
taskset -c 2,4 "$bin/pressure" 4096
taskset -c 2,4 "$bin/dispatch"
taskset -c 2 "$bin/cost" > /tmp/jx-concurrency-cost.csv
taskset -c 2 "$bin/loans" > /tmp/jx-concurrency-loans.csv
```

需安装对应 Rust 目标。若已设置 `CARGO_TARGET_DIR`，替换 `bin` 的 `target` 前缀；按机器允许的 CPU 调整 `taskset`。省略 `--target` 可验证宿主构建。压力测试超时或断言失败均不算通过。

## 验证什么

- `src/plan.rs`：直线指令中，沿别名查找借用最后一次使用。延迟读取会把借用保留至退出。已知重叠写或等待自己归还时静态拒绝；两个输入实际指向同一存储时，运行期间校验并报告两处指令号。这里没有 JX 控制流、闭包逃逸分析或静态检查消除。
- `src/buffer.rs`：视图记录同一分配内的绝对区间。多读或不重叠的写可以共存；重叠冲突立即报错，不排队等借用。借用、固定、扩容、提交和关闭共用元数据互斥量，普通字节访问不取得它。使用原子字节作为实验后盾，不能据此推断普通 JX 对象可以跨线程共享。
- `close` 停止新借用，不等已有借用；`try_close` 忙时不改变状态。最后一张许可证归还后释放实际数据，随后通知关闭完成。`grow` 显式扩容，任何在用借用或固定都会阻止搬移。旧视图保留原区间，不保存裸地址。每次 `pin` 有独立、不可复制的令牌；`unpin` 消耗该令牌。迟到回调用 Rust 线程模拟，只有预先取得且仍持有的令牌可继续工作。没有执行 C 回调或解引用裸指针。
- `src/handoff.rs`：成功入队才交接。直接提交 `Buffer` 时拒绝在途借用，成功使旧视图失去数据访问权，失败返回原所有者并保留旧视图。自定义 `Transfer` 的默认实现只转移 Rust 值，包装其他可共享资源时必须另行实现准入协议，不能自动识别嵌套别名。
- 排队任务取消、截止或队列断开时由任务系统清理；运行中发出停止请求不回收数据。此模型把回调返回后的状态提交作为停止确认点，先固定退出原因，再析构，最后发布完成。等待超时和显式 `expire()` 是两件事。清理期间拒绝阻塞式受管等待。隔离可展开的析构异常，包括有限层的 panic 载荷析构；不能处理进程中止、无限阻塞或任意外部清理失败。取消后的队列占位要等接收方取出或断开才释放。
- `src/locks.rs`：按稳定 ID 取得全部锁，按调用者顺序交付引用；拒绝重复、直接或间接嵌套取锁。一、二资源使用栈上临时数据，多资源走通用排序。异常退出释放锁，已污染的锁不继续使用。两个受管等待入口检查持锁状态，但不能拦截任意 Rust 阻塞操作。
- `src/graph.rs`：调用方串行登记逻辑等待，用 `All` / `Any` 分别表示全部完成和任一完成。只在没有其他可行完成路径时拒绝新增闭环，返回任务、资源和位置。独立外部事件和可终止整次等待的超时是可能的出口。部分完成要调用 `task_completed` 移除旧边；终态用当前代令牌 `finish`，过期事件不能重复唤醒。第一阶段的阻塞实验手动登记。第二阶段在协程 `join` 入口自动登记。

## 第二阶段：可迁移协程

`src/runtime.rs` 运行 Rust `Future`，同一个任务的相邻两次 `poll` 强制在不同工作线程执行。两个线程可以同时运行不同任务，但不会同时轮询同一个任务。这是故意制造迁移的验证策略，不是生产调度策略。以下是 Rust 原型用法，不是 JX 语法：

```rust
use jx_concurrency_probe::{buffer::{Buffer, Access}, runtime::{Group, Policy, Exit}};

let owner = Buffer::new(b"x");
let view = owner.view();
let mut group = Group::new(Policy::FailFast);
group.spawn(move |task| async move {
    let writer = task.borrow(&view, Access::Write).unwrap();
    task.yield_now().await?;
    writer.set(0, 42).unwrap();
    Ok(())
});
assert_eq!(group.run(), [Exit::Completed]);
assert!(owner.try_close());
```

- **借用跟随任务。** 同一 `TaskKey` 跨线程不变。移动许可可发送但不可并发共享。`closed` 在每次轮询时检查任务身份，检测自身借用；登记后同一任务又取得许可也会收到唤醒。关闭通知不在持有登记表锁时调用。`View::wait_closed` 和 `Ticket::wait` 不得阻塞工作线程。
- **结构化退出。** `Group::run` 只在所有任务完成清理后按提交顺序返回结果。`Policy::FailFast` 在发现错误时请求停止其他任务；`All` 收集全部结果。`Control::cancel` 和 `expire` 竞争，首次请求生效。不是抢占式取消：已在执行的轮询若返回完成，则保留实际结果；若挂起，下次分派时清理而不继续轮询。未启动的任务只销毁已接收的捕获值。
- **任务体结束不等于清理完成。** 先固定退出原因，在独立异常边界内销毁任务体；`issue` 用独立线程模拟异步请求，先取得独立固定令牌，回调退出并解除固定后才确认结束。等全部确认后按登记逆序执行任务级 `defer`，非正常退出还执行 `errdefer`。此后才向 `join` 发布完成。运行中任务不会因取消请求而丢失令牌。如果外部操作永远不确认，组不会强行提前返回。
- **等待关系。** `src/runtime/waits.rs` 自动维护组内 `join(All/Any)` 的登记、部分完成、撤销和最终唤醒。`join_until` 有可选截止时间；计时由组调用线程处理。每个登记独立保存终态，唤醒使用最近一次轮询的 waker。`join` 表示对方已清理，不隐式传播其错误，结果由组汇总。
- **边界。** 一组两个工作线程，根任务集合运行前确定。第五阶段允许受限的内部叶任务动态加入；没有嵌套组、跨组依赖或任意动态派生。一个任务只支持一个活动的受管图等待；任意 Rust `select`、外部回调和普通 `View` 关闭之间的混合等待环不在自动检测范围内。移动许可应留在取得它的逻辑任务中，底层 Rust API 不能防止调用者主动传错令牌。禁止用户回调阻塞工作线程或依赖自己的父任务完成。任务级清理不是完整的 JX 块级语义；异常隔离不涵盖 Rust 自身在一次展开中二次 panic 导致的中止。

## 第三阶段：跨资源等待与异步释放

`src/runtime/routes.rs` 管理组内专用存储 `Area` 和单次通道 `Channel`。`join`、等待指定发送者的 `receive` 和等待最后一个持有者归还的 `close_area` 使用同一张图。发送不阻塞，已有一条消息时拒绝重复发送。只有对应通道的消息或相应区域的最后一份许可归还，才能提前解除该条依赖；普通任务完成会同时解除对该任务的剩余依赖。反向索引只找与本次事件有关的等待者。

例如 A 持有区间并等 B 发消息、B 等 C 退出、C 等 A 归还该区间。没有出口时拒绝最后登记的等待，报告三条边的任务、资源和登记位置。若 B 可以改为等 C 或独立任务 D 任一完成，则不能仅凭 A、B、C 构成环报错。`sync` 仍按稳定身份同序取锁，持锁的受管等待在登记前拒绝，不把锁当成可以跨挂起保留的资源。

```rust
use jx_concurrency_probe::{buffer::Access, runtime::{Exit, Group, Policy, Message, Fault}};

let mut g = Group::new(Policy::All);
let data = g.area("payload", b"abc");
let route = g.channel("handoff", 0, 1);
let inbox = route.clone();
g.spawn(move |t| async move {
    let grant = t.acquire(&data, 1..3, Access::Write)?;
    t.send(&route, &Message::Pin(grant.clone()))?;
    assert_eq!(t.read(&grant, 0), Err(Fault::Revoked));
    t.close_area(&data, "sender:close", None).await
});
g.spawn(move |t| async move {
    let Message::Pin(grant) = t.receive(&inbox, "reader:receive").await? else { unreachable!() };
    assert_eq!(t.read(&grant, 0)?, b'b');
    t.release(&grant)
});
assert_eq!(g.run(), [Exit::Completed, Exit::Completed]);
```

- **跨任务固定许可。** `Grant` 是受管权限的别名，不是可解引用的地址。每次发布成功后生成新编号，旧别名全部失效；发布失败不改变原权限。接收者尚未取出消息就退出也会归还许可。`close_area` 一旦开始就禁止新许可和转交；超时、拒绝自等或死锁诊断都不会重新开放。这里通过调度器互斥量校验每次受管句柄操作，只验证协议，不能推导普通 JX 访问的代价。普通 `View` 和外部原生指针不能悄悄转换成 `Grant`。
- **真实 Linux 读取。** `src/runtime/io.rs` 用独立线程读取 `UnixStream`，每次最多暂存 4096 字节，允许短读。读取期间独占固定目标区间。显式取消或丢弃 `ReadRequest` 与整次写回竞争，取消先到则丢弃迟到数据；写回先到则不回滚。取消任务组要到任务体实际丢弃请求才进入这场竞争。取消不会强行中断系统调用或还原已消费的流数据。默认读取期限 5 秒；请求就绪不等于回调已解除固定，任务清理和汇合仍等确认。这不是零拷贝，也不是 C 异步 ABI。
- **进程退出恢复。** `src/region.rs` 使用 Linux `/dev/shm` 的私有目录和按偏移读写的临时文件，不使用 `mmap`。单个协作子进程写暂存记录；父进程回收子进程、移除暂存名称，确认退出成功、长度和所有编码单元完整后，才将文件句柄作为新版本发布。写到一半退出、写完后异常退出、空洞或短记录均保留旧版本。每字节编码成两个非零单元以识别空洞，不是校验和。`tests/region.rs` 的 `worker_entry` 仅由测试启动的真实子进程运行，在父测试列表中标记忽略。要求 `/dev/shm` 可写；不覆盖父进程崩溃、多写者、非协作进程或持久化。阻塞式进程监督不允许在 `sync` 或调度工作线程中运行。

## 第四阶段：编译期借用与存活期

`src/analysis.rs` 定义独立实验指令，不读取 `.jx`。指令号既是诊断位置，也是指令所定义的值编号；引用只能指向文本中更早的定义。分支和回跳可以改变执行顺序，所以还必须检查每条可达路径都已完成定义。示例中写借用在两条路径的不同位置结束：

```rust
use jx_concurrency_probe::{analysis::{Base, Mode, Op::*, Place, Program}, buffer::Access};

let x = Place::new(Base::Local(0), 0..1);
let code = Program {
    locals: vec![1],
    ops: vec![
        Borrow(x.clone(), Access::Write), // 0
        Write(0, 42),                    // 1
        Branch(3, 4),                    // 2: false 时不再使用写借用
        Read(0),                         // 3: true 时最后使用写借用
        Borrow(x, Access::Read),         // 4: 两条路径都能安全借用
        Read(4), End,
    ],
    ..Program::default()
}.compile().unwrap();
let a = code.run(Mode::Checked, &[], &[true], 10).unwrap();
let b = code.run(Mode::Optimized, &[], &[true], 10).unwrap();
assert_eq!(a.output, [42, 42]);
assert_eq!(a.output, b.output);
assert_eq!((a.checks, b.checks), (2, 0));
assert_eq!(code.run(Mode::Optimized, &[], &[false], 10).unwrap().output, [42]);
```

- `src/flow.rs` 对每个槽前向传播可能未赋值的路径，反向传播最后一次使用所需的存活信息。`src/analysis/check.rs` 将别名、返回参数的同步调用和闭包捕获追溯到最初的借用。字段使用布局提供的字节偏移，嵌套切片换算为同一存储内的绝对区间。不同名称不代表不同存储。
- 编译器区分当前指令相同、但已移动资源、未汇合子任务或延迟读取不同的路径，在控制流边上生成归还列表。`Spawn` 只接受只读捕获，显式或退出时隐式汇合。`Submit` 的成功边才转移整个局部；失败边保留资源，可重试。`Auto` 在此专指提交一个独占的本地所有者，不会偷偷复制，也不替代作用域内的只读共享。`Copy` 复制独立数据，不能绕过在用的写借用。
- `Local`、`Frame`、`Heap` 是规划结果，不是测得的栈/堆分配。跨挂起使用的存储保留到帧；返回可追踪局部地址时结果拥有原分配并保留区间和读写能力。外部输入、后台任务和无契约的外部指针逃逸保守拒绝。未实现任意指针解引用或 C 调用。
- `src/analysis/execute.rs` 的 `Checked` 模式逐次登记借用；`Optimized` 仅对本次调用新建且不与调用者共享的局部存储使用安全索引。来自外部的输入始终查真实借用表。`checks` 只统计 `Borrow` 的动态准入次数，边界和只读规则仍有效。`run_traced` 可观察取消或错误时先汇合再按逆序执行已登记的 `DeferRead` 与 `ErrDeferRead`；正常返回跳过后者。
- 第四阶段的同步对照入口 `run` / `run_traced` 通过布尔序列选择分支或提交结果，按汇合点模拟子任务读取，**不使用调度器**。函数体只支持同步读写和返回参数别名，读写作用于区间首字节。没有递归函数、任意动态对象布局或任意闭包代码。单程序最多 512 条指令、4096 个路径状态，另限展开工作量、执行步数和输出；超限报错，不降级安全检查。

## 第五阶段：在真实工作线程上执行分析后的 IR

`Compiled::schedule` 让一份不可修改的分析结果供多个根协程复用。下面的亲子协程都真实跨线程迁移；最后的写入只能发生在子任务完成并归还读借用之后。

```rust
use jx_concurrency_probe::{
    analysis::{Base, Op::*, Place, Program, Schedule},
    buffer::Access,
    runtime::{Exit, Group, Policy},
};
use std::sync::Arc;

let x = Place::new(Base::Local(0), 0..1);
let code = Arc::new(Program {
    locals: vec![1],
    ops: vec![
        Borrow(x.clone(), Access::Write), Write(0, 42),
        Borrow(x.clone(), Access::Read), Capture(vec![2]), Spawn(3),
        Suspend, Join(4),
        Borrow(x, Access::Write), Write(7, 9), Read(7), End,
    ],
    ..Program::default()
}.compile().unwrap());
let mut group = Group::new(Policy::All);
let receipt = code.schedule(&mut group, vec![], Schedule::default()).unwrap();
assert_eq!(group.run(), [Exit::Completed, Exit::Completed]);
let r = receipt.take().unwrap();
assert_eq!(r.execution.output, [42, 9]);
assert_eq!(r.execution.checks, 0);
assert_eq!((r.migrations, r.child_migrations, r.joined), (1, 1, 1));
```

- `src/analysis/execute/scheduled.rs` 消费编译器的控制流边和归还列表。只有 `Branch` 消耗布尔选择，`Submit` 的边由真实提交结果决定。`Suspend` 主动让出，连续执行 1024 条指令也会让出。`migrations` 只数这些让出前后观察到的线程变化，不数等待 `join` 造成的切换。
- `scheduled/data.rs` 只把只读能力或完整所有者交给子任务。外部 `View`（包括同一存储的不同子视图）总是按真实区间登记可迁移的许可。子任务复用已获准的读许可，关闭开始后不能再登记新许可。`Optimized` 只省去新建局部的借用登记，仍用 Rust 安全索引及原子字节作为存储后盾，不意味着普通 JX 对象可直接共享。`Checked` 连局部也登记。检查计数只含 `Borrow` 指令。
- `src/runtime/leaf.rs` 在调度器锁内决定接收还是拒绝。容量不足或已停止则保留原所有者。`Schedule::capacity` 限制单个根的在途所有权作业，0 可验证拒绝路径。`Copy` 的独立数据只在接收后计入累计 16 MiB 预算。接收后即使未启动就取消也由任务系统析构；`accepted` 等于已交付的 `execution.sent.len()` 加未交付的 `reclaimed`。交付表示子任务已把分配移入结果，不等于立即释放，调用者丢弃结果后才回收。读取 `Payload::bytes()` 仅用于检查，会复制字节。
- 每组最多累计 65,536 个内部叶任务（含已完成的）。叶任务只执行受控读取或交付，不等待其他任务、不能再次派生，也不能成为预声明的通道端点。`Join` 使用等待图；作用域末尾只等这类无依赖叶任务时，直接等待计数归零。`Group::run` 按创建顺序返回所有出口，包括叶任务。子任务读取按显式汇合顺序、其余按派生顺序收集，不靠工作线程抢先顺序排列。
- `Cancel` 请求停止当前作用域；`Group::run_until(Some(instant))` 到期则请求停止整组，但必须等使用者退出后才能返回。取消或异常销毁任务体时，整个帧连同未归还的许可转交给清理阶段，先等叶任务与回调结束，再按逆序执行延迟读取，最后释放帧。成功退出才发布返回地址。`Receipt::take()` 是非阻塞、一次性的，宜在根任务汇合或整组完成后读取；启动前取消没有帧也没有报告，以调度器出口为准。
- 这里没有新增 `.jx` 语法或真实编译后端。当前 IR 只验证受限读取子任务及单向所有权交付，不解析任意函数体，不把地址传给 C，也不把不同任务间的写入自动变成安全操作。截止是协作停止，不强杀线程。单个同步指令及其清理仍可能耗时。

## 如何解读结果

`stress N` 逐次检查 N 个任务的结束状态和析构次数、N 个缓冲区的关闭竞争，以及 8 个线程共 8N 笔反向转账的余额。获胜方分布随调度变化，并不是吞吐量指标。`tests/waits.rs` 另用全部六种完成顺序对照 3,375 种三任务依赖组合。

`cost` 在同一线程中预热两对、交替计时二十对，每轮检查结果。CSV 每行是整批纳秒数，标准错误输出每操作中位数。读操作基线为 `RwLock` 加原子字节，转账为两个已知顺序的 `Mutex`，队列为直接传送 `u64` 的有界通道。原型多做了权限、顺序或任务状态检查；不包括跨核唤醒和 JX 程序执行。不要把这些延迟换算为语言性能。

`migration N` 在一块存储上同时保留 N 个不重叠的写借用，逐次校验真实线程切换、内容、清理和汇合，再运行取消/到期的确定顺序与竞争批次。额外的协作让出次数会随调度变化。`dispatch` 每批 128 个任务各迁移 256 次，输出任务数、每任务迁移数、组执行纳秒数；计时含两线程启动与汇合，不含构造任务。比较不同构建应固定相同两核，预热并轮换顺序。

`transit N` 检查转交与关闭竞争中，成功和拒绝两条路径的权限及最终归还情况。`pressure N` 要求 N 为 2 至 16384 的二次幂，分别输出 N 个乱序独占区间的申请/使用/归还耗时和 N 对收发协程的组执行耗时，单位为整批纳秒。超过 32 份且全部为非空独占写时，区间登记表可建立按起点索引；允许重叠的读或空区间会回退到通用检查。

`loans` 比较相同 IR 的逐次登记和选择性消除模式。每批 20,000 次循环，预热两对，交替测量二十对。逐次验证完整输出、动态登记数和外部写入。计时含局部存储创建、指令解释和输出收集，不含程序编译与外部输入准备；单次编译时间另列。两种模式共享归还计划，因此还用 `tests/loan_paths.rs` 的独立区间和路径预期对照，不把差分结果当作形式化证明。

`scopes N` 混合实际读借用、所有权交接、拒绝、作用域取消、组取消及到期，核对每次交接、回滚输出和资源关闭。`scheduled` 每批 128 个根任务各执行 512 轮读写和一次真实派生、让出及汇合，预热两对后交替测 16 对，逐次核对输出、准入及迁移计数。`scheduled N` 单独测 N 次显式复制及作用域末尾集中汇合。两者都只计整组 `run` 耗时，含工作线程启动和清理，不含 IR 编译、调用方构造任务或事后核验。不是 JX 正式 Benchmark。

未验证真实 JX 编译器控制流、任意外部等待环、直接共享映射与监督者崩溃恢复、真实 C ABI 生命周期或完整 `defer` 语义。
