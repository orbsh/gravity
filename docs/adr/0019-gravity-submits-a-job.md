# 0019 — gravity submits a job; a graph is a booth

> **Languages:** [English](0019-gravity-submits-a-job.md) (primary) · [中文](0019-gravity-submits-a-job.zh-CN.md)

**Status:** Accepted (2026-12-02; landing in steps — see §6). Amends ADR-0011 (composition is a graph) on who owns the document and its runtime. Depends on effector ADR-0005 (the job envelope), effector ADR-0007 and aura ADR-0055 (`score` as a carrier and the table it runs on), and score ADR-0001.
**Date:** 2026-12-02

## Context

ADR-0011 ruled that a skill's composition is a graph — steps, control edges, data edges, one run document — and left the syntax unowned. `schematic` became that syntax, and gravity became its runtime: `schematic::ready` / `advance`, `Kind::{Call, Send, Request, End}`, a `Plan` and a `Run` driven by gravity's own `plan` / `ready` / `advance` tools (`crates/booth/src/tools.rs`).

Three things have changed since.

**The envelope carries calls, not a graph** (effector `0a77ce3`). `JobSource::Plan` was withdrawn, not deferred: a job is an ordered list of `ToolCall`s, order is the dependency, and the envelope deliberately has no edge list — *"a caller that wants a graph calls a booth that runs one."* The second reason was a lifetime mismatch: a run is long-lived (journal, resumable), a job's realm is one-shot and dies with the job.

**A booth can now run a graph.** score has the exit it was missing (a step the language does not implement, answered by a table of methods), effector has the carrier (ADR-0007), and aura owns the table the carrier is handed (ADR-0055).

**aura has a door for a job.** `Dispatch::run` mints a temporary realm, registers the job's declarations, runs the ops in order, destroys the realm, and returns a `JobOutcome` that says which realm it was and that it is gone (`crates/realm/src/dispatch.rs`).

## Decision

**RULING — gravity does not run graphs. It assembles a `Job` and hands it to the realm's dispatch door (`ctx.submit`); the realm runs it in a temporary realm and returns the outcome. `schematic` and gravity's `plan` / `ready` / `advance` tools retire. ADR-0011's shape stands; what moved is the runtime, out of the booth.**

### 1. A turn is a job

A skill invocation is assembled as one `Job`: an idempotency `id`, the submitting booth (filled by the door, never by the caller), a `scope`, the `resources` it may touch, an optional `placement`, and `ops` — the steps, in order.

- **Order is the dependency.** There is no edge list to maintain, so the fold that existed to say "which step is ready" has nothing left to compute: the list is the answer.
- **A step that needs a graph calls the graph.** A skill whose composition is a graph submits one op — the `score` booth, whose code row is the program — rather than shaping the job like the graph. The graph's own edges stay inside the graph, and the job stays a list.
- **Placement, scope and resources come for free.** They are envelope fields; gravity stops inventing a way to say them inside a plan.

### 2. `ctx.submit` (renamed from `ctx.dispatch` by aura ADR-0065 §5), the key that carries it

The bridge gains one key: `dispatch`. Its argument is a `Job` as JSON; its answer is the `JobOutcome` (`job`, `booth`, `realm`, `placement`, `nodes`, `ops`, `destroyed`). Three rules, and the door owns all three:

- **The door fills `booth`** from the caller's instance. A booth cannot name someone else's state as the place its results land.
- **The door preflights the whole job** before a realm exists: declarations, op targets, `needs`. A job defect costs nothing and cannot leave half a run behind. This is why gravity no longer carries a `check_tools` switch — the door's preflight is unconditional, and it is stronger (it checks the *job*, not just the names in a text).
- **A job's realm has no door.** Dispatching from inside a job is refused: a temporary realm cannot mint another one, and the refusal is what keeps nesting from becoming unbounded.

### 3. What leaves gravity

| today | after |
| --- | --- |
| `schematic::Plan` / `Run`, `ready`, `advance` | gone; the job's op list and the door's outcome |
| `plan` / `ready` / `advance` tools | gone; one `dispatch` call per turn |
| the `run` document persisted by gravity | the job's `JobOutcome` and, when a graph ran, that run's journal |
| `Kind::Request` held pending in `Run` | unchanged for now — see §4 |

### 4. The gap, stated plainly

A job is one-shot. `request` — a declarative ask whose answer may arrive days later — is not expressible in it, and score cannot express it either until its suspend point lands (`Answer::Pending`, score ADR-0001 §5) together with a realm that can hold a suspended run.

So this record does not move `request`. Those turns keep the old path until both halves exist, and the two paths must not diverge on the primitives they share. When `request` moves, it moves as a run that outlives its job — not as a job that waits.

### 5. Migration order

