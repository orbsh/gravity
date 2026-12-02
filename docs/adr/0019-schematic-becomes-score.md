# 0019 — schematic retires: a composition is a score program

> **Languages:** [English](0019-schematic-becomes-score.md) (primary) · [中文](0019-schematic-becomes-score.zh-CN.md)

**Status:** Proposed (2026-12-02). Amends ADR-0011 (composition is a graph). Depends on score ADR-0001, effector ADR-0007, aura ADR-0055.
**Date:** 2026-12-02

## Context

ADR-0011 ruled that a skill's composition is a graph — steps, control edges, data edges, one run document — and that the ruling was about *shape*, not about who owns the syntax. `schematic` has been the implementation of that shape: `schematic::validate`, `schematic::ready`, `schematic::Kind::{Call, End}`, a `Plan` and a `Run`, driven by gravity's own `plan` / `ready` / `advance` tools (`crates/booth/src/tools.rs`).

Two things have changed since.

The first is mechanical: gravity carries a fold it did not write, for a document format nobody else reads, and must keep `advance` correct for the pending, forked and replayed cases ADR-0011 enumerates. That is a runtime inside a runtime.

The second is structural: score is a graph language with the properties ADR-0011 asked for — a protocol-sized vocabulary, one entry, a journal that makes a run replayable, a static pass — and it now has the exit it was missing: a step the language does not implement, answered by the host (score ADR-0001). Composed as a score program, a skill gets validation, execution and the journal from a crate whose whole job is that, running inside a booth like any other code row.

## Decision

**RULING — a skill's body is a score program executed as a code row by the `score` carrier; schematic and gravity's `plan` / `ready` / `advance` tools retire. ADR-0011's shape stands; what changes is who owns the document and its runtime.**

### 1. The mapping

ADR-0011 §3's primitives, one by one:

| 0011 | today (schematic) | after (score) |
| --- | --- | --- |
| `call` — an executor answers, the answer completes the step | `Kind::Call { code }` | a **step the language does not have**, named after the tool: `hits = search_web(query: q)`; the value is the step's value, so the answer completes it by construction |
| `send` — a message goes out one way, the step completes on delivery | `Kind::Call` with no reader | the same step; one-way-ness is the host's business, not the graph's |
| `request` — a declarative ask; the step does not complete until data comes back, possibly days later | a step held pending in `Run` | **not expressible today.** score's next step (`Answer::Pending`, score ADR-0001 §7) is exactly this, and those runs stay on the old path until it lands — see §4 |
| control edge `when` | `when` on an edge | `-[cond]->` guards, same meaning |
| back edge with `budget` | `budget` on an edge | a counter in the graph plus a guard; no engine-level budget |
| data edges | `inputs` references | ordinary edges: the dependency is the edge, not a reference to resolve |
| the run document | `schematic::Run`, persisted by gravity | score's journal (JSONL), one file per run, replayed by `resume` |

### 2. The names gravity composes against

gravity already holds the tool table: one mount per (alias × language), source is a runner, entry is `execute` (ADR-0001 / ADR-0002). aura's addressing rule is that a booth's key is its name (aura ADR-0055 §1), so a step called `search_web` reaches the mount whose key is `search_web` with no table in between. gravity therefore emits one thing: the program text.

That is the static guarantee, and it is gravity's: the graph and the addresses it can reach are both consequences of the same table, because the tool's name *is* the mount's key. A name the model invented has no mount and dies at the firing.

Whether gravity asks for a preflight is a per-turn decision:

- compositions it built itself from a table it trusts: `check_tools: false` — the composition already checked;
- a turn whose tool table came from a place gravity cannot vouch for (a skill imported from outside, an alias list handed over at runtime): `check_tools: true`, and dispatch resolves every name before a realm exists.

### 3. What gravity keeps

- The **tool registry** and mounts (ADR-0001 / ADR-0002) — where a name becomes an executor.
- The **model loop**, rendering, cancellation: none of it is about graphs.
- The **`request` path**, until score's `Pending` lands (§4).
- The **rendering of a run**: it reads the journal now (`values`, `order`, `waiting`), which is a better input than the fold's in-memory `Run`, because it is the document a replay uses.

### 4. The gap, stated plainly

score expresses every step that completes inside the run. It cannot yet express a step that completes **outside** it — a form answered tomorrow, a webhook, an approval — because its host answers on the spot (blocking) and there is no suspend point yet. ADR-0011 §3 made that a primitive on purpose: it is the only source of a run that stays pending for days.

So this record does not claim the migration is finished when the graphs are. Two things must happen for `request` to move: score grows `Answer::Pending` with a journalled token (designed, ADR-0001 §7), and the realm learns to hold a suspended run and answer it later. Until both, those runs stay on the old path, and the two paths must not diverge on the primitives they share.

### 5. Migration order

1. effector's `score` carrier (ADR-0007) and aura's `needs`-driven bridge (ADR-0055) land; a hand-written program runs as a code row against real mounts.
2. gravity emits score text for `call`-only turns behind a flag, alongside the existing plan, and runs both. The two documents describe the same turn; the check is that the journal's firings and the fold's steps agree in order and in values.
3. `send` joins. `request` waits for §4.
4. `schematic` leaves `Cargo.toml`; `plan` / `ready` / `advance` leave `tools.rs`; `plan_hash` disappears from anything that still carries it.

## Consequences

- **One graph runtime in the family, not two.** Validation, replay, forks and the journal are score's; gravity stops maintaining a fold it did not write.
- **The run document is portable.** A turn's journal can be read by score's own tools, which is what makes the audit story true rather than aspirational.
- **A composition becomes a text the model writes.** ADR-0011 put steps in the skill node; they become a program, so a reviewer reads a program rather than a table. The trade is deliberate: a program with a fixed vocabulary is still checkable, and it is closer to what the model is good at.
- **Two documents exist during migration.** Step 2's comparison is how that ends, not a permanent state.
- **`request` has no home in the new document yet.** That is the one primitive this record does not move, and it is named here so nobody reads the migration as finished.

## Tests

```
cargo test -p gravity-core                 # composition → program
cargo test -p gravity-booth --test turns   # a call-only turn runs through the carrier
```

Step 2's comparison is the real test: for every recorded turn in the fixtures, the journal's firings and the fold's steps must agree, in order and in values.

## Related records

- ADR-0011 — composition is a graph (shape; amended here on ownership of the document).
- ADR-0005 — a skill's body is code (superseded by 0011; the leaf is still code, and now the composition is a program whose leaves are steps the host answers).
- ADR-0001 / ADR-0002 — mounts and the ToolRunner surface: where a name becomes an executor.
- score `docs/adr/0001-a-name-is-a-method.md`, effector `docs/adr/0007-a-carrier-gets-a-table.md`, aura `docs/adr/0055-the-table-is-the-hosts.md` — the other three halves.

## Errata (2026-12-02) — the seam is a stack of method tables

score's exit is not one host function table but `Methods::invoke(name, ports)`: the run hands the name to a stack of `MethodTable` layers, and the first layer that claims the name answers — `std` is simply the bottom layer, and a layer whose interface is `*` answers what nothing else does. Nothing in the rulings above changes: a carrier still looks a name up and believes the answer. Two consequences are worth writing down.

- The carrier is handed the whole stack, not one table. How it was composed — which environment loaded which layers, and what the deny list removed — is the host's business; the node neither composes nor inspects it.
- No existence question remains anywhere. score's parser accepts any name, its validator checks none, and a name no layer claims fails at the firing in the table's words ("no method `x` in this table"), placed with the node and its line by the run's driver.
