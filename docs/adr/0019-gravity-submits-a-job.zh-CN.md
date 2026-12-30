# 0019 — gravity 提交一个 job；图是一个摊位

> **语言：** [English](0019-gravity-submits-a-job.md)（主） · [中文](0019-gravity-submits-a-job.zh-CN.md)

**状态：** 已采纳（2026-12-02；分步落地，见 §6）。就"文档与它的运行时归谁"修正 ADR-0011（组合即一张图）。依赖 effector ADR-0005（job 信封）、effector ADR-0007 与 aura ADR-0055（`score` 载体以及它跑在上面的表）、score ADR-0001。
**日期：** 2026-12-02

## 背景

ADR-0011 裁定技能的组合是一张图 —— 步骤、控制边、数据边、一份 run 文档 —— 语法归谁它没说。`schematic` 成了那个语法，gravity 成了它的运行时：`schematic::ready` / `advance`、`Kind::{Call, Send, Request, End}`、`Plan` 与 `Run`，由 gravity 自己的 `plan` / `ready` / `advance` 工具驱动（`crates/booth/src/tools.rs`）。

此后有三件事变了。

**信封携带的是调用，不是图**（effector `0a77ce3`）。`JobSource::Plan` 是被撤回的，不是推迟的：job 是一串有序的 `ToolCall`，顺序即依赖，信封刻意没有边表 —— *"想要图的人去调用一个跑图的摊位。"* 第二个理由是寿命不匹配：run 是长命的（有 journal、可续跑），而 job 的 realm 是一次性的、随 job 死。

**摊位现在能跑图了。** score 有了它缺的出口（语言不实现的步骤由一张方法表回答），effector 有了载体（ADR-0007），aura 拥有交进载体的那张表（ADR-0055）。

**aura 有了一道 job 的门。** `Dispatch::run` 造一个临时 realm，注册 job 的声明，按序跑 ops，销毁 realm，返回一个 `JobOutcome` —— 它说出那个 realm 是谁、以及它已经不在了（`crates/realm/src/dispatch.rs`）。

## 裁决

**裁决 —— gravity 不跑图。它组装一个 `Job`，交给 realm 的 dispatch 门（`ctx.submit`）；realm 在临时 realm 里跑它并返回结果。`schematic` 与 gravity 的 `plan` / `ready` / `advance` 退场。ADR-0011 的形状不变；挪走的是运行时 —— 挪出摊位。**

### 1. 一次轮次就是一个 job

一次技能调用被组装成一个 `Job`：幂等 `id`、提交方摊位（**由门填，不由调用者填**）、`scope`、允许触碰的 `resources`、可选的 `placement`，以及 `ops` —— 步骤，按序。

- **顺序即依赖。** 没有边表要维护，所以那个"哪一步可以跑"的 fold 无事可算：清单本身就是答案。
- **需要图的步骤去调用图。** 组合是一张图的技能，提交**一个** op —— 目标是 `score` 摊位，代码行就是那段程序 —— 而不是把 job 塑成图的样子。图自己的边留在图里，job 保持是一张清单。
- **placement、scope、resources 顺带就有了。** 它们是信封字段；gravity 不再在计划里发明一套说法。

### 2. `ctx.submit`（aura ADR-0065 §5 从 `ctx.dispatch` 改名），承载它的那个键

桥上多一个键：`dispatch`。参数是一个 JSON 形状的 `Job`，回答是 `JobOutcome`（`job`、`booth`、`realm`、`placement`、`nodes`、`ops`、`destroyed`）。三条规则，全归门所有：

- **门替调用者填 `booth`**，取自调用者自己的实例。摊位不能把别人的状态说成自己结果的去处。
- **门在 realm 存在之前预检整个 job**：声明、op 目标、`needs`。job 的缺陷因此不花代价，也留不下半个 run。这就是 gravity 不再需要 `check_tools` 开关的原因 —— 门的预检是无条件的，而且更强（它检查的是 job，不只是文本里的名字）。
- **job 的 realm 没有门。** 在 job 内部再 dispatch 会被拒：临时 realm 不能再造一个，这条拒绝正是嵌套不会失控的原因。

