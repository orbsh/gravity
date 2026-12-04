# 0020 —— 一个轮次由声明服务，不由监听器服务

> **Languages:** [English](0020-a-turn-is-served-by-declarations.md)（主） · [中文](0020-a-turn-is-served-by-declarations.zh-CN.md)

**Status:** Accepted（2026-12-04）。为 aura ADR-0057（机制）与 prism ADR-0023（这个家族里的另一个订阅者）记录的案例。

## 背景

gravity 回答一个人：一条消息到达，一轮工具跑完，帧回到页面。到达与回答是同一个订阅的两半，而两者都是普通摊位声明——gravity 是一个脚本摊位（`induction` 启动、线上走信封），和 realm 里任何别的类型一样注册。

这条记录陈述这个案例，因为 aura ADR-0057 正是拿它论证：裸回调并不像看起来那样更便宜。

## 订阅

四条条目，一个摊位，一条链：

```rust
engine.register(
    aura_booth::BoothType::script("gravity_turn", "induction", turn_spec())
        .encoded(declared)
        .on_as("ui:turn.submit", "device", "turn")   // 人的一条消息：入口 `turn`
        .gated()                                      // 匿名页面没有可跑的轮次
        .unbounded()                                  // 轮次在一个进程里重叠
        .on_as("ui:gravity-model.save", "device", "save")
        .gated()
        .on_as("ui:run.answer", "device", "answer")
        .gated()
        .on_as("ui:gravity-model", "device", "screen")
        .gated()
        .on_as("ui:connect", "device", "shell")
).await?;
```

每一行都带着订阅的四个事实，而 gravity 第一天就全用上了：

- **听什么** —— 事件名是 gravity 自己的词汇（`ui:turn.submit`、`ui:gravity-model.save`、`ui:run.answer`、`ui:gravity-model`、`ui:connect`），在这里声明而不是在宿主里特判。venue 永远学不到这个词。
- **哪个实例** —— 键是发问的 `device`（prism ADR-0018：传输层认识设备与用户，频道是应用的事）。一个设备同时一个轮次——而实例键也正是结果、死信环与运维视图的名字。
- **哪个处理器** —— `turn`、`save`、`answer`、`screen`、`shell`：同一个体里的不同入口，不是不同的摊位。
- **是否要求身份** —— 除了 shell 那条，全部带门：匿名发送者没有可推进的 run，也没有可保存的模型。

`unbounded` 是并发上的回答，而且它不是默认值：一个轮次跑多久取决于模型，而同一个设备的下一条消息在它跑的时候就要被服务。轮次不持有调用栈与自身流之外的状态，induction 又给每个回复配上它的请求 id，所以重叠是安全的。

## 发的那一半

另一半是 `ctx.emit`，而一条消息的形状在这里是要紧的：

- `ui:turn` 携带绘制帧——计划对页面做的那些 `send` 步骤（`{"subject": "ui", "payload": {"clear": "ask"}}` 变成对那一步地址上那一行的 `remove`）。
- `ui:turn.delta` 与 `ui:turn.end` 携带流式的回答；`ui:turn.opened` 打开这个轮次的那一行。
- 信封在 `name` 里声明收件事件、在 `device` / `user` 里声明地址，因为 Rust 体不会被告诉它在回答哪个事件。

每个 emit 都以 `ui:` 开头——让 venue 分得清页面词汇与内部事件的标记。它仍然由 realm 路由，路上没有任何东西被拦下。

## 裸回调在这里会付出什么

- **没有实例键** —— "一个设备一个轮次，答案落进那个轮次的状态"这条规则就是那个键字段，写一次。
- **没有门** —— 匿名要么在每个处理器里各查一遍，要么放进一张按事件名索引的第二张表。
- **没有入口拆分** —— 一个体上的五个入口会变成五个互不相关的闭包，而 venue 无法列出"一个轮次回答什么"。
- **没有空闲预算与并发策略** —— 一个永不返回的轮次将没有任何东西来给它计时。

## 后果

- **venue 能枚举 gravity。** 它回答什么、在哪个键下、在哪道门后，是一次注册；运维就在那里读。
- **轮次是摊位，所以也能被 dispatch 进来。** 当另一个摊位递来一个 job 时，同一个类型在 `ctx.dispatch` 下运行（ADR-0019）；订阅那一侧没有任何改变。
- **页面的词汇留在页面这边。** `ui:` 名字只在这里声明，别处没有；引擎对它们没有规则，这正是 prism 的 renderer 能不认得这些名字却拿走整个前缀的原因。

## 测试

```
cargo test -p gravity-booth            # 注册链与带门的条目
cargo test -p gravity-booth --test turn_booth   # 一个轮次的 emit
```

## 相关记录

- aura ADR-0057 —— 为什么接收是摊位声明，永远不是裸回调。
- prism ADR-0023 —— renderer：另一个案例，以及那条前缀路由。
- prism ADR-0018 —— 设备与用户，以及这个摊位被寻址用的键。
- ADR-0011 —— 组装是图；ADR-0019 —— 一个轮次的工作是一个 job。