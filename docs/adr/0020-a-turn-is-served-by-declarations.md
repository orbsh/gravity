# 0020 — A turn is served by declarations, not by a listener

> **Languages:** [English](0020-a-turn-is-served-by-declarations.md) (primary) · [中文](0020-a-turn-is-served-by-declarations.zh-CN.md)

**Status:** Accepted (2026-12-04). Case recorded for aura ADR-0057 (the mechanism) and prism ADR-0023 (the other subscriber in this family).

## Context

gravity answers a person: a message arrives, a round of tools runs, frames go back to the page. The arrival and the answer are two halves of one subscription, and both are ordinary booth declarations — gravity is a script booth (`induction` spawn, an envelope on the wire) registered like any other type in the realm.

This record states the case, because aura ADR-0057 argues from it that a bare callback is not the cheaper shape it looks like.

## The subscriptions

Four entries, one booth, one chain:

```rust
engine.register(
    aura_booth::BoothType::script("gravity_turn", "induction", turn_spec())
        .encoded(declared)
        .on_as("ui:turn.submit", "device", "turn")   // a person's message: entry `turn`
        .gated()                                      // an anonymous page has no turn to run
        .unbounded()                                  // rounds overlap in one process
        .on_as("ui:gravity-model.save", "device", "save")
        .gated()
        .on_as("ui:run.answer", "device", "answer")
        .gated()
        .on_as("ui:gravity-model", "device", "screen")
        .gated()
        .on_as("ui:connect", "device", "shell")
).await?;
```

Each line carries the four facts a subscription is made of, and gravity needed all four on the first day:

- **What** — the event names are gravity's own vocabulary (`ui:turn.submit`, `ui:gravity-model.save`, `ui:run.answer`, `ui:gravity-model`, `ui:connect`), declared here rather than special-cased in the host. The venue never learns the word.
- **Which instance** — the key is the asking `device` (prism ADR-0018: the transport knows devices and users; a channel is an application's business). One device, one turn at a time — and the instance key is also what the outcome, the dead-event ring and the operator's view are named by.
- **Which handler** — `turn`, `save`, `answer`, `screen`, `shell`: different entries in the same body, not different booths.
- **Whether identity is required** — every one of them but the shell's is gated: an anonymous sender has no run to advance and no model to save.

`unbounded` is the concurrency answer, and it is not a default: a turn runs as long as the model takes, and a device's next message is served while it does. The turn holds no state outside a call's own stack and its own streams, and induction pairs every reply with its request id, so overlap is safe.

## The emission side

The other half is `ctx.emit`, and the shape of one message matters here:

- `ui:turn` carries drawing frames — the `send` steps a plan took against the page (`{"subject": "ui", "payload": {"clear": "ask"}}` becomes a `remove` of the row at that step's address).
- `ui:turn.delta` and `ui:turn.end` carry the streamed answer; `ui:turn.opened` opens the turn's row.
- The envelope names the recipient event in `name` and the address in `device` / `user`, because a Rust body is not told which event it is answering.

Every emit starts with `ui:` — the marker that lets the venue tell a page's vocabulary from an internal event. It is still routed by the realm; nothing is intercepted on the way.

## What a bare callback would have cost here

- **No instance key** — the "one turn per device, and its answer lands in that turn's state" rule is the key field, spelled once.
- **No gate** — anonymity would have to be checked inside every handler, or in a second table keyed by event name.
- **No entry split** — five entry points on one body would become five closures with no shared declaration, and the venue could not list what a turn answers.
- **No idle budget or concurrency policy** — a turn that never returns would have nothing to time it out.

## Consequences

- **The venue can enumerate gravity.** What it answers, under which key, behind which gate, is one registration; an operator reads it there.
- **A turn is a booth, so it can also be dispatched into.** The same type runs under `ctx.dispatch` when another booth hands it a job (ADR-0019); nothing about the subscription changes.
- **The page's vocabulary stays the page's.** `ui:` names are declared here and nowhere else; the engine has no rule about them, which is what lets prism's renderer take the whole prefix without knowing any of these names.

## Tests

```
cargo test -p gravity-booth            # the registration chain, gated entries
cargo test -p gravity-booth --test turn_booth   # a turn's emits
```

## Related records

- aura ADR-0057 — why receiving is a booth declaration and never a bare callback.
- prism ADR-0023 — the renderer: the other case, and the prefix route.
- prism ADR-0018 — devices and users, and the key this booth is addressed by.
- ADR-0011 — composition is a graph; ADR-0019 — a turn's work is a job.