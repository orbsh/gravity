# 0019 — schematic 退场：一个组合就是一段 score 程序

> **语言：** [English](0019-schematic-becomes-score.md)（主）· [中文](0019-schematic-becomes-score.zh-CN.md)

**状态**：提案（2026-12-02）。修订 ADR-0011（组合是一张图）。依赖 score ADR-0001、effector ADR-0007、aura ADR-0055。
**日期**：2026-12-02

## 背景

ADR-0011 裁决"一个技能的组合是一张图"——步骤、控制边、数据边、一份 run 文档——并明确那条裁决讲的是**形状**，不是谁拥有语法。`schematic` 一直是这个形状的实现：`schematic::validate`、`schematic::ready`、`schematic::Kind::{Call, End}`、一份 `Plan` 与一份 `Run`，由 gravity 自己的 `plan` / `ready` / `advance` 工具驱动（`crates/booth/src/tools.rs`）。

此后有两件事变了。

第一件是机械的：gravity 扛着一段不是它写的折叠，针对一种没有别人读的文档格式，而且得让 `advance` 在 ADR-0011 列的那些待定、分叉、重放的情况下保持正确。那是运行时里的运行时。

第二件是结构性的：score 是一门图语言，具备 ADR-0011 要的那些性质——协议大小的语汇、一个入口、能让一次 run 可重放的 journal、一遍静态检查——而它现在有了原先缺的出口：一步它不实现，由宿主回答（score ADR-0001）。写成 score 程序，一个技能的校验、执行和 journal 就来自一个专门干这件事的 crate，并且作为普通代码行在 booth 里跑。

## 裁决

**裁决 —— 一个技能的 body 是一段 score 程序，作为代码行由 `score` 载体执行；schematic 与 gravity 的 `plan` / `ready` / `advance` 工具退场。ADR-0011 的图形状保留，变的是谁拥有这份文档和它的运行时。**

### 1. 映射

ADR-0011 §3 的原语，逐个：

| 0011 | 今天（schematic） | 之后（score） |
| --- | --- | --- |
| `call` —— 执行器回答，答案让这一步完成 | `Kind::Call { code }` | 一个**语言没有的步骤**，名字就是工具：`hits = search_web(query: q)`；值就是这一步的值，答案在构造上让这一步完成 |
| `send` —— 消息单向发出，投递即完成 | 没有读者读的 `Kind::Call` | 同一个步骤；单向性是宿主的事，不是图的事 |
| `request` —— 声明式的请求；数据回来之前不完成，可能要几天 | `Run` 里挂着的一步 | **今天表达不了。** score 的下一步（`Answer::Pending`，score ADR-0001 §7）正是它；在它落地之前，这类 run 留在老路——见 §4 |
| 控制边 `when` | 边上的 `when` | `-[cond]->` 守卫，同义 |
| 带回边 `budget` | 边上的 `budget` | 图里的一个计数器加一个守卫；没有引擎级预算 |
| 数据边 | `inputs` 引用 | 普通边：依赖就是那条边，不是要去解析的引用 |
| run 文档 | `schematic::Run`，gravity 持久化 | score 的 journal（JSONL），每次 run 一个文件，用 `resume` 重放 |

### 2. gravity 对着哪些名字写图

gravity 手里已经有那张工具表：每个（别名 × 语言）一道 mount，source 是 runner，entry 是 `execute`（ADR-0001 / ADR-0002）。aura 的寻址规则是"booth 的键就是它的名字"（aura ADR-0055 §1），所以一个叫 `search_web` 的步骤直接到键为 `search_web` 的那道 mount，中间没有表。于是 gravity 只发一样东西：程序文本。

静态保证就在这里，而且它是 gravity 的：图与它够得着的地址是同一张表的两个后果，因为工具的名字**就是** mount 的键。模型编出来的名字没有 mount，在发火时死掉。

要不要预检是每一轮的决定：

- gravity 自己照可信的表写出来的组合：`check_tools: false`——写的时候已经查过；
- 工具表来源 gravity 不能担保的那一轮（外部导入的技能、运行时递过来的别名表）：`check_tools: true`，dispatch 在 realm 存在之前把每个名字解析一遍。

### 3. gravity 保留什么