### 3. 从 gravity 离开的东西

| 今天 | 之后 |
| --- | --- |
| `schematic::Plan` / `Run`、`ready`、`advance` | 消失；job 的 op 清单与门的结果 |
| `plan` / `ready` / `advance` 三个工具 | 消失；每轮一次 `dispatch` |
| gravity 持久化的 `run` 文档 | job 的 `JobOutcome`，以及图跑过时那张图自己的 journal |
| `Kind::Request` 在 `Run` 里挂着 | 暂时不变 —— 见 §4 |

### 4. 缺口，明说

job 是一次性的。`request` —— 一个可能几天后才回来的声明式请求 —— 在 job 里表达不出来，score 也还表达不出来，直到它的挂起点落地（`Answer::Pending`，score ADR-0001 §5），并且有一个能持住挂起 run 的 realm。

所以本记录不搬 `request`。那些轮次继续走老路，两条路在共享的原语上不能分叉。等 `request` 搬的时候，它搬成"活得比 job 更久的 run"，而不是"会等的 job"。

### 5. 迁移顺序

1. aura 在桥上加上 `dispatch`（ADR-0056），并加一个测试：Rust 摊位与脚本摊位都能到达它。
2. gravity 在开关后面为"只有调用"的轮次组装 job，与现有计划并行，两个都跑。比较就是测试：结果的 ops 与 fold 的步骤在顺序和值上一致。
3. `send` **不是**一个 op：gravity 自己就是摊位，发消息是它以自己的身份做的动作（`ctx` 上的 emit），不进 job。job 里的 op 仍然只有工具调用。
4. `schematic` 离开 `Cargo.toml`；`plan` / `ready` / `advance` 离开 `tools.rs`；`plan_hash` 从还带着它的地方消失。

### 6. 目前已落地

