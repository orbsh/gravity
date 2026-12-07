# 0021 — A skill's plan is a score program, and its run is a score journal

> **Languages:** [English](0021-a-plan-is-a-score-program.md) (primary) · [中文](0021-a-plan-is-a-score-program.zh-CN.md)

**Status:** Accepted (2026-12-07). Not landed yet: `schematic` is still in `Cargo.toml` and still folds the plan; the cut is named in §5.

## Context

A skill is declared as `steps` — a text blob k10r stores and never reads — and gravity is the only reader. Until now that text was a JSON plan folded by `schematic`: steps with kinds (`call`, `send`, `request`, `end`), control edges that test equality or fall back, a run document that records which step ran with which output, and a `plan_hash` over the text.

That fold is a hand-cut subset of what a graph language is, and it has been paying the price of being a subset since the day it was written:

- **Data between steps does not exist.** A step's inputs are static; nothing carries step N's output into step N+1. ADR-0019 §6 names this and concludes that such turns "need the graph to stay inside a booth" — the score carrier — which is a ruling about where the fold belongs, not a gap to patch.
- **The vocabulary is closed** (`Kind::Call | Send | Request | End`), so every new host capability is an enum change plus a codec change plus a validator change: three edits for one word.
- **Its run document is its own format.** k10r stores it opaquely, which means the only consumer of the format is the code that just wrote it — a format with one private reader accretes nothing, and every field it gains is a field the next reader has to learn.

## Decision

**The skill's `steps` text is a score program, and a run of it is a score journal.** `schematic` leaves `Cargo.toml`.

Score is not a library that happens to resemble the fold; it is the thing the fold approximates. It has the language (nodes, typed ports, edges that carry values, guards, containers), the run (`exec::Instance`), the log (`journal`, with the fingerprint in its header), and the wait (`Answer::Pending` with an engine-minted token, `Instance::answer`). Its host seam is a stack of method tables; its host-driving seam is `claim` / `submit_values`, which hands a phase's steps out and takes answers back — the pair gravity needs, because gravity's door is not `Send + Sync` and must be called on the turn's own thread.

The mapping, one line per thing that had two of them:

| today (schematic) | with score |
|---|---|
| a step's kind, `Call { code }` | a node whose op is `call`, the code row as a literal argument (`n = call(code: 7)`) |
| a step's inputs | edges — the value flows, and the port says what it carries |
| `Send { subject, payload }` | a node whose op is `send` |
| `Request { form }` | a node whose op is `request`, answered with `Answer::Pending`, parked, resumed by token |
| `End` | the program's last node; a run ends when nothing fires |
| control edges, fallback | `Guard` arms: `-[cond]->` and `-[*]->` |
| `run_to_json` / `run_from_json` | the journal (`journal::write_with` / `read`) — binary, fingerprinted |
| `plan_hash` | the graph fingerprint already in the journal header |
| `schematic::ready` | `Instance::claim` |
| `schematic::advance` | `Instance::submit_values` |
| `Kind::Request`'s form | the `request` method's answer: `Answer::Pending { key }`, and the form rides the op's ports |

Three consequences worth stating before the code moves:

1. **The plan text changes shape, and that is the point.** A stored `[...]` array is refused by name, with a sentence that names the migration (score's own `plan_from_declaration` already does this for the array form); re-declaring the skill as a program is the only act that fixes it. We do not read the old JSON with a converter: a converter would carry the closed vocabulary forward under a new parser, which is the thing being deleted.
2. **k10r does not change.** It stores `steps` and a run's `doc` as opaque text and reads neither; the run becomes a journal in the same column. Nothing in the corpus knows a fold was swapped.
3. **A `request` no longer needs a separate mechanism.** The park is score's (ADR-0016): the step fires, the method answers `Pending { key }`, the journal records where it stopped, and `Instance::answer(token, value)` delivers it. ADR-0019 §4's "a run that outlives its job" is the same fact from the job's side.

## 不做

- **不做第二个 fold.** No adapter that keeps schematic's model and calls score underneath: that keeps the closed vocabulary and the run document, and pays both prices.
- **不认旧的 JSON 计划.** No compatibility parse of `[{code_id, ...}]` or of the `steps` + control-edge JSON. The refusal names the migration.
- **不给 `call`/`send`/`request` 定一个算子表条目.** They are a host layer, not language operators: the language does not know what a code row is, and `needs` already reports what a program asks of its host.
- **不把 booth 的 ctx 变成 `Send`.** The drive answers steps itself (`claim` + `submit_values`) instead of putting the door behind a `Methods` layer, because the door is the turn's, on the turn's thread.

## 落地（未开始）

Not landed. The order the cut happens in, so that each step builds on green:

1. gravity depends on `score-core` + `score-lang`; `schematic` stays for one commit (nothing else changes).
2. `crates/booth/src/plan.rs`: the host loop — `Instance::claim`, one arm per op (`call` → a one-op job at the door, `send` → the emit, `request` → `Pending`), `submit_values`, journal in and out. Tests: a two-step program where the second step reads the first's output (the thing schematic could not do), and a park/resume.
3. `start` / `advance` in `tools.rs` re-pointed at it; the run document becomes a journal; `plan_hash` reads the graph fingerprint.
4. `schematic` leaves `Cargo.toml`; the tests that pinned the fold's JSON go with it.
5. The venue smoke runs a skill declared as a program, and the page's answer half hands a parked run back (ADR-0019 §4).

## 相关记录

- ADR-0019 — a turn is a job; §4's parked run and §6's "the graph stays inside a booth" are what this record lands.
- score ADR-0012 (a run is an instance of phases), ADR-0016 (`Answer::Pending`, `awaiting keys`, resume without a cursor).
- effector ADR-0007 — the carrier hands a run out as a journal and takes it back with answers.
- k10r ADR-0018 — the run row and its counters; `doc` is opaque there, which is why this swap is gravity-local.