- **工具注册表**与 mounts（ADR-0001 / ADR-0002）——名字在那里变成执行器。
- **模型循环**、渲染、取消：都和图无关。
- **`request` 那条路径**，直到 score 的 `Pending` 落地（§4）。
- **一次 run 的渲染**：现在读 journal（`values`、`order`、`waiting`），比折叠里那份内存中的 `Run` 更好用，因为那就是重放用的文档。

### 4. 缺口，说清楚

score 表达每一次在 run 内部完成的步骤。它还表达不了在 run **外面**完成的步骤——明天才被填的表单、一个 webhook、一次审批——因为它的宿主是当场作答（阻塞），还没有挂起点。ADR-0011 §3 故意把它做成原语：它是一次能挂几天 pending 的 run 的唯一来源。

所以这份记录不声称图能写成时迁移就完成了。`request` 要挪过来需要两件事：score 长出带 journal token 的 `Answer::Pending`（已设计，ADR-0001 §7），以及 realm 学会持有一个挂起的 run 并在稍后作答。两件都到位之前，这类 run 留在老路，而两条路在共享的原语上不许分叉。

### 5. 迁移顺序

1. effector 的 `score` 载体（ADR-0007）与 aura 由 `needs` 驱动的桥（ADR-0055）落地；一段手写的程序作为代码行对着真实 mount 跑起来。
2. gravity 对只含 `call` 的轮次在开关后面发出 score 文本，与既有 plan 并行，两者都跑。两份文档描述同一次轮次；检查点是 journal 的发火与折叠的步骤在顺序和值上一致。
3. `send` 加入。`request` 等 §4。
4. `schematic` 离开 `Cargo.toml`；`plan` / `ready` / `advance` 离开 `tools.rs`；还带着 `plan_hash` 的地方一并消失。

## 后果

- **这一族里只有一个图运行时，不是两个。** 校验、重放、分叉、journal 都是 score 的；gravity 不再维护一段不是它写的折叠。
- **run 文档可移植。** 一次轮次的 journal 能被 score 自己的工具读，这才让审计这件事是真的而不是口号。
- **一份组合变成模型写的一段文本。** ADR-0011 把步骤放在技能节点里；它们变成一段程序，于是评审者读的是程序而不是表格。这个交换是有意的：语汇固定的程序仍然可检查，而且更接近模型擅长的事。
- **迁移期间存在两份文档。** 第 2 步的比较是它结束的方式，不是永久状态。
- **`request` 在新文档里还没有家。** 这是本记录唯一没有搬走的原语，写在这里，免得有人把迁移读成已完成。

## 测试

```
cargo test -p gravity-core                 # 组合 → 程序
cargo test -p gravity-booth --test turns   # 只含 call 的一轮走载体跑通
```

第 2 步的比较才是真测试：fixtures 里每一次录下来的轮次，journal 的发火与折叠的步骤必须在顺序和值上一致。

## 相关记录

- ADR-0011 —— 组合是一张图（形状；这份记录只改了文档的归属）。
- ADR-0005 —— 技能的 body 是代码（已被 0011 取代；叶子仍然是代码，而现在组合是一段程序，它的叶子是宿主回答的步骤）。
- ADR-0001 / ADR-0002 —— mounts 与 ToolRunner 面：名字在哪里变成执行器。
- score `docs/adr/0001-a-name-is-a-method.md`、effector `docs/adr/0007-a-carrier-gets-a-table.md`、aura `docs/adr/0055-the-table-is-the-hosts.md` —— 另外三半。

## 勘误（2026-12-02）—— 接缝是一叠方法表

score 的出口不是一张宿主函数表，而是 `Methods::invoke(name, ports)`：run 把名字交给一叠 `MethodTable` 层，第一个声称拥有该名字的层作答——`std` 只是最底一层，而索引为 `*` 的那一层回答前面都没答的。上面所有裁决的实质不变：载体仍然查一个名字、相信那个答案。两条后果值得写下来。

- 载体拿到的是**整叠**，不是一张表。它是怎么叠起来的——哪个环境装了哪些层、黑名单去掉了什么——是宿主的事；节点既不组装也不检查。
- 任何地方都不再有"存在与否"这个问题。score 的解析接受任何名字，校验一个都不查，没有层声称的名字在发火时以表的话失败（"no method `x` in this table"），由 run 的驱动层补上节点与行号。