- **第 2 步的单 op 情形**（2026-12-03）：`crates/booth/src/job.rs` 负责组装信封——ops 按序、`executor` = `mount/<session>`、`entry` = `execute`、操作脚本作为**参数**（`args.code`，ADR-0002）、`code` 引用留空，因为本体的代码是数据而不是地址（ADR-0027 是远端的规矩）。`run_one` 是那道缝：每次调用——`run` 和计划的 step 一样——都以单 op job 的形式走门，工具的答案就是这个 op 的值。
- **直连路径已删除**（2026-12-07）：`Doors::mount` 不再存在，`World` 不再带 flag，`GRAVITY_DISPATCH` 不再是任何东西的名字。那道迁移用的桥是 2026-12-03 的 flag，只为一条理由保留——两条路径必须先在真实部署上被看到一致，旧的那条才能走——而它们一致过，在 venue smoke 上（比较记录见 `gravity 33ff60a`）。两条路径就是两套行为，走得少的那条就是会坏的那条：比较中出的故障正是如此，一个 op 从 job 的 realm 到达节点后再也没有应答，而同一行的直连调用一秒就答。一轮就绪的调用仍然作为一个 job、每个调用一个 op 出行（§6）；门若拒绝整轮，现在记作每个 op 的失败，而不是整轮失败——运行的日志是失败唯一不能丢的东西。
- **接缝时发现 job 做不到的事**：一个 op 只用它自己的静态 `args` 被调用，op N 的值不会流进 op N+1（`crates/realm/src/dispatch.rs` —— 每步都是 `call(target, entry, op.call.args)`）。Job 按设计没有数据边，所以"带数据流的计划变成同一 job 里的 N 个 op"是**假的**：输入在组装时已知的步骤可以，后一步要读前一步输出的计划不行。那种轮次必须让图留在摊位里——score 载体——这是 §1 的裁决，不是可以糊过去的缺陷。
- **第 3 步的裁决**（2026-12-04）：`send` 不成为 op。gravity 是一个摊位，桥上有 `submit`，因此"装 job、提交 job"和"发一条消息"都是它自己的动作：前者走 `ctx.submit`，后者走 `ctx` 的 emit。信封不需要新增"非工具调用"的 op 类型，`schematic::Kind::Send` 随之失去存在的理由——把身份交给一个约定名的内置摊位会答错"谁在发"。
- **第 2 步的多 op 情形**（2026-12-04）：`drive` 在跑任何东西之前先把这一轮所有就绪的调用收齐，把整轮作为一个 job 送出去——每个调用一个 op，按计划里的顺序。这恰好合法，因为 §6 那条限制说的是 op 之间的数据：一轮组装的时候 fold 已经把每个激活的输入解析好了，所以一轮没有数据边要携带，下一轮再由上一轮答出的值组装。trace 不变——相同的条目、相同的失败——因为 `dispatch_round` 按 op 逐个报告，而 `run_one` 是按调用逐个报告。
- **第 1 步，两条传输都已闭合**（2026-12-04）：这个键一开始就能到 induction 的摊位体（`Arm::Dispatch`），但 effector 自己的 host-op 表里没有它——所以体跑在常驻 steel/python 或拨进来的节点上的摊位，根本不能 dispatch。`HostOp::Dispatch` 补上了这一面（`effector a527926`），信封作为**数据**搬运，提交者 `booth` 在门看到它之前就由被路由到的实例覆写（`aura b993bbb`）。门按设计阻塞，所以 resolver 让它在阻塞线程上跑。由 `aura/crates/engine/tests/remote_effector.rs::a_remote_booth_dispatches_a_job_through_the_door` 锁住。gravity 自己走的是 induction 那条，所以 gravity 里什么都没改。
- **第 4 步，折叠**（2026-12-07，ADR-0021）：`schematic` 离开了 `Cargo.toml`，`plan` / `ready` / `advance` / `plan_hash` 离开了 `tools.rs`。折叠现在是一个 score 程序，宿主是 `crates/booth/src/plan.rs`；`send` 是宿主的操作而不是图里的一种 kind，就地作答（booth 自己 `ctx` 上的 emit），正与第 3 步的裁决一致。§6 的那条限制只改变了折叠里一**相**的形状：引擎交出一相，这一相的调用成为一个 job、每个调用一个 op，下一相由那个 job 答出的值组装——门从不替 op 之间携带数据。

## 已落地 —— 等待，直到答案（2026-12-04）

`request` 当初被按住，是因为两半都不存在。现在都存在了，而且下面的形状就是本记录「一个比 job 活得久的 run」在实践里长成的样子：

- **score** 记下一条带它自己铸的 token 的 `Park` 并停下（`Answer::Pending`，score ADR-0016）。
- **载体**留不住这个 run —— 它两次调用之间不保留任何东西 —— 所以把整次 run 作为日志交出去、带着答案收回来（effector ADR-0007）：

      {"parked": {"tokens": [1], "journal": "<base64>"}}
      {"resume": {"journal": "<base64>", "answers": {"1": 42}}}

- **场地**照旧销毁这个 job 的 realm，把日志作为 `JobOutcome::parked` 报出来（aura ADR-0051）：run 没有任何东西留下，也没有 realm 为了等待而活着。
- **本摊位**在调用停下的地方停下 turn。留下的那一行带着挂起的值、`tool_call_id`、以及那一轮 `tool_calls` 的原样 —— 一个 turn 的行就是它的状态（ADR-0024），所以那一行就是全部续跑状态。turn 的返回值点名这次等待（`{tool_call_id, parked}`），日志保持 OPEN：等人的 turn 不是跑完的 turn。
- **回程**就是同一步带上那个 run：`run_one` 看见 `resume` 就派 `job::resume_step`（同一挂载点、同一语言、同一脚本 —— 程序是续跑的输入，因为它没有任何东西活下来）。

- **续跑这一轮在存储侧不写新东西。** 一轮的 id 只在它的第一行上发一次（k10r ADR-0024 §2），所以一个被等待的轮次是**续开**，不是重开：`TurnLog::reopen` 拿等待那一行带的 id，用 `verify` 本来就在用的读把这一轮的行读回来，之后它写的收尾会把这些行留住 —— 包括承载等待的那一行，因为那一行**就是**续跑状态（k10r ADR-0024 §9，与这份改动一起加上）。由这个二进制里的 `turnlog_tests` 对着真 mem-server 钉住。

