<div align="center">
  <img src="assets/jx-mascot.jpg" alt="JX 吉祥物：系着 JX 围巾、托着代码符号的麋鹿" width="220" />

# JX

**三面合围，一侧留白 · Three Sides Enclosed, One Open**

</div>

JX 是一门以 JavaScript 语法为基础的语言，也是一个面向系统工具、并发服务和计算任务的独立运行时。目标是让同一个项目既能直接运行动态脚本，也能把类型明确的代码编译为原生机器码。

> **设计阶段 · 首期目标：Linux x86-64 本机。** 目前没有可运行的 `jx`、安装包或性能实测。下文是设计示例，不是已发布的接口。

## 从脚本到原生程序

下面两个函数都返回较大的值。第一个接受动态输入；第二个只接受 `i32`，编译器可以直接生成机器码，无需等待 JIT 预热。

```typescript
function larger(a, b) {
    return a > b ? a : b;
}

function largerInt(a: i32, b: i32): i32 {
    return a > b ? a : b;
}
```

类型标注是可选的。编译器能证明类型和操作语义时，也可以直接编译未标注的代码。对只能从运行时反馈推测类型的代码，JIT 需要检查假设，失效时正确回退。

### 命令行草案

```sh
jx                                    # 进入 REPL
jx main.js                            # 运行 JavaScript 源文件
jx main.jx                            # 运行带 JX 扩展的源文件
jx build main.jx -o app --aot=strict  # 无法静态编译时报告原因
jx build main.jx -o app --aot=hybrid  # 为动态部分保留必要的运行时
```

## 设计方向

| 领域 | 目标 |
| --- | --- |
| 语言 | 可选静态类型、Unicode、泛型、闭包、空值检查、`try/catch`、双变量错误处理与 `defer` |
| 执行 | 自研 VM、GC、调度器与 JIT，支持尾调用、静态编译、混合 AOT 及按需裁剪 |
| 并发 | 标准异步与显式协程分开，借助轻量任务、独立执行域、原生线程和进程并行工作 |
| 系统 | POSIX 风格接口、直接 C ABI、位域、紧凑布局，以及受检查的底层内存操作 |
| 标准库 | 内置 JSON、Protobuf，分阶段提供网络、HTTP 和 RPC 能力 |

[阅读 JX 设计纲要](docs/design.md) · 语言语义、内存安全、执行策略、平台边界与验证方法

## 平台与实现路线

先用 Rust 和 musl 在本机 Linux x86-64 上验证语言核心和运行时。后续目标是用 JX 编译自身，让核心逐步脱离 libc，并支持面向 Windows 等平台及其他 CPU 架构的交叉编译。

## 吉祥物

JX 的吉祥物结合了奇美拉与麋鹿的形象。鹿角像一对留有开口的花括号。「三面合围」指类型、内存与资源生命周期的约束；「一侧留白」指开发者仍可选择动态脚本、静态编译或显式的原生接口。

## 许可证

待定。
