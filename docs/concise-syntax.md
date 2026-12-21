# JX 简洁语法：设计与分阶段验收

目标是让常用代码短而明确。可推断不等于必须写出类型，省略符号也不能静默改变已有程序。下文区分**当前源码**和**已确认方向**；不按条目数承诺日期或发布版本。下列已实现的简洁语法、面向对象特性与 `jx fmt` 从 v0.1.5 起提供。

## 第一阶段：复用现有执行语义（当前源码）

```typescript
import { pair } from "./pairs"
fn isEven(n: i32): bool => (n & 1) == 0
let n = 0
while n < 3 {
    const {x, y} = pair(n, n + 1)
    if isEven(x) {
        print(`${x} → ${y}`)
    }
    n++
}
```

- **具名函数**可用 `fn f(x) => x + 1` 替代单条返回语句。两种函数体复用参数默认值、模块导出、返回类型检查和尾调用处理。
- **Lambda 表达式**可写成 `x => x + 1`、`(a, b) => a + b` 或 `() => 42`。块体需要显式返回，返回对象时加括号。参见[示例](../examples/lambdas.jx)。
- **分号**：独立成行的 `import` 和表达式函数可省略末尾分号。保留同一行的必要分隔符、传统 `for` 的两个分号和用于消除跨行歧义的分号。不要用逐行正则删分号。
- **条件**：`if`、`while` 省略条件外层括号时，主体须用 `{ … }`，条件仍须为 `bool`。条件最外层的 `名称 {` 开始块；构造结构体可写 `if (Flag { on: true }.on) { … }`。原有括号条件后可接单条语句，出现两种读法时优先保留合法的旧语句。`do…while`、传统 `for` 和 `switch` 的头部不变。

验收：[可运行示例](../examples/modules/concise.jx)、[CLI 测试](../tests/cli/concise.rs) 对照 VM、严格 AOT、REPL、`-e`。同时覆盖旧式单语句、行列诊断、未完成输入、跨模块默认参数、尾递归和失败时不生成文件。

## 第二阶段：调用与具名类型（当前源码）

```typescript
class User(name, age = 18, active = true)
let user = User("张三", active: false)
```

- **命名参数**：普通函数、构造入口和实例方法都支持 `name: value`，位置参数在前。可略过有默认值的中间参数。先按调用处源码顺序计算全部显式实参，再按形参顺序补默认值。VM 和严格 AOT 共享参数名绑定规则，检查重复、未知和遗漏的必选参数。
- **class**：顶层 `class` 与名称同行时声明具名类型并生成同名构造入口。字段、类型身份、共享引用和循环检查沿用 `struct`。VM 未标注字段保持动态，严格 AOT 需要显式标注所有字段。保留 `class` 作为普通标识符的旧写法，不引入 `new`。类体和方法见下文的面向对象第一阶段。原有 `struct` 不变；`jx fmt --migrate` 对改为 `class` 只给建议。

验收：[跨模块示例](../examples/modules/users.jx)、[CLI 测试](../tests/cli/classes.rs)、[任务分配模拟](../examples/bench/schedule.jx)。覆盖 REPL 失败回滚、嵌套默认值、命名尾递归和严格构建失败时不生成文件。

## 第三阶段：遍历与统一解构（当前源码：单层模式）

```typescript
for n, i in 10..13 { print(i, n) }
for {name, age: years}, i in users { print(i, name, years) }
for [x, y] in points { print(x, y) }
```

- **遍历**：元素在前，索引可选、可改名，从 0 开始。每轮建立局部绑定，不覆盖外部同名变量。保留传统 `for`。区间为 `i32` 半开升序区间，字符串按 Unicode 标量遍历。数组以初始长度为上限，逐项读取，遇到不再存在的位置就结束。源表达式只求值一次，不复制整个集合。
- **解构**：声明、赋值、循环元素、函数必选位置参数共用可嵌套的数组或对象模式。函数可写 `fn sum([a, b]: [i32; 2]): i32 => a + b`，后续普通参数的默认表达式可以读取前面解构出的变量。保持交换赋值先读后写；导入仍是只读实时绑定，不是对象快照。

