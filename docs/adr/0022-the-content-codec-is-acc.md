# 0022 — The content codec is acc

> **Languages:** [English](0022-the-content-codec-is-acc.md) (primary) · [中文](0022-the-content-codec-is-acc.zh-CN.md)

**Status:** Accepted (2026-12-26), landed — `crates/booth/src/wire.rs` (`Codec { Json, Acc }`, `DECLARED = Acc`), `crates/booth/src/bin/turn.rs` (`carried`), `crates/booth/src/lib.rs` (`register`'s encoding), booth tests. Supersedes the CBOR codec named in ADR-0013; the axis decision itself (transport, not content) stands.
**Date:** 2026-12-26

## Context

ADR-0013 made encoding a transport axis with two codecs: JSON and CBOR (ciborium), with a `{"$cbor": "<base64>"}` content envelope and `induction_guest::cbor_payload` at the guest boundary.

The stack moved its binary value format to acc: induction's link codec is acc in v0.3.0 (induction ADR-0004, `Encoding { Json, Acc }`, ciborium retired), effector's carrier followed in v0.5.0 (effector ADR-0012), and aura re-exports the same enum and takes an acc `boothset` attachment (aura ADR-0064). Gravity was the last ciborium user on the content path.

## Decision

1. **`wire::Codec { Json, Acc }`** with `acc` as the spelling; `cbor` is the retired binary spelling parsed as `Acc` and never written. `DECLARED = Codec::Acc`: the turn booth declares acc at registration, and `register` maps it to `aura_booth::Encoding::Acc`.
2. **`Codec::encode` uses `induction_protocol::encode_acc_value`** — one unframed acc variant value of the JSON-shaped content (non-negative ints `Uint`, negative `Int`, reals `Float`, `$acc` mappings become byte cells). `carried` wraps the encoded content in `induction_guest::acc_payload` for the `Value`-typed venue seam exactly as it wrapped CBOR before: `{"$acc": "<base64>"}`.
3. **ciborium leaves gravity.** It is removed from the workspace and `gravity-booth`; `induction-protocol` joins `gravity-booth`'s dependencies. The tests decode through `induction_protocol::decode_acc_value` (lifting a byte cell back to its `$acc` mapping).
4. **The measured table in ADR-0013 is re-taken for acc** (2026-12-26): raw acc with a byte cell 5 256 B, compact JSON 6 178 B, the `$acc` seam form 7 003 B — binary saves ~15% on the pipe, and the base64 seam currently costs ~13% over plain JSON.

## Consequences

- One binary value format (acc) in gravity and in the stack; no ciborium anywhere in gravity.
- Prism's `ui::decode_content` moves to the same `$acc` marker in the same wave (it reads `induction_protocol::payload_bytes` + `decode_acc_value`).
- A stale peer that still emits `$cbor` no longer decodes at prism's funnel; both ends of the turn deploy together.