- **答案续的是同一个 turn**（2026-12-06）。带 `resume: {turn, journal, answers}` 的载荷既不是新 turn 也不是新消息：`turn()` 把等待那一行读回来（`resume_of`），带着 journal 与答案把挂起那次调用再派一次，把那次调用的答案作为这一轮唯一的 `tool` 结果记下，并把这一轮的 `assistant` 消息原样带上重进循环。日志是**续开**的，所以不发新 id、不发回执：页面已经拿着这个 turn 的 id、也已经画过它的问题。压缩分支跳过 —— 侧分支总结的是「在人的**新**消息之前结束」的一段跨度，而续跑的 turn 没有新消息。

- **这一步的回程在门的接缝上有见证**：`crates/booth/tests/park_resume.rs` 跑一次 `run`，门答出载体那个挂起值，再用带 `resume` 的同一调用跑第二次 —— 穿过 gravity 的两道门（直接调挂载、以及 job 信封）。它钉住的是 gravity 自己这一半：挂起值原样透传、第二次调用落到**同一个**挂载、**同一份**脚本、journal 在参数里、答案作为那次调用的值回来。

页面那一半已经有见证：`scripts/smoke-venue.sh` 的第三轮在一个真实的 `request` 上停下一个 run，把 venue 画出来的 bundle 当消息收到，在 bundle 带着的地址上作答，run 于是跑完。另一半——**在节点上**挂起并被跑两趟的 score 一步——查下来并不存在：节点的 `ctx.submit` 按名字被拒（job 的 realm 是临时的，只有引擎按名字打开的 realm 才有门），其余线上算子都不会等，所以节点上的 run 从不挂起（effector ADR-0008，正因如此被否决）。等待属于 booth：那是 `request` 一步。这些都不改的是存储侧：`scripts/smoke-venue.sh` 的第三轮在一个真实的 `request` 上停下一个 run，把 venue 画出来的 bundle 当消息收到，在 bundle 带着的地址上作答，run 于是跑完。这见证改不了的是存储侧：`turnlog_tests` 钉住续跑状态从等待行读回、没在等待的 turn 按名字拒绝、以及同一个 turn 的行在续开的收尾之后仍然在。


## 后果

- **家里只有一个运行时。** 校验、重放、journal 归 realm 和 score；gravity 不再维护一个它没写的 fold。
- **一次轮次作为 job 就可审计。** `JobOutcome` 已经记下 realm、它能碰到哪些节点、以及 realm 已经不在了 —— 比内存里的 fold 更强的记录。
- **组合仍然是模型写的一段文本**，当它是一张图时，就是一段有固定词汇的程序，能被 score 自己的检查过一遍。变的是 gravity 不再解释它。
- **job 活不过自己。** 任何必须等世界的东西都需要挂起 run 那套；写在这里，免得有人把这条读成"现在一切都是 job"。
- **多一个依赖方向**：gravity 需要那道门，所以 aura 必须在线。这与 `ctx.invoke` 已有的方向相同。

## 测试

```
cargo test -p aura-realm --test dispatch_door   # 在这个键上，从摊位到达门
cargo test -p gravity-booth --test turns        # 只有调用的轮次组装成一个 job
```

第 2 步的比较才是真正的测试：对 fixture 里每一轮，结果的 ops 与 fold 的步骤在顺序和值上必须一致。

## 相关记录

- ADR-0011 —— 组合即一张图（形状；本记录修正其运行时归属）。
- ADR-0001 / ADR-0002 —— mount 与 ToolRunner 面：名字在哪里变成执行器。
- effector ADR-0005 —— job 信封；`0a77ce3` 撤回了 `JobSource::Plan`。
- effector ADR-0007 —— `score` 载体；aura ADR-0055 —— 那张表，ADR-0056 —— 那道门；score ADR-0001 —— 语言。