1. aura adds `dispatch` to the bridge (ADR-0056) and a test that a Rust booth and a script booth both reach it.
2. gravity assembles a job for call-only turns and runs it — first behind a flag and alongside the existing plan, so the two can be compared on a live deployment (done 2026-12-07), then alone (the flag and the direct call are gone). The comparison was the test: the outcome's ops and the fold's steps agree in order and in values.
3. `send` does **not** join as an op: gravity is itself a booth, and speaking is what it does in its own person (the emit on its `ctx`), so it never enters the job. The job's ops stay tool calls.
4. `schematic` leaves `Cargo.toml`; `plan` / `ready` / `advance` leave `tools.rs`; `plan_hash` disappears from anything that still carries it.

### 6. Landed so far

- **Step 2, the one-op case** (2026-12-03): `crates/booth/src/job.rs` assembles the envelope — ops in order, `executor` = `mount/<session>`, `entry` = `execute`, the operation script as an ARGUMENT (`args.code`, ADR-0002), and an empty `code` reference because a local body's code is data rather than an address (ADR-0027 is the remote path's rule). `run_one` is the seam: every call — `run` and a plan's step alike — goes out as a one-op job at the door, and the tool's answer is that op's value.
- **The direct path is GONE** (2026-12-07): `Doors::mount` no longer exists, `World` no longer carries a flag, and `GRAVITY_DISPATCH` names nothing. The bridge into it was the 2026-12-03 flag, kept for one reason — the two paths had to be seen to agree on a live deployment before the older one left — and they were, on the venue smoke (`gravity 33ff60a` records the comparison). Two paths are two behaviours, and the one travelled less is the one that breaks: the comparison's failure was exactly that, an op that reached a node from a job's realm and was never answered, while the direct call on the same row answered in a second. A round of ready calls still travels as one job with one op per call (§6), and a door that refuses a whole round now reports that refusal as each op's failure rather than as a failed turn — the run's log is the one thing a failure must not lose.
- **What a job cannot do, found while wiring it**: an op is called with its own static `args`, and nothing carries op N's value into op N+1 (`crates/realm/src/dispatch.rs` — each step is `call(target, entry, op.call.args)`). A Job has no data edges by design, so "a plan with data flow becomes N ops in one job" is FALSE: the steps whose inputs are known at assembly time fit, and a plan whose later steps read earlier outputs does not. Those turns need the graph to stay inside a booth — the score carrier — which is the ruling of §1, not a defect to paper over.
- **Step 3's ruling** (2026-12-04): `send` is not an op. gravity is a booth with `dispatch` on its bridge, so both "assemble and submit a job" and "say a thing" are its own acts — the first through `ctx.submit`, the second through the emit on its `ctx`. The envelope needs no non-tool-call op, and `schematic::Kind::Send` loses its reason to exist: handing the identity to a booth with a reserved name would answer "who is speaking" wrong.
- **Step 2, the multi-op case** (2026-12-04): `drive` gathers a round's ready calls before running any and sends the round as ONE job — one op per call, in the plan's order. This is legal precisely because §6's limit is about data between ops: the fold has already resolved every activation's input when the round is assembled, so a round has no data edges to carry, and the next round is assembled from the values the first one answered. The trace is unchanged — same entries, same failures — because `dispatch_round` reports each op where `run_one` reported each call.
- **Step 1, closed on both transports** (2026-12-04): the key reached a booth body over induction from the start (`Arm::Dispatch`), and the effector's own host-op table did not carry it — so a body whose carrier is a resident steel/python or a dialled-in node could not dispatch at all. `HostOp::Dispatch` closes that (`effector a527926`), with the envelope carried as DATA and the submitting `booth` overwritten from the routed instance before the door sees it (`aura b993bbb`). The door blocks by design, so the resolver runs it on a blocking thread. Locked by `aura/crates/engine/tests/remote_effector.rs::a_remote_booth_dispatches_a_job_through_the_door`. gravity's own path is the induction one, which is why nothing in gravity changed.
- **Step 4, the fold** (2026-12-07, ADR-0021): `schematic` left `Cargo.toml` and `plan` / `ready` / `advance` / `plan_hash` left `tools.rs`. The fold is a score program whose host is `crates/booth/src/plan.rs`; `send` is a host operation rather than a graph kind, and it is answered in place (an emit on the booth's own `ctx`) exactly as step 3 ruled. The one thing §6's limit changed about the fold is the SHAPE of a round: the engine hands out a phase, the phase's calls become one job with one op each, and the next phase is assembled from the values that job answered — the door never carries data between ops.

## Landed — the wait, up to the answer (2026-12-04)

`request` was held back because neither half existed. Both do now, and the shape below is the
one this record's "a run that outlives its job" rule takes in practice:

- **score** records a `Park` with a token it minted and stops (`Answer::Pending`, score ADR-0016).
- **the carrier** cannot hold that run — it keeps nothing between calls — so it hands the whole
  run out as a journal and takes it back with answers (effector ADR-0007):

      {"parked": {"tokens": [1], "journal": "<base64>"}}
      {"resume": {"journal": "<base64>", "answers": {"1": 42}}}

- **the venue** destroys the job's realm as always and reports the journals as
  `JobOutcome::parked` (aura ADR-0051): nothing of the run stays behind, and no realm is kept
  alive for a wait.
- **this booth** stops the turn where the call stopped. The row it leaves carries the parked
  value, the `tool_call_id`, and the round's `tool_calls` verbatim — a turn's rows ARE its state
  (ADR-0024), so that row is the whole resume state. The turn's return value names the wait
  (`{tool_call_id, parked}`) and the log stays OPEN: a waiting turn is not a finished one.
- **the return trip** is the same step with the run in its arguments: `run_one` sees `resume`
  and dispatches `job::resume_step` (same mount, same language, same script — the program is an
  input of the resume, because nothing of it survived).

- **continuing the turn writes nothing new on the store's side.** A turn's id is minted once, at
  its first row (k10r ADR-0024 §2), so a waited-for turn is REOPENED rather than started:
  `TurnLog::reopen` takes the id the waiting row carried and reads the turn's rows back through
  the read `verify` already uses, and the close it later writes keeps them — the row that carried
  the wait included, because that row IS the resume state (k10r ADR-0024 §9, added with this).
  Pinned by `turnlog_tests` in this binary, against a real mem-server.

- **the answer continues the SAME turn** (2026-12-06). A payload carrying `resume: {turn, journal,
  answers}` is not a new turn and not a new message: `turn()` reads the waiting row back
  (`resume_of`), dispatches the parked call again with the journal and the answers among its
  arguments, appends that call's answer as the round's one `tool` result, and re-enters the loop
  with the round's `assistant` message carried verbatim. The log is reopened, so nothing is
  minted and no receipt is sent: the page already holds the turn's id and has drawn its question.
  The compression branch is skipped, because a side branch summarizes a span that ends before the
  person's NEW message and a resumed turn has none.

- **the step's return trip is witnessed at the door seam**: `crates/booth/tests/park_resume.rs`
  runs one `run` call whose door answers the carrier's parked value, then the same call again with
  `resume` — through both doors gravity has, the direct mount call and the job envelope. It pins
  what is gravity's own: the parked value passes through unreshaped, the second call reaches the
  SAME mount with the SAME script and the journal among its arguments, and the answer comes back
  as that call's value.

The page's half is witnessed: `scripts/smoke-venue.sh`'s third turn parks a run on a real request,
takes the bundle the venue drew as a message, answers it on the address the bundle carried, and the
run finishes. The other half — a score step that parks ON A NODE and is driven twice — turned out
not to exist: a node's `ctx.submit` is refused by name (a job's realm is ephemeral, and only
realms the engine opens by name get a door), and no other wire op can wait, so a node's run never
suspends (effector ADR-0008, rejected for exactly this). Waiting is the booth's: a `request` step.
What none of it changes is the store side: `turnlog_tests` pins the resume state being
read out of the waiting row, a turn that is not waiting being refused by name, and the same turn's
rows surviving its resumed close.


