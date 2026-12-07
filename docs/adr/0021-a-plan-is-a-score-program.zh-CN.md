# 0021 — skill 的计划是一段 score 程序，它的一次运行是一份 score 日志

> **语言：** [English](0021-a-plan-is-a-score-program.md)（主）· [中文](0021-a-plan-is-a-score-program.zh-CN.md)

**状态：** 已接受并落地（2026-12-07）：`schematic` 已离开 `Cargo.toml`，`tools.rs` 经 `crates/booth/src/plan.rs` 折叠，一次运行的文档是它的来源、它的 journal 和它已经画过的行。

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

## 落地（2026-12-07）

按下面的顺序落地，每一步都建在绿的树上：

1. `crates/booth/src/plan.rs` —— 宿主循环：`claim`、每相一次 `Host` 调用（一相的调用作为**一个**批次，ADR-0019 §2）、`submit_values`，journal 进出。`start` 与 `resume` 是它的两道门，而 `resume` 按**节点**收答案 —— token 是引擎的，booth 从 journal 的 park 里解出来，这正是「一个没见过起点的页面也能作答」成为寻常情形的原因。
2. `tools.rs` —— `PlanHost` 用门上的 job 回答 `call`、用 subject 对应的门回答 `send`、用挂起回答 `request`、用运行的结果回答 `end`；`drive`/`ready`/`advance`/`plan_hash` 都不在了。一次运行的文档是 `{origin, journal(base64), rows}`：journal 是状态，`rows` 是页面 `clear` 需要的那份书签（这次运行画过行的步骤 —— journal 里有同一段历史，但只经引擎可读）。
3. `turn.rs` —— 表单的地址是 `{run}/{step}`，答案以 `{run_id, step, output}` 出行；pass 与 attempt 从线上、从 trace、从帧 id 里全部消失。
4. `schematic` 离开 `Cargo.toml`。
5. 另有两条 score 侧的规则必须同批落地，而它们是语言早就说过的那句话：**语言不拥有的操作，端口从文本里来** —— 实参命名的端口，加上**边**命名的端口（`a -> b<n|>`）。在这之前，reader 拒绝那条边、run 从不把这个端口算进去、validator 报「没有这个输入端口」；现在三处与 `Methods` 自己的规则一致：语言不问存在。

有两处行为随折叠变了，两处都是程序的收益：

- **没有人投递的 `send` 是一个失败的值，不是一个卡住的步骤。** 旧折叠让该步骤永远 ready，等于让一条谁也送不到的消息隐身；程序读到 `{failed, reason}`，由它自己的边决定怎么办（ADR-0003 §3）。
- **一个步骤只发火一次。** 没有 pass、没有 attempt，所以一行、一个答案、一次重投都以 `{run}/{step}` 为地址；同一个答案第二次到达不是第二次完成。

## 相关记录

- ADR-0019 —— 一轮是一个 job；§4 的挂起运行与 §6 的「图留在 booth 里」就是这份记录要落地的东西。
- score ADR-0012（一次运行是一相一相的实例）、ADR-0016（`Answer::Pending`、`awaiting` 键、续跑不设 cursor）。
- effector ADR-0007 —— 载体把一次运行以 journal 交出去、带答案收回来。
- k10r ADR-0018 —— 运行行与它的计数；`doc` 在那边是不透明的，这正是这次替换只动 gravity 的原因。