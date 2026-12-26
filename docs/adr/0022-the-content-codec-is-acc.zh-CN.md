# 0022 —— 内容编码是 acc

> **语言：** [English](0022-the-content-codec-is-acc.md)（主） · [中文](0022-the-content-codec-is-acc.zh-CN.md)

**状态：** 已接受（2026-12-26），已落地 —— `crates/booth/src/wire.rs`（`Codec { Json, Acc }`、`DECLARED = Acc`）、`crates/booth/src/bin/turn.rs`（`carried`）、`crates/booth/src/lib.rs`（`register` 的 encoding）、booth 测试。取代 ADR-0013 中命名的 CBOR 编码；轴本身（传输轴，不是内容）不变。
**日期：** 2026-12-26

## 背景

ADR-0013 把编码定为传输轴，带两种编码：JSON 与 CBOR（ciborium），内容信封是 `{"$cbor": "<base64>"}`，guest 边界用 `induction_guest::cbor_payload`。

整栈迁到了 acc：induction v0.3.0 的链路编码是 acc（induction ADR-0004，`Encoding { Json, Acc }`，ciborium 退役），effector 的 carrier 在 v0.5.0 跟进（effector ADR-0012），aura 重导出同一个枚举并接受 acc 的 `boothset` 附件（aura ADR-0064）。gravity 是内容路径上最后一个 ciborium 使用者。

## 决定

1. **`wire::Codec { Json, Acc }`**，拼写 `acc`；`cbor` 是二进制编码的退役拼写，解析为 `Acc`、永不写出。`DECLARED = Codec::Acc`：turn booth 注册时声明 acc，`register` 把它映射到 `aura_booth::Encoding::Acc`。
2. **`Codec::encode` 用 `induction_protocol::encode_acc_value`**——JSON 形状内容的一个无帧头 acc variant 值（非负整数 `Uint`、负数 `Int`、实数 `Float`、`$acc` 映射变字节格）。`carried` 用 `induction_guest::acc_payload` 给编码后的内容加包装，给 `Value` 型场馆接缝的形态与之前包装 CBOR 完全一样：`{"$acc": "<base64>"}`。
3. **ciborium 离开 gravity。** 从 workspace 与 `gravity-booth` 移除；`induction-protocol` 进入 `gravity-booth` 的依赖。测试经 `induction_protocol::decode_acc_value` 解码（字节格经 `FrameBytes::embed` 回到 `$acc` 映射）。
4. **ADR-0013 的实测表按 acc 重测**（2026-12-26）：带字节格的裸 acc 5 256 B、紧凑 JSON 6 178 B、`$acc` 接缝形态 7 003 B——二进制在管道上省 ~15%，而 base64 接缝目前比纯 JSON 贵 ~13%。

## 后果

- gravity 与整栈只有一种二进制值格式（acc）；gravity 里再无 ciborium。
- prism 的 `ui::decode_content` 同批迁到同一个 `$acc` 标记（读 `induction_protocol::payload_bytes` + `decode_acc_value`）。
- 仍发 `$cbor` 的旧 peer 在 prism 的漏斗处不再能解码；turn 的两端一起部署。