## Consequences

- **One runtime in the family.** Validation, replay and the journal are the realm's and score's; gravity stops maintaining a fold it did not write.
- **A turn becomes auditable as a job.** `JobOutcome` already records the realm, the nodes it could reach, and that the realm is gone — a stronger record than an in-memory fold.
- **A composition is still a text the model writes**, and when it is a graph it is a program with a fixed vocabulary, checkable by score's own pass. What changed is that gravity no longer interprets it.
- **A job cannot outlive itself.** Anything that must wait for the world needs the pending-run story; that is named here so nobody reads this as "everything is a job now".
- **One more dependency direction**: gravity needs the door, so aura must be up. That is the same direction `ctx.invoke` already has.

## Tests

```
cargo test -p aura-realm --test dispatch_door   # the key reaches the door, from a booth
cargo test -p gravity-booth --test turns        # a call-only turn assembles one job
```

Step 2's comparison is the real test: for every recorded turn in the fixtures, the outcome's ops and the fold's steps must agree, in order and in values.

## Related records

- ADR-0011 — composition is a graph (shape; amended here on ownership of the runtime).
- ADR-0001 / ADR-0002 — mounts and the ToolRunner surface: where a name becomes an executor.
- effector ADR-0005 — the job envelope; `0a77ce3` withdrew `JobSource::Plan`.
- effector ADR-0007 — the `score` carrier; aura ADR-0055 — the table, and ADR-0056 — the door; score ADR-0001 — the language.