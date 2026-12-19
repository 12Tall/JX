# 宿主依赖与平台服务

[v0.3.0 路线图](v0.3.0-plan.md) · [原生后端](native-backend-plan.md#复验依赖) · [目标平台](target-platforms.md#运行时按能力选择)

[05-B1 宿主服务迁移](#05-b1-宿主服务迁移)于 2026-12-19 复验。以下保留 03-B1 和 03-B2 的对照记录。

审计范围为 Linux x86-64 上的静态 musl 发行配置，包含 A1 的文件读取和 A2 的检查转换。跨目标部分只核对构建时的能力检查。

**构建依赖与运行依赖分开核对。** 默认构建在 `jx` 进程内生成独立 ELF。宿主仍使用 Rust 标准库和静态 musl。Rust 参考构建另需 `rustc`。静态 ELF 没有动态依赖，单凭这一点无法判断是否包含 libc。

## 编译器宿主

此表记录 03-B1 基线。05-B1 变动见[迁移记录](#05-b1-宿主服务迁移)。

下表区分普通构建与在同一进程中运行用户代码的 VM、JIT。制作发行版所用的 Cargo、Rust 目标库与链接工具不随默认构建调用。

| 服务 | 编译和发布产物 | VM 与 JIT 额外路径 |
| --- | --- | --- |
| 分配 | 模块图、类型、IR、镜像使用 Rust 容器与分配器。大块 IR 校验临时页由 [Linux 映射接口](../src/machine.rs)管理。 | VM 值使用 Rust 堆。JIT 直接映射匿名页，先写入、再改为只读可执行，最后解除映射。 |
| 文件 | [加载器](../src/module.rs)规范化路径，核对普通文件并读取 UTF-8 源码。[发布器](../src/machine/host.rs)排他创建同目录临时文件，写完同步，硬链接到输出名，再删除临时名。 | [文件读取](../src/stdlib/fs.rs)使用 Rust 文件接口。Linux 以非阻塞方式打开，校验类型，限长读取。Unix 上显式关闭以检查关闭错误。 |
| 时钟 | 默认构建的本次样例没有任务截止时间。 | [任务执行器](../src/stdlib/worker.rs)以 `Instant` 和 `Duration` 计算超时与截止时间。系统调用记录不能覆盖所有取时路径。 |
| 线程 | 默认构建样例未创建工作线程。显式 [Rust 构建](../src/native.rs)启动 `rustc` 子进程，并用作用域线程写入源码。 | Rust 线程执行任务，按 `available_parallelism` 决定扩容。实测尝试访问 `/proc/`、`/sys/`。 |
| 同步 | 发布依赖文件同步与无覆盖链接。Rust 构建要等待写入线程及编译子进程。 | 任务依赖 `Arc`、`Mutex`、原子状态、通道、等待和线程回收。文件持久化和线程同步是两类服务。 |

## 生成程序

| 服务 | 默认 JX 与显式 `--backend=jx` 的 Linux x86-64 ELF | 显式 `--backend=rust` 的参考产物 |
| --- | --- | --- |
| 分配 | 数据区按需置零，受管句柄使用低地址。[数组](../src/machine/x64/array.rs)使用 `mmap`、`mremap`、`munmap`。 | Rust 分配器与静态 musl，独立于编译器进程。 |
| 文件 | [文件工具](../src/machine/x64/read_text.S)直接执行 `openat`、`fstat`、`read`、`write`、`close`、`renameat2` 和 `unlinkat`。 | 与 VM 共用 [fs.rs](../src/stdlib/fs.rs) 的错误策略。参考路径用 [Rust 文件接口](../src/stdlib/file_io.rs)，显式检查关闭错误。 |
| 进程 | 启动栈提供参数。按需分配一个 16 字节状态槽，保存栈指针、退出码和标准错误换行标记。 | 从 `args_os` 保留参数原始字节，结束时返回 `ExitCode`。 |
| 时钟 | [线程运行时](../src/machine/x64/worker.S)调用 `clock_gettime(CLOCK_MONOTONIC)`。 | 与 VM 共用期限策略。参考路径用 [Instant 和 Condvar](../src/stdlib/scheduling.rs)。 |
| 线程 | [计划调度](../src/machine/x64/plan.S)使用 `clone`、`sched_getaffinity`，线程用 `exit` 退出。 | Rust 线程与 CPU 并行度查询，运行无须再启动编译器。 |
| 同步 | 原子操作保护状态提交，`futex` 等待和唤醒，退出前等待线程结束。 | 使用 Rust 锁、原子、通道及线程回收。实际系统调用次数受调度影响。 |

## 接口与错误边界

左列为宿主逐项替换时要保持的语义，函数名表示建议的内部接口。右列是现有 [x86-64 运行时配置](../src/machine/x64/runtime.rs)的能力字段。配置缺失在生成镜像时报告，实际文件失败按运行时契约处理。

| 服务和宿主接口 | 所有权、失败与恢复 | Linux 目标能力及缺失诊断 |
| --- | --- | --- |
| 分配 `map(size, protection)`、`protect`、`unmap` | 成功返回拥有映射的对象，记录实际长度。对齐或大小溢出先拒绝。释放使用原始地址及长度。 | `heap` → `allocator` |
| 文件 `read_text(path, limit)` | 内部拥有文件描述符。读中断可重试，关闭只尝试一次。返回文本或[错误类别](manual.md#stdfs-限长文本读取)。 | `file_read` → `file read`。另需分配器与 `read_text` 助手，后者缺失报 `readText runtime`。 |
| 用户程序 `writeTextNew` | 持有父目录和临时文件描述符，写完关闭后以 `RENAME_NOREPLACE` 发布。 | `file_create` → `file create`。与路径拼接、标准流及取参数共用文件助手，缺失报 `file tools runtime`。 |
| 标准流 | 借用标准描述符，不关闭。直接写流遇失效管道返回 `BrokenPipe`。 | `stdin` → `standard input`，`write` → `output`。 |
| 参数与退出状态 | 原始用户参数在程序运行期可读。设置退出码后继续执行。 | `process` → `process`。 |
| 发布 `sync_file(borrowed_fd)`、`publish(path, bytes)` | 同步借用文件描述符，发布器管理关闭和临时名。链接成功前不能覆盖已有输出。链接成功后删除临时名失败时，输出可能已经存在。 | 仅编译器宿主使用。程序输出由 `write` 控制，缺失报 `output`。 |
| 时钟 `monotonic_now()` | 使用同一单调时间基准，检查期限计算。取时失败不得伪造超时或成功。 | `clock` → `monotonic clock` |
| 线程 `spawn(entry)`、`join(handle)` | 成功创建后才交接任务。创建失败保留输入归属，退出前回收已启动线程。 | `threads` → `threads` |
| 同步 `wait(state, expected, deadline)`、`wake(state)` | 唤醒后重新查状态。限时等待只结束本次等待。取消请求不能替代回收。 | `synchronization` → `synchronization` |

任务组和工作线程调用需要分配、时钟、线程、同步以及工作线程代码。服务齐全但缺少代码时报 `worker runtime`。只有导入、没有使用时，不引入这些依赖。

[目标检查](../src/machine/target.rs)遍历已链接的模块初始化器、分支和清理路径。具体位置由触发操作的源码映射提供。配置切换后重新检查，失败时不调用其他后端。

| 反例 | 实测诊断 |
| --- | --- |
| Linux 模拟禁用文件读取，导入模块在初始化时读取 | `lib.jx:2:14: JX backend: x86_64-linux requires file read` |
| Linux 模拟禁用同步，未走到的分支登记了 `errdefer cancelGroup()` | `main.jx:3:10: JX backend: x86_64-linux requires synchronization` |
| Windows x64 交叉构建使用 `readText` | `x86_64-windows: runtime service unavailable: file read` |
| Linux AArch64 交叉构建同一文件样例 | 字符串参数触发 `unsupported value type`。无产物。 |
| QEMU virt 裸机程序在不可达分支中调用 `readText` | `aarch64-none-virt: runtime service unavailable: file system` |

## 资源预算

| 对象 | 当前上限或计算方法 | 边界行为 |
| --- | --- | --- |
| 宿主普通堆、源码和镜像 | 尚无统一总量限制。16 MiB 的文本读取上限不约束模块加载。 | 不承诺所有 Rust 分配失败均可恢复。后续分配器须单独核对峰值与失败路径。 |
| IR 临时页 | 单次最多 8 MiB，页大小 4096 字节。 | 仅在校验期间使用，禁止执行。 |
| JIT | 最多 256 个驻留入口。热点模式可执行页合计最多 1 MiB。非叶调用共用 1025 × 1024 字节帧区。 | 容量不足时保留已有代码，继续使用 VM。释放入口后归还容量。 |
| 独立 x64 调用帧 | 普通调用最多 1024 层。帧区跨度为 1025 × 最大帧的 16 字节对齐长度再加 16 字节。 | 带延迟函数调用时最多预留 17 个区域，含 16 层清理。虚拟地址预留不等于常驻内存。 |
| `readText` | 路径 1 至 4095 字节。上限 0 至 16 MiB。独立 ELF 临时映射长度为上限加 1，另计结果文本和受管对象。 | 普通文件读取可多取一个字节识别超限。临时映射在成功或失败后释放。 |
| 任务与缓冲区 | 同一 JX 执行线程的嵌套组合计最多 16 个未等待任务。每组最多 8 条计划执行线程。单个资源缓冲区最多 1,048,576 个 `i32`。 | 独立 ELF 每组映射 36,864 字节控制区和计划线程栈，任务记录、输入输出另计。 |

## 本地复验与 B2 基线

运行[依赖探针](native-backend-plan.md#复验依赖)和以下测试。探针只保存调用计数、程序摘要与系统目录类别。临时跟踪文件随测试清理。

```sh
cargo test --locked --offline --bin jx machine::target::
python3 -B -m unittest discover -s tools -p test_runtime_probe.py
```

| 验证对象 | Rust 1.93.0、Linux x86-64 上的观察 |
| --- | --- |
| 默认与显式 JX | 同一任务样例生成的 ELF 逐字节一致。独立执行时创建 3 个线程，共 4 次退出。启动后只使用该样例的 9 种系统调用。 |
| VM、JIT、Rust | VM 与 Rust 任务样例均创建线程。JIT 映射完成可写、可执行、释放三个阶段。隔离工具链后显式 Rust 构建拒绝且不留产物。 |
| 文件 | 输入在编译后创建。移走源码后两个产物都与 VM 输出一致。独立 ELF 读完 3 字节再读到 EOF，关闭文件并解除 4097 字节映射，缺失文件返回 `NotFound`。 |

**B1 基线**使用 `File::sync_all` 同步宿主写出的临时文件。库封装和直接调用内核都能产生相同的 `fsync` 记录，替换时还需核对实现调用链。

已用 `strace` 对默认构建的第一次 `fsync` 注入故障。注入 `EINTR` 后重试成功，再链接并删除临时名。注入 `EIO` 时退出码为 1，清理临时名且不产生输出。已有输出的内容保持不变。

## 03-B2 宿主发布的文件同步

Linux x86-64、64 位指针宿主在 [JX 产物发布](../src/machine/host.rs)时直接同步文件。交叉编译 Windows 或 AArch64 产物时也由宿主同步文件。

| 路径 | 同步调用链 |
| --- | --- |
| B1 | `publish → File::sync_all → musl fsync → Linux` |
| B2 | `publish → sync_output → sync_file(BorrowedFd) → syscall 74` |
| 其余 Unix 宿主 | 继续使用 `File::sync_all`。本轮只在 Linux x86-64 实测。 |

发布器持有文件，`sync_file` 只借用描述符。写完后同步，成功才关闭并以硬链接发布。中断时重试，其他错误保留系统错误码。失败仍清理自建临时名，不能删除事先存在的同名文件。

03-B2 的创建、写入、关闭、链接、删除仍使用 Rust 文件接口。05-B1 迁移了这些操作。两版都不承诺目录同步或整机掉电后的持久性。

[格式化保存](../src/formatter/save.rs)与[自更新](../src/update.rs)仍调用 `sync_all`，宿主仍包含 musl。

### 调用链与故障验收

用 Rust 1.93.0 构建两份静态 musl CLI。比较对象均包含 A2 和 B1，输入为一行 `print(42)` 加换行。以下地址仅用于定位本次构建。

| 证据 | 观察 |
| --- | --- |
| 替换前 | `publish` 的间接调用经重定位槽 `0x40c208` 指向 `File::sync_all`。该函数引用 musl 的 `fsync`。跟踪落在 `sccp`。 |
| 替换后 | `publish` 在 `0x25d524` 调用 `sync_file`。后者将 74 放入 EAX，在 `0x25d6f8` 执行 `syscall`。实际返回地址 `0x25d6fa` 位于该函数内。 |
| 生成程序 | 正常发布和中断重试在新旧两版均生成相同字节。移走源码后运行，输出 42 并成功退出。 |

| 对照场景 | 两版一致的结果 |
| --- | --- |
| 正常 | 排他创建，临时文件描述符同步一次，关闭，链接成功，删除临时名。 |
| 首次同步返回 `EINTR` | 对同一描述符再同步一次，成功后按正常顺序发布。 |
| 首次同步返回 `EIO` | 不重试、不链接，关闭并删除临时名。退出码 1，保留系统错误 5。 |
| 输出名已存在 | 链接返回 `EEXIST`。原文件内容保持不变，清理临时名。退出码 1，保留系统错误 17。 |

以下为三份文件的 SHA-256。构建环境和源码发生变化时，以同次对照结果为准。

```text
B1 CLI  0a313085d8ad4e87d1ceb1c46fc7e0adbea73886de3abafbfd424864d241e6f7
B2 CLI  d4ad9ed14bb5f65f3230b0d50a53d2fbc0b9edfeaab6157ed6fc157eebd1e074
ELF     e691c718e4ac0e24bbc0af6fe92dfe06153807027d770b354eb591f51c7a128e
```

### 如何复验

[发布探针](../tools/publication_probe.py)依赖 `strace` 故障注入与 `readelf`，报告使用新文件名。追加 `--before <旧版路径>` 可对照两版。仅传新版也会核对四种场景。

```sh
cargo build --locked --offline --release --target x86_64-unknown-linux-musl
jx=target/x86_64-unknown-linux-musl/release/jx
python3 -B tools/publication_probe.py --jx "$jx" --out target/publication.json
cargo test --locked --offline --bin jx machine::host::
python3 -B -m unittest discover -s tools -p test_publication_probe.py
objdump -Cd --disassemble=jx::machine::host::publish "$jx"
objdump -Cd --disassemble=jx::machine::host::sync_file "$jx"
```

使用带栈回溯的 `strace -k -e trace=fsync` 跟踪一次正常构建。用 `addr2line -Cf` 核对指令所属函数。对基线的间接调用，再用 `readelf -rW` 解析重定位槽。

## 后续宿主迁移与内存预算

以下是 03-B2 制定的工作顺序。05-B1 已覆盖前四项的核心路径，保留全局 Rust 分配器。

| 次序 | 服务 | 交付和验收 |
| --- | --- | --- |
| 1 | 文件发布与读取 | 先隔离临时文件、完整写入、无覆盖链接和清理。再迁移普通文件读取，分别复验源码诊断与用户文件错误。保留参考后端。 |
| 2 | 独立分配器 | 复用[页映射](../src/machine.rs)的所有权约束，从可整批释放的编译临时区开始。核对对齐、算术溢出、扩容失败和异常清理。 |
| 3 | 单调时钟 | 保持绝对期限，记录读时失败。对照超时、取消和正常完成竞态。 |
| 4 | 等待、唤醒与线程 | 先验证原子状态、重复唤醒和超时等待，再切换线程创建、栈和回收。失败时不得提前交接输入。 |
| 5 | 长寿命对象及剩余依赖 | 迁移 REPL 和任务共享对象。逐项复核格式化、自更新、进程启动与宿主启动代码，按调用链记录剩余 libc 服务。 |

### 分配器与生命周期设计

页提供者负责映射和解除映射。上层按生命周期管理区域。首轮只迁移能够证明没有逃逸引用的临时数据。持有文件、线程或引用计数的对象仍须在归还内存前执行析构。

| 生命周期 | 分配与归还 | 预算和越界处理 |
| --- | --- | --- |
| 一次 IR 校验 | 复用当前不可执行临时映射，回调结束即释放。 | 保留单次 8 MiB 上限。先检查元素数乘大小及向上对齐。 |
| 一次编译 | 临时小对象在页内按对齐递增分配，大块单独映射。模块图、生成镜像和临时区分账。无引用后整区归还。 | 申请前核对剩余额度。失败不提交新对象，扩容失败保留旧块，退出后占用回到基线。 |
| JIT 入口 | 可执行页与数据页隔离。入口释放归还容量，最后一个使用者释放共享帧区。 | 保留 256 入口、热点代码 1 MiB、共享帧 1,049,600 字节的独立约束。 |
| VM 与 REPL | 成功声明跨轮存活。失败提交释放未提交值，同时保留仍可达的绑定和别名。 | 统计跨轮存活字节和峰值。用重复成功、失败和回滚检查持续增长。 |
| 工作线程 | 每组单列栈、任务记录、输入和结果。启动成功后移交，等待结束后回收。 | 跨组共享存储只计一次。仍遵循 16 项未等待任务和每组 8 条计划执行线程的上限。 |

### 宿主内存测量基线

使用 `/usr/bin/time -f '%M'` 记录单次默认构建的最大常驻集。两版交替各运行三次，表中为中位数，单位 KiB。每次使用新输出名，每对产物均逐字节一致。

| 输入 | B1 | B2 |
| --- | ---: | ---: |
| [任务示例](../examples/runtime.jx)，661 字节 | 3,336 | 3,464 |
| `const a:i32[]=[…]`，顺序列出 0 至 65,535，再打印长度与末项，382,147 字节 | 15,524 | 15,540 |

这两组数值只描述采样时的进程峰值。后续按区域分别记录请求字节、映射字节和峰值，核对释放后的存活量。统一限额应在覆盖真实项目、深层模块和长会话后确定。

## 05-B1 宿主服务迁移

Linux x86-64、64 位指针，Rust 1.93.0。宿主指运行编译器、VM 和 JIT 的进程。独立 ELF 的运行时代码未改。生成的 Rust 继续走标准库参考路径。

| 服务 | 新路径 | 所有权和失败行为 |
| --- | --- | --- |
| 分配 | [独立页区](../src/host/memory.rs)用于源码快照及线程栈。私有匿名映射按 4096 字节对齐。 | 拒绝空区及大小溢出。源码从一页开始，读到额外字节才倍增。新映射成功后才替换旧区。 |
| 源码 | [文件接口](../src/host/file.rs)非阻塞打开，以同一描述符校验普通文件、读取并关闭。 | 使用私有副本并验证 UTF-8。文件被截断或替换后，其他 VM 仍可读取原快照。 |
| 发布 | [发布器](../src/machine/host.rs)用 openat、完整写入、fsync、close、linkat、unlinkat。 | 排他创建后才负责清理。关闭只调用一次。写入、同步或关闭失败均不链接，清理失败保留原始错误。 |
| VM 文件与流 | [文件工具](../src/stdlib/fs.rs)使用同一套 Linux 接口。写新文件时固定父目录，以 renameat2 禁止覆盖。 | 只借用标准流。文件读取保留上限加一个字节的判断，写新文件失败时清理自建临时名。 |
| 时钟 | [调度服务](../src/host/task.rs)直接读 CLOCK_MONOTONIC。父子组共享绝对截止时间。 | 取时失败报错。限时观察拿不到完成时间时保留结果，普通 join 仍可回收。 |
| 同步 | 计划线程在组锁内读取通知序号，解锁后按该序号执行 FUTEX_WAIT_BITSET_PRIVATE。 | 绝对期限不随重试延后。唤醒、被中断、序号变化或等待到期后，重新加锁检查任务状态。 |
| 线程 | [glibc 与 musl 线程适配](../src/host/thread.rs)为每条线程映射 2 MiB 栈和一页低地址保护区。 | pthread_create 失败时归还栈，保留输入。pthread_join 确认线程局部析构结束后才解除映射。 |

扩容取当前线程的 CPU 亲和性掩码，最多 8 条计划线程。查询失败保留两条基础线程。该查询不解析 cgroup CPU 时间配额。

**仍由 Rust 提供的服务**包括全局堆、长期可达的 VM 值、互斥锁、结果通道和路径规范化。格式化、自更新及显式 Rust 编译仍使用标准库。没有全进程内存配额。

线程创建和回收保留 pthread，确保 Rust 闭包获得独立 TLS。若底层 join 无法确认线程已退出，宿主终止进程，避免在可能仍活动的栈上继续回收。其他 libc 配置沿用 Rust 线程。

### 故障和内存复验

| 场景 | 观察 |
| --- | --- |
| 第一次扩容返回 ENOMEM，首次读取返回 EINTR | 分别验证旧映射和描述符释放、重试后正确输出 42。 |
| 产物写入或关闭返回 EIO | 未链接，临时名已删除，关闭未重试。旧版与新版的同步中断、同步失败、已有输出和正常发布四种结果一致。 |
| 首次读单调时钟返回 EIO | 报 monotonic clock unavailable。没有返回超时或成功。 |
| 第二次创建线程返回 EAGAIN | 任务票据及邮箱仍显示 queued true。两个栈区都已释放，包括第一个已启动的线程。 |
| 正常运行 [runtime.jx](../examples/runtime.jx) | VM 观察到 3 次创建、3 次线程退出、1 次亲和性查询，无系统目录访问尝试。线程数受机器配置影响。 |

新旧两份静态 musl CLI 交替构建各五次。以 `/usr/bin/time -f '%M'` 采集峰值常驻集，列出中位数。每对产物字节相同。单机采样不能推断所有程序的内存变化。

| 输入 | 迁移前 KiB | 迁移后 KiB |
| --- | ---: | ---: |
| runtime.jx，661 字节 | 3,504 | 3,616 |
| 上述 65,536 个 i32 的数组，382,147 字节 | 15,956 | 15,632 |

[故障探针](../tools/host_probe.py)需要允许 strace 跟踪本地子进程。使用新报告路径。另运行 [发布探针](#如何复验) 和 [运行时探针](native-backend-plan.md#复验依赖)。

```sh
cargo test --locked --offline --bin jx -- host:: stdlib::worker::
cargo test --locked --offline --target x86_64-unknown-linux-musl --bin jx -- host:: stdlib::worker::
cargo build --locked --offline --release --target x86_64-unknown-linux-musl
jx=target/x86_64-unknown-linux-musl/release/jx
python3 -B tools/host_probe.py --jx "$jx" --out target/host-services.json
python3 -B -m unittest discover -s tools -p test_host_probe.py
```

## 06-B1 协程事件循环

[使用方式](manual.md#定时等待与非阻塞字节流开发版) · [示例](../examples/async_bytes.jx) · [调度器](../src/vm/coroutines.rs) · [事件循环](../src/vm/coroutines/events.rs) · [Linux 标准流](../src/host/stream.rs)

单线程 VM 独占各任务的调用帧、迭代游标、值栈和清理记录。每个任务至多登记一次等待。挂起时调用指令已经执行，恢复时调度器只把结果压回值栈并将任务加入就绪队尾。

| 时机 | 处理方式 |
| --- | --- |
| 进入下一轮调度 | 按登记顺序检查计时器与非阻塞读写。某方向暂不可用时，本轮后续同方向请求不会抢先消费数据。 |
| 有就绪任务 | 运行队首任务，直到它让出、结束或报错。持续计算的任务需要主动让出。 |
| 仅剩事件等待 | 对仍有等待者的流调用 `poll`，等待时间取最近期限向上取整的毫秒数。只有计时器时不监听流。 |
| 收到中断或就绪提示 | 重新比较单调时钟与原期限，重试非阻塞操作。每次读写只传输一个原始字节。 |
| 取消或出错 | 丢弃等待记录，释放私有描述符，再按原顺序清理未完成的任务。保留首错，已完成的读写仍然生效。 |

管道、终端和 `/dev/null` 通过 `/proc/self/fd` 打开独立的非阻塞描述符。流式套接字使用单次调用的 `MSG_DONTWAIT`。两条路径均保留调用方的文件状态标志。普通磁盘文件和数据报套接字不在支持范围内。

### 复验协程调度

[CLI 测试](../tests/cli/coroutine_io.rs)让父进程等到计算结果出现后再写入数据，验证计时器和计算能在输入为空时推进。其他用例覆盖多个读者、输出写满、流结束、取消和一次性清理。

[宿主探针](../tools/host_probe.py)保持输入管道为空，检查计算输出先于等待。注入 `EINTR` 后按剩余期限等待。注入 `EIO` 后检查调用位置、私有描述符关闭顺序和清理输出。需允许跟踪本地子进程。

```sh
cargo test --locked --offline --test cli -- coroutines::
cargo build --locked --offline --release --target x86_64-unknown-linux-musl
python3 -B tools/host_probe.py --jx target/x86_64-unknown-linux-musl/release/jx --out target/host-async.json
```

本地调试版和 musl 发布版还分别跑了 32 轮满管道读写。输出管道填满 65536 字节后，由另一个任务消费输入，父进程再排空管道。两个写者依次输出 0 和 255，父进程持有的流标志保持不变。

两种构建还分别通过 4096 字节往返、1024 个计时器到期和 1023 个挂起读者被同组任务取消的检查。网络标准库见 [06-C1](network.md)。