验收：[遍历示例](../examples/iteration.jx)、[CLI 测试](../tests/cli/iteration.rs)、[配送路线基准](../examples/bench/routes.jx)。覆盖空区间、嵌套、`switch`、`continue`、`break`、尾递归、命名参数和默认表达式顺序。[嵌套解构](manual.md#嵌套解构)最多 64 层。[模式内部默认值与剩余项](manual.md#解构默认值和剩余项)覆盖数组和动态对象。

## 第四阶段：调用点推断（当前源码）

```typescript
fn add(a, b) => a + b
fn twice(x) => add(x, x)
print(twice(21), twice("好"), add(4, 5)) // 42 好好 9
```

- VM 仍可动态使用整数、浮点数或字符串。严格 AOT 在支持的类型内按实参组合生成静态函数，相同组合复用。显式标注仍然生效。推断不锁定首次调用，不插入额外的隐式转换或改写源文件。
- 编译器先链接整个模块图，再从调用、默认值和返回路径收集类型信息。递归可从基础分支推断；每个具体实现仍须通过完整类型检查。缺少调用依据、类型冲突、推断无法收敛或超出限制时，严格构建报错，不回退 VM。
- Linux x86-64 独立 ELF 也支持浮点和动态对象。Rust 参考后端 的类型范围见[手册](manual.md)。`class` 字段仍须显式标注才能严格构建。

验收：[调用点示例](../examples/inference.jx)、[CLI 测试](../tests/cli/inference.rs)、[混合调用基准](../examples/bench/inference.jx)。此前仅在 VM 和 Node 对照的 `fib.jx` 与 `tail_loop.jx` 也进入严格 AOT 验收。

## 面向对象：类体、单继承、接口与自动组合（当前源码）

### 面向对象第三阶段：接口与运行时多态（当前源码）

接口用 `interface` 声明。以下示例展示同一个函数如何调用不同对象的方法：

```typescript
interface Speaker {
    speak(): string
}
class Animal : Speaker {
    speak() => "…"
}
class Dog : Animal {
    speak() => "汪"
}
fn greet(who: Speaker) => who.speak()
print(greet(Animal()), greet(Dog())) // … 汪
const group: Speaker[] = [Animal(), Dog()]
for item in group { print(greet(item)) } // 依次输出 … 和 汪
```

- 用 `:` 统一表示继承和实现，多个类型用逗号分隔。例如 `class Dog : Animal, Runnable, Swimmable` 最多继承一个父类，可实现多个接口。
- 无参类声明可省略 `()`，构造调用仍写 `Dog()`。类和接口中的方法省略 `fn`，顶层函数仍用 `fn` 或 `function`。
- 重写方法可省略 `override`。显式写 `override speak() => "汪"` 时，编译器必须检查父类是否有可重写的匹配方法，避免拼写错误被当成新方法。
- 接口采用名义类型，需要显式实现。当前签名使用具名必选参数和显式返回类型，不带默认值、解构或方法体。实现可以省略重复标注；参数名参与匹配。同名同签名的多个要求共用一个实现。
- 通过接口或父类调用时，按实际对象选取方法。编译器能证明调用目标时可以直接调用。与调用点特化不同，混合数组中的同一个调用点可以在运行时选择不同实现。

验收：[接口示例](../examples/interfaces.jx)、[CLI 测试](../tests/cli/interfaces.rs)、[计量器基准](../examples/bench/meters.jx)。覆盖跨模块、混合数组、身份和共享状态、签名冲突、命名参数求值顺序和尾调用。

### 面向对象第一阶段：类体和实例方法（当前源码）

实例方法中的 `this` 始终指向当前实例，无需在参数列表中声明，不设 `self` 别名。无歧义时可省略 `this.`，直接使用字段名或方法名。参数和局部变量优先于同名实例成员；要访问被遮蔽的成员，须写出 `this.`。`return this` 返回同一实例，可用于链式调用。

```typescript
class Counter(value: i32 = 0) {
    set(value: i32) {
        this.value = value
        return this
    }
    get() => value
}
print(Counter().set(42).get()) // 42
```

类体的 `{` 与名称或参数列表结束的 `)` 同行，以保留原有换行后独立语句块的含义。方法可以在类内前向调用，支持默认参数、命名参数、嵌套解构和调用点推断。方法根据接收者的名义类型查找，不是对象字段，不作为独立函数导出。

验收：[计数器](../examples/methods.jx)、[CLI 测试](../tests/cli/methods.rs)、[库存流水](../examples/bench/inventory.jx)。覆盖共享身份、遮蔽、接收者求值顺序、跨模块别名、方法尾递归及 REPL 失败回滚。

### 面向对象第二阶段：单继承、重写和 `super`（当前源码）

在子类实例方法中，`super.方法名()` 从直接父类开始查找实现，仍使用当前实例作为 `this`。例如下面的 `super.speak()` 调用 `Animal` 的实现，不会再次进入 `Dog.speak()`。这与通过组件名调用另一个实例不同。

```typescript
class Animal {
    speak() => "动物叫声"
}
class Dog : Animal {
    speak() => super.speak() + "：汪汪"
}
print(Dog().speak()) // 动物叫声：汪汪
```

### 父类构造参数（方案 C，当前源码）

默认继承父类构造参数，子类只声明新增字段。需要定制时，在父类名后显式传参，可用命名参数。

```typescript
class Animal(name: string, age: i32 = 1)
class Dog(breed: string = "田园犬") : Animal
class Puppy(name: string) : Animal(name, age: 0)

let dog = Dog("旺财", breed: "金毛") // age 为 1
let puppy = Puppy("小白")           // age 为 0
```

自动继承时，编译器按**父类必选 → 子类必选 → 父类默认 → 子类默认**排列构造参数，各组内保留声明顺序。仍可按名字传参。排列只决定参数绑定，不改变显式实参按源码顺序求值的规则。

```typescript
class Animal(name: string, age: i32 = 1)
class Dog(breed: string) : Animal

// 构造签名：Dog(name: string, breed: string, age: i32 = 1)
Dog("旺财", "金毛")                   // age 为 1
Dog("旺财", "金毛", 3)
Dog("旺财", age: 3, breed: "金毛")    // 与上一行绑定相同
```

**子类不得重复声明继承字段**，即使类型相同、只想修改默认值，也会编译报错。要为子类构造调用提供不同的默认值，可将同名参数显式转发给父类。此时参数只用于初始化继承字段，不会新增一份同名存储，也不会改变父类自己的默认值。

```typescript
class Animal(name: string, age: i32 = 1)
// class Dog(age: i32 = 3) : Animal  // 编译错误：重复声明继承字段 age
class Dog(name: string, age: i32 = 3) : Animal(name, age)

print(Animal("旺财").age) // 1
print(Dog("旺财").age)    // 3
print(Dog("旺财", 5).age) // 5
```

重写保留参数名、数量、默认参数的位置和显式类型约束。`override` 可省略，写出时必须匹配已有父类方法。VM 按实例选择普通方法；严格 AOT 在具体类可证时按调用点生成静态实现，第三阶段起也支持通过父类或接口在运行时分派。继承链最多 64 个类，不允许继承环。

验收：[多级继承](../examples/inheritance.jx)、[CLI 测试](../tests/cli/inheritance.rs)、[阶梯电价](../examples/bench/tariffs.jx)。覆盖重复字段、转发、签名不匹配、错误重写、继承环、跨模块名义类型、父类默认值的作用域及 `super` 尾调用。

### 面向对象第四阶段：普通组合与自动组合（当前源码）

```typescript
class Engine(power: i32 = 100) { start() => "发动机启动" }
class GPS { navigate() => "开始导航" }
class Battery { charge() => "正在充电" }
class Car(name: string, ...Engine, ...GPS, battery: Battery)

let car = Car("小蓝", Battery())
print(car.start())          // 自动转发给 Engine
print(car.navigate())       // 自动转发给 GPS
print(car.battery.charge()) // 普通字段，显式访问
```

- `字段名: 类型` 保留普通组合；`...类型` 由编译器转发组件方法，不复制实现，也不建立继承关系。`Car` 可以调用 `start()`，但不能因此当作 `Engine` 使用。
- **访问权限**：自动组合的组件名和别名仅供外层类内部使用。例如 `class Car(...Engine(200) as engine)` 对外允许 `car.start()`，不允许 `car.engine.start()` 或 `car.engine.power`。需要直接访问组件时，使用普通组合 `class Car(engine: Engine)`，此时 `car.engine` 是公开字段。无需为此增加访问权限关键字。
- 多个组件可与单继承、多接口共存。没有冲突的方法自动转发，调用目标可静态确定时优先直接调用。
- 每次构造外层对象时，都会创建独立的组件实例。`...Engine` 等价于 `...Engine()`，沿用普通构造调用的必选参数和默认值规则。
- 显式传参可用位置参数或命名参数，例如 `...Engine(200)` 或 `...Engine(power: 200)`。也可引用前面已初始化的参数，例如 `class Car(name: string, power: i32, ...Engine(power))`。

若多个自动组合组件提供同名方法，外层类必须显式定义该方法，否则编译报错。不能按声明顺序静默选择。方法体中的 `Engine.start()` 指当前对象持有的 `Engine` 实例，不是静态调用。可以用 `start() => Engine.start()` 只选一个组件，也可以依次调用多个组件：

```typescript
class Engine { start() { print("发动机启动") } }
class GPS { start() { print("导航启动") } }
class Car(...Engine, ...GPS) {
    start() {
        Engine.start()
        GPS.start()
    }
}
```

### 重复组合与别名（当前源码）

同一类型只组合一次时可以省略别名。组合多次时，每个实例都必须用 `as` 指定不同的别名。各实例状态独立，别名只用于区分实例，不会自动解决方法重名。

```typescript
class Engine(power: i32) {
    start() => "启动"
}
class Car(...Engine(200) as front, ...Engine(300) as rear) {
    start() => front.start()
    startRear() => rear.start()
}
```

这里 `Car` 显式定义 `start()`，选择前发动机；`startRear()` 则调用后发动机。省略任一别名、重复使用同一别名或删除 `Car.start()` 都应编译报错。

外层构造参数绑定后，先初始化父类，再按书写顺序创建本类组件。组件不增加构造形参。含自动组件的类必须用构造调用。父类和组件同名方法也需要显式选择，组件方法中的 `this` 指组件自身。继承和自动组合的混合依赖路径最多包含 64 个类，不能成环。

验收：[双发动机](../examples/composition.jx)、[CLI 测试](../tests/cli/composition.rs)、[装配线基准](../examples/bench/assembly.jx)。覆盖跨模块、独立状态、访问限制、命名与默认参数、父类和接口分派及尾调用。

### 面向对象第五阶段：方法分派与对象访问优化（当前源码）

- VM 在同一次执行中为每个方法调用点缓存最多四条查找路径。缓存保存方法位置和组件字段槽，不保存对象。即使两辆车类型相同，每次调用也要从当前车辆取得自己的组件。`super` 仍从词法父类开始查找；REPL 下次执行不沿用旧路径。
- 已知名义类型的局部变量可以按槽读写已声明的字段。动态属性仍按名称查找。字段写入仍检查类型和循环引用，同一次构造涉及的数组转换仍须全部成功后才提交。
- 严格 AOT 保留完整的接口契约校验，但只生成实际引用的普通分派或尾调用分派函数。静态目标仍可直接调用，异构集合仍按实际类型选择实现。

验收：[配送车队](../examples/bench/fleet.jx)与 [Node.js 对照](../examples/node/fleet.js)按相同规则模拟 6 辆车共 20,480 趟配送。[独立参考](../tools/test_benchmark.py)按车辆分别累加里程，核对巡检次数、货量、费用和按派车顺序计算的校验和。基准计时不包含参考计算。

## 简洁语法第五阶段：可追溯的 `jx fmt`（当前源码）

默认预览单个 `.jx` 文件，按原始行列说明原因和前后差异。只有 `--write` 写入；`--interactive` 按行确认，退出时撤销本次选择。格式化保留换行、注释、字符串、数值拼写及完整模板。复用解析器标记语句边界，保留必要分号：例如 `if ([1])[0] == n { ; }` 中的分号能阻止旧式条件解析把 `n {}` 当作记录。

`--fix` 清理无语义作用的空语句；`--migrate` 迁移函数声明与严格比较写法，`struct` 转 `class` 仅建议。`--types` 按入口模块展示严格 AOT 可推断的签名与顶层绑定，不执行代码，不写回类型。`--all` 合并这些选项，不代表同意写入。

验收：[CLI 测试](../tests/cli/formatter.rs)、[操作手册](manual.md)。候选结果重新解析并检查幂等性，交互选择后再次核验解析；文件在确认期间变更或无法安全替换时拒绝覆盖。
