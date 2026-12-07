# 0021 — skill 的计划是一段 score 程序，它的一次运行是一份 score 日志

> **语言：** [English](0021-a-plan-is-a-score-program.md)（主）· [中文](0021-a-plan-is-a-score-program.zh-CN.md)

**状态：** 已接受（2026-12-07）。尚未落地：`schematic` 仍在 `Cargo.toml` 里、仍在折叠计划；切分顺序写在 §5。

## 背景

skill 以 `steps` 声明——一段 k10r 只存不读的文本，唯一的读者是 gravity。这段文本至今是一份 JSON 计划，由 `schematic` 折叠：步骤带种类（`call`、`send`、`request`、`end`），控制边判等或兜底，运行文档记下哪一步跑了、输出是什么，`plan_hash` 覆盖这段文本。

这个折叠是「图语言」的手工子集，而它自写下的那天起就在为「是子集」付账：

- **步骤之间没有数据。** 一步的输入是静态的，第 N 步的输出没有东西带进第 N+1 步。ADR-0019 §6 点明了这件事，并给出结论：这类 turn 需要「图留在 booth 里」——score 载体——那是关于折叠该放在哪里的裁决，不是一个待补的缺口。
- **词表是闭合的**（`Kind::Call | Send | Request | End`），于是每加一种宿主能力就是枚举改一处、编解码改一处、校验改一处：一个词，三处编辑。
- **它的运行文档是自己的格式。** k10r 原样存取、从不读它，所以这种格式唯一的读者就是刚写下它的那段代码——只有一个私有读者的格式不会积累任何东西，而它每加一个字段，都是下一个读者要去学的字段。

## 裁决

**skill 的 `steps` 文本是一段 score 程序，它的一次运行是一份 score 日志。`schematic` 离开 `Cargo.toml`。**

score 不是「碰巧长得像这个折叠」的库，它就是那个折叠在逼近的东西。它有语言（节点、带类型的端口、传递值的边、守卫、容器）、有运行（`exec::Instance`）、有日志（`journal`，指纹在头部）、有等待（`Answer::Pending` 配引擎铸的 token、`Instance::answer`）。它的宿主接缝是方法表栈，它的宿主驱动接缝是 `claim` / `submit_values`——把一相的步骤交出去、把答案收回来，这正是 gravity 需要的那一对，因为 gravity 的门不是 `Send + Sync`，必须在这一轮自己的线程上被调用。

映射，一行一件原先有两份的东西：

| 今天（schematic） | 换成 score 之后 |
|---|---|
| 步骤的种类 `Call { code }` | 一个 op 为 `call` 的节点，码行是字面量实参（`n = call(code: 7)`） |
| 步骤的 inputs | 边——值会流动，端口说明它承载什么 |
| `Send { subject, payload }` | 一个 op 为 `send` 的节点 |
| `Request { form }` | 一个 op 为 `request` 的节点，以 `Answer::Pending` 作答、挂起、按 token 续 |
| `End` | 程序的最后一个节点；没有东西可发火时运行结束 |
| 控制边与兜底 | `Guard` 臂：`-[cond]->` 与 `-[*]->` |
| `run_to_json` / `run_from_json` | journal（`journal::write_with` / `read`）——二进制、带指纹 |
| `plan_hash` | journal 头部已有的图指纹 |
| `schematic::ready` | `Instance::claim` |
| `schematic::advance` | `Instance::submit_values` |
| `Kind::Request` 的 form | `request` 方法的答案：`Answer::Pending { key }`，表单走这个 op 的端口 |

在代码移动之前，有三条后果要先讲清：

1. **计划文本换形状，这正是目的。** 存着的 `[...]` 数组按名拒绝，并给出一句点明迁移的话（score 自己的 `plan_from_declaration` 已经这样处理数组形态）；把 skill 重新声明成一段程序，是唯一能修好它的动作。我们不写读旧 JSON 的转换器：转换器会把闭合词表带进一个新解析器，而那个词表正是要删掉的东西。
2. **k10r 不变。** 它把 `steps` 与一次运行的 `doc` 都当不透明文本存取、两边都不读；运行变成同一列里的 journal。语料库里没有任何东西知道折叠被换过。
3. **`request` 不再需要单独一套机制。** 挂起是 score 的（ADR-0016）：步骤发火，方法答 `Pending { key }`，日志记下它停在哪里，`Instance::answer(token, value)` 交付答案。ADR-0019 §4 的「一个活过一次 job 的运行」是同一件事在 job 那一侧的说法。

## 不做

- **不做第二个折叠。** 不留「保留 schematic 的模型、底下叫 score」的适配层：那样闭合词表与运行文档都留着，两份代价都付。
- **不认旧的 JSON 计划。** 不为 `[{code_id, ...}]` 或 `steps` + 控制边那种 JSON 写兼容解析。拒绝里点明迁移。
- **不给 `call`/`send`/`request` 定算子表条目。** 它们是宿主层，不是语言算子：语言不知道码行是什么，而 `needs` 本来就会报出一段程序向宿主问什么。
- **不把 booth 的 ctx 变成 `Send`。** 驱动自己作答（`claim` + `submit_values`），而不是把门塞进一层 `Methods` 里，因为门是这一轮的、在这一轮的线程上。

## 落地（未开始）

尚未落地。切分顺序如下，让每一步都建在绿的基础上：

1. gravity 依赖 `score-core` + `score-lang`；`schematic` 再留一个提交（其余不动）。
2. `crates/booth/src/plan.rs`：宿主循环——`Instance::claim`，每个 op 一支（`call` → 门上的单 op job，`send` → emit，`request` → `Pending`），`submit_values`，journal 进出。测试：一段两步程序，第二步读第一步的输出（schematic 做不到的那件事），以及一次挂起/续跑。
3. `tools.rs` 的 `start` / `advance` 改指它；运行文档变成 journal；`plan_hash` 读图指纹。
4. `schematic` 离开 `Cargo.toml`；钉住折叠 JSON 形态的测试随它一起走。
5. venue smoke 跑一个声明为程序的 skill，页面那半把挂起的一次运行交回来（ADR-0019 §4）。

## 相关记录

- ADR-0019 —— 一轮是一个 job；§4 的挂起运行与 §6 的「图留在 booth 里」就是这份记录要落地的东西。
- score ADR-0012（一次运行是一相一相的实例）、ADR-0016（`Answer::Pending`、`awaiting` 键、续跑不设 cursor）。
- effector ADR-0007 —— 载体把一次运行以 journal 交出去、带答案收回来。
- k10r ADR-0018 —— 运行行与它的计数；`doc` 在那边是不透明的，这正是这次替换只动 gravity 的原因。