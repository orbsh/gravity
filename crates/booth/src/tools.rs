//! The fixed tool list (ADR-0004): hardcoded, grouped, and carrying the names
//! k10r's tool face already has (`docs/SEAM.md` §2).
//!
//! Ten entries, because ten doors answer: k10r's HTTP surface (data access — the
//! memory, skill and task verbs) and the node mounts (code execution, ADR-0001 —
//! `start` runs a skill as a run, `run` runs a row no skill names). The list
//! is fixed
//! because gravity is the top of the stack and a pure glue: its memory and
//! skills ARE k10r's and its execution surface IS the node's, so there is
//! nothing per-deployment to discover here. Names are k10r's; the ADR fixed
//! them so nothing gets renamed later, and the list grows by door, never by
//! enthusiasm. Listing a tool the substrate cannot serve would teach the model
//! that failing tools are normal.
//!
//! The list is static on purpose: the `tools` array is part of the request's
//! stable prefix, so the same bytes ride every turn.
//!
//! Two kinds of door, one dispatch: [`Doors`] is the seam. The turn owns the
//! implementation (HTTP for k10r, `ctx.dispatch` for code); this module owns
//! the list, the argument reading and the error vocabulary, which is what the
//! tests pin. There is ONE way to run code — a job at the realm's door — because
//! two ways is two behaviours, and the one that is travelled less is the one that
//! breaks (ADR-0019 §5).

use serde_json::{json, Value};

use crate::plan;

/// How a tool's execution behaves (ADR-0004 §6) — the field Phase 2.5's cold
/// path reads and the one Phase 5's `tool_invoke_count` hangs on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nature {
    /// In-process, idempotent: repeated for free, no outside effects.
    Fast,
    /// Touches the outside world or changes state.
    Human,
}

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    /// The JSON-schema builder for the arguments. A function rather than a
    /// literal because `serde_json::Value` cannot be built in a `static`.
    pub parameters: fn() -> Value,
    pub nature: Nature,
}

/// The list. Order is the order the model sees.
static SPECS: &[ToolSpec] = &[
    ToolSpec {
        name: "recall_memory",
        description: "Recall what is known over the long term. k10r lands the query in the \
                      fact graph and answers with the facts around it, rendered as text. Use it \
                      when the answer depends on something you were not told in this conversation; \
                      the turn-start projection already carries the composed head.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "What to recall, in natural language."
                    }
                },
                "required": ["query"]
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "commit_memory",
        description: "Write facts into the long-term graph. Each fact is an 8-slot tuple: \
                      [head value, head type, head props, relation name, relation props, \
                      tail value, tail type, tail props]. Props are JSON objects (`{}` when \
                      empty). Asserting the same head, relation and tail again does not add a \
                      second fact: k10r adjudicates functional relations at the same source and \
                      treats a repeated assertion as the same edge, so the answer says which of \
                      linked / rewritten / dropped / bumped happened — `bumped` means the fact \
                      already stood and nothing was written.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "facts": {
                        "type": "array",
                        "description": "The 8-slot fact tuples to ingest.",
                        "items": {
                            "type": "array",
                            "minItems": 8,
                            "maxItems": 8
                        }
                    }
                },
                "required": ["facts"]
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "resolve_skills",
        description: "List the skills this deployment can run. Use it when the answer needs a \
                      capability the conversation did not hand you: k10r answers candidates by \
                      intent — each with a name, what it does, its steps and a score. A \
                      candidate is not a tool by itself; the call that runs one is \
                      `start`, which takes the id you pick here.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "What you are trying to do, in natural language."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "How many candidates at most (default 5, at most 20)."
                    }
                },
                "required": ["query"]
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "start",
        description: "Start a skill as a RUN. A skill whose `steps` is a plan (a graph of steps \
                      with control edges, gravity ADR-0011) is validated first, and what you get \
                      back is a `run_id` plus the steps that may run now. Call `advance` with the \
                      run's id and one step's result; it answers the next ready set. A plan that \
                      cannot run is refused with its problems — nothing is left half-started.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "skill_id": {
                        "type": "integer",
                        "description": "The `node_id` that `resolve_skills` answered."
                    },
                    "params": {
                        "type": "object",
                        "description": "Values the plan's steps read by name (the run's parameters)."
                    }
                },
                "required": ["skill_id"]
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "advance",
        description: "Record one step's result in a run and get the next ready set. Pass the \
                      `step` you ran, its `output`, and (for a loop) the `pass` and `attempt` it \
                      was. Redelivering the same (step, pass, attempt) writes nothing twice — \
                      at-least-once delivery is expected. The answer carries the same shape as \
                      `start`: ready / complete / stalled.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "run_id": { "type": "integer", "description": "The id `start` answered." },
                    "step": { "type": "string", "description": "The step id that finished." },
                    "output": { "description": "What the step produced; the run keeps it whole." },
                    "pass": { "type": "integer", "description": "Loop pass (default 0 — the first)." },
                    "attempt": { "type": "integer", "description": "Attempt within the pass (default 0)." }
                },
                "required": ["run_id", "step"]
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "run",
        description: "Run a script by its id, with no skill in the way. This is the door for a \
                      code row YOU wrote with `write_code`, or one somebody handed you: exactly \
                      what `start` does with a step, minus the run. The row states its \
                      own language, and the mount that serves that language runs it; what you \
                      pass in `arguments` is what the script receives. Use `read_code` first if \
                      you need to see what it takes.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "code_id": {
                        "type": "integer",
                        "description": "The code row to run."
                    },
                    "arguments": {
                        "type": "object",
                        "description": "What the script receives as its arguments."
                    }
                },
                "required": ["code_id"]
            })
        },
        // It runs code: outside the process, on a node, with whatever effects
        // that code has (ADR-0004 §6).
        nature: Nature::Human,
    },
    ToolSpec {
        name: "create_skill",
        description: "Write down a procedure worth repeating, as a skill this deployment can later \
                      resolve and run. This is how a skill COMES INTO BEING: nothing else creates \
                      one, and a skill that is never written down is a procedure the next \
                      conversation has to reinvent. Use it when you worked something out that has \
                      steps and will be needed again — not for a one-off answer, and not for a \
                      fact (that is `commit_memory`). Declaring a name that already exists MERGES \
                      into it: send the parts again to extend one.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Short stable identifier, snake_case or kebab-case. It IS the \
                                       identity: declaring it twice declares it once."
                    },
                    "title": {
                        "type": "string",
                        "description": "One line a reader sees in the candidate list."
                    },
                    "content": {
                        "type": "string",
                        "description": "What the skill does and when to use it, in prose."
                    },
                    "preconditions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "What must hold before the first step."
                    },
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "code_id": { "type": "integer" },
                                "note": { "type": "string" }
                            }
                        },
                        "description": "The steps in execution order; each names a code row this \
                                        deployment stores and what that step is for."
                    },
                    "verification": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "What to check after the walk."
                    }
                },
                "required": ["name", "content"]
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "read_code",
        description: "Read a script back: its language, description, parameters and source, plus \
                      which version answered. Without `rev` it is the CURRENT version — the one \
                      `start` would run. With `rev` it is that exact version, which is how \
                      you see what an older run was given before you change it. Read before \
                      revising: `write_code` with a `code_id` replaces the script's meaning, and a \
                      blind edit is how a working step stops working.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "code_id": {
                        "type": "integer",
                        "description": "The script to read (the number a skill's step names)."
                    },
                    "rev": {
                        "type": "integer",
                        "description": "Which version. Omit for the current one."
                    }
                },
                "required": ["code_id"]
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "write_code",
        description: "Deliver a script as a piece of code this deployment stores and can run, and \
                      get back the `code_id` a skill's step names. Give `code_id` to REVISE a script \
                      you delivered before: a correction appends a new version, so what ran \
                      yesterday stays readable and the address does not move (read it first with \
                      `read_code` when it is not yours from this turn). This is the writing half of \
                      execution — a procedure with real steps needs the scripts its steps run, or \
                      `start` has nothing to run.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "language": {
                        "type": "string",
                        "description": "The language the script is written in. The call is routed \
                                       to the mount serving it, and a language no mount serves \
                                       cannot be invoked — but it CAN be stored here."
                    },
                    "source": {
                        "type": "string",
                        "description": "The script body, verbatim. What the mount runs."
                    },
                    "description": {
                        "type": "string",
                        "description": "What it does, in one line — what you and others read when \
                                       deciding whether to reuse this script instead of writing \
                                       another one."
                    },
                    "parameters": {
                        "type": "object",
                        "description": "What the script expects as arguments (a JSON document; stored \
                                       as text and not parsed by the store)."
                    },
                    "code_id": {
                        "type": "integer",
                        "description": "The script to revise. Omit to deliver a NEW script. The \
                                       revision keeps the same `code_id`, so skills, tasks bound to \
                                       it and its counters all keep pointing at it."
                    }
                },
                "required": ["language", "source"]
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "open_task",
        description: "Open a task: work somebody has taken on and has not finished. A task is a \
                      VERTEX in the same graph as memory, not a separate list — so a dependency, a \
                      parent, a tag or a reference is an ordinary fact (`commit_memory` with type \
                      `task` and the task's name as the value), and a fact about a task is an \
                      ordinary fact. Opening a name that already exists only RESTATES it — its state, \
                      next action and clock are untouched, so calling this twice is \
                      safe — and the answer says whether this call created it. Use it for work that outlives this turn.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Stable identifier, snake_case or kebab-case. It IS the \
                                       identity: facts reach the task by this name, and opening it \
                                       twice opens it once."
                    },
                    "next": {
                        "type": "string",
                        "description": "The next action, in your own words. Optional; it is what \
                                       the next turn starts from."
                    },
                    "state": {
                        "type": "string",
                        "enum": ["open", "doing", "blocked", "done"],
                        "description": "Defaults to `open`."
                    },
                    "finishes_on": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "The code ids (`code_id`, the number a skill step names) that \
                                       FINISH this task. When one of them runs successfully the task is \
                                       closed at the call site — you do not move it afterwards. State it \
                                       when the work IS a step you are about to run."
                    }
                },
                "required": ["name"]
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "move_task",
        description: "Move a task: a new state, a new next action, or both. Absent fields are \
                      LEFT ALONE, so send only what changed — an empty string clears the next \
                      action, silence never does. A state outside the four is refused rather than \
                      stored, because a task in a state no listing looks for is a task nobody finds.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "description": "The task's id as `list_tasks` or the owed block shows it: a \
                                       uuid (e.g. 0190aaaa-0000-7000-8000-000000000012)."
                    },
                    "state": {
                        "type": "string",
                        "enum": ["open", "doing", "blocked", "done"]
                    },
                    "next": {
                        "type": "string",
                        "description": "The next action; `\"\"` clears it."
                    }
                },
                "required": ["task_id"]
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "list_tasks",
        description: "The tasks of this memory scope, oldest id first. This is where a turn \
                      starts: what is open is what the work is. `state` narrows the answer to one \
                      state; without it, every task the scope holds comes back.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "state": {
                        "type": "string",
                        "enum": ["open", "doing", "blocked", "done"],
                        "description": "Only tasks in this state."
                    }
                },
                "required": []
            })
        },
        nature: Nature::Human,
    },
    ToolSpec {
        name: "find_member",
        description: "Ask the store WHO EXISTS: every member of this deployment, or the ones with \
                      exactly this display name. Members are people and agents; the reply carries \
                      an id, a name and a role (0 = human, 1 = agent). Use it before you write to \
                      somebody you have not met in this conversation — an id is how they are \
                      addressed, and you cannot invent one.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Exact display name. Omitted = the whole directory."
                    }
                },
                "required": []
            })
        },
        nature: Nature::Fast,
    },
    ToolSpec {
        name: "supervise",
        description: "Name the PEOPLE who should see this line, and join them to the channel — \
                      that join is what puts it in their own list. One context can have several \
                      supervisors (whoever could act on what this line says) or none: a context \
                      you work in for yourself has nobody to report to, and then you do not call \
                      this at all. Look each one up with `find_member` first: a supervisor must be \
                      an existing human, and a name that answers with two people is a question, \
                      not a choice.",
        parameters: || {
            json!({
                "type": "object",
                "properties": {
                    "member": {
                        "type": ["string", "array"],
                        "description": "One person (member id or exact display name), or a list of them."
                    }
                },
                "required": ["member"]
            })
        },
        nature: Nature::Fast,
    },
];

/// The entries, in the order the model sees them.
pub fn specs() -> &'static [ToolSpec] {
    SPECS
}

/// The nature declared for a tool, by name. `None` for a name the list does not
/// declare (a model can invent one; the caller-refusal path handles it).
///
/// This is the reader Phase 2.5's cold half was missing: `nature` was written on
/// every entry and read nowhere, which made the declaration a comment. The
/// writing side lists ten tools and no runtime registry — the list IS the
/// registry, so the lookup is here and not in a table of its own.
pub fn nature_of(name: &str) -> Option<Nature> {
    SPECS.iter().find(|s| s.name == name).map(|s| s.nature)
}

/// The names this deployment serves — the ones an unknown call is answered
/// with.
pub fn names() -> Vec<&'static str> {
    SPECS.iter().map(|spec| spec.name).collect()
}

/// The `tools` array for the provider request (OpenAI's function shape).
pub fn tools_array() -> Value {
    Value::Array(
        SPECS
            .iter()
            .map(|spec| {
                json!({
                    "type": "function",
                    "function": {
                        "name": spec.name,
                        "description": spec.description,
                        "parameters": (spec.parameters)(),
                    }
                })
            })
            .collect(),
    )
}

/// The two kinds of door a call reaches. k10r's HTTP surface is data access
/// (ADR-0007 as revised: HTTP is the single cross-process form); a mount is
/// code execution on a node (ADR-0001) and only the turn can reach it, because
/// only the turn holds the ctx.
pub trait Doors {
    fn post(&mut self, url: &str, body: &Value) -> Result<Value, String>;
    /// A REPLACEMENT: the body is the whole value at that address from now on.
    /// Separate from `post` because the store's run door means exactly that —
    /// a snapshot replaces the previous one, it does not append to it.
    fn put(&mut self, url: &str, body: &Value) -> Result<Value, String>;
    fn get(&mut self, url: &str) -> Result<Value, String>;
    /// `ctx.dispatch(job)` — hand the realm a job and read the `JobOutcome`
    /// (aura ADR-0056). EVERY code execution travels this way: the realm owns the
    /// realm, the order and the destroy, and what comes back says what each op
    /// answered. There is no second door, by decision (ADR-0019 §5).
    fn dispatch(&mut self, job: Value) -> Result<Value, String>;
}

/// The deployment facts a call reads. All of them come from the turn args and
/// none has a default: a namespace, a mount table and a residency key are the
/// deployment's declarations, and a guess would silently point at someone
/// else's graph or instance (ADR-0004 §5).
/// THE WORLD an execution is given: everything a step needs that the plan does not say.
///
/// Not to be confused with a memory-graph *fact* — the name this carried before said
/// "facts", which is what k10r stores, but nothing here is one: this is where results go
/// (`store_url`, `memory_scope`), what can run them (`mounts`), under which residency
/// (`session`), and which open work they close (`ends_on`). A plan names none of it; the
/// host hands it over, per call.
pub struct World<'a> {
    pub store_url: &'a str,
    /// k10r's namespace this deployment writes its runs, skills and memories in.
    pub memory_scope: Option<u64>,
    /// OPERATION language → the mount type that serves it (prism's manifest).
    pub mounts: &'a [(String, String)],
    /// The residency key a mount call runs under (ADR-0001 §6: the caller
    /// chooses it; gravity uses the conversation, so a script's state survives
    /// the turns of one conversation and nothing else).
    pub session: &'a str,
    /// The conversation this turn is writing in. A tool that joins somebody to it needs the
    /// number, and the turn is the only place that knows it — absent on the paths that answer a
    /// form rather than hold a conversation, where joining anybody is meaningless.
    pub channel: Option<u64>,
    /// Which open tasks each code row finishes (`task --finishes_on--> code`),
    /// built once from the turn's task listing. The call site reads it to close
    /// work (ADR-0003 §3); an empty table means nothing is bound, which is the
    /// ordinary case.
    pub ends_on: &'a std::collections::BTreeMap<u64, Vec<String>>,
}

impl World<'_> {
    fn scope(&self, tool: &str) -> Result<u64, String> {
        self.memory_scope.ok_or_else(|| {
            format!("{tool}: `memory_scope` is not set on this deployment (the turn args carry it)")
        })
    }

    fn store(&self) -> &str {
        self.store_url.trim_end_matches('/')
    }

    fn mount_for(&self, language: &str) -> Option<&str> {
        self.mounts
            .iter()
            .find(|(served, _)| served == language)
            .map(|(_, type_name)| type_name.as_str())
    }
}

/// Execute one call against its door.
///
/// Every failure is a VALUE the model reads (`{"error": …}`), never a turn
/// failure: a wrong argument or a missing deployment fact must not cost the
/// user their answer.
pub fn call(
    doors: &mut impl Doors,
    name: &str,
    args: &Value,
    world: &World<'_>,
    walked: &mut Vec<Walked>,
) -> Result<Value, String> {
    let store_url = world.store();
    match name {
        "recall_memory" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or("recall_memory: `query` is required")?;
            let scope = world.scope("recall_memory")?;
            doors.post(
                &format!("{store_url}/memories/{scope}/recall"),
                &json!([query]),
            )
        }
        "commit_memory" => {
            let facts_arg = args
                .get("facts")
                .ok_or("commit_memory: `facts` is required")?;
            if !facts_arg.is_array() {
                return Err("commit_memory: `facts` must be an array of 8-slot tuples".into());
            }
            let scope = world.scope("commit_memory")?;
            doors.post(&format!("{store_url}/memories/{scope}"), facts_arg)
        }
        "resolve_skills" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or("resolve_skills: `query` is required")?;
            // A skill is a node in the same graph as the facts (k10r ADR-0015),
            // so the scope that addresses the graph addresses its skills too.
            let scope = world.scope("resolve_skills")?;
            let mut body = json!({ "query": query });
            if let Some(limit) = args.get("limit") {
                body["limit"] = limit.clone();
            }
            doors.post(&format!("{store_url}/skills/{scope}/resolve"), &body)
        }
        "open_task" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or("open_task: `name` is required")?;
            let scope = world.scope("open_task")?;
            let mut body = json!({ "name": name });
            if let Some(next) = args.get("next") {
                body["next"] = next.clone();
            }
            if let Some(state) = args.get("state") {
                body["state"] = state.clone();
            }
            doors.post(&format!("{store_url}/tasks/{scope}"), &body)
        }
        "move_task" => {
            let task_id = args
                .get("task_id")
                .and_then(Value::as_str)
                .ok_or("move_task: `task_id` is required")?;
            let mut body = json!({});
            if let Some(state) = args.get("state") {
                body["state"] = state.clone();
            }
            if let Some(next) = args.get("next") {
                body["next"] = next.clone();
            }
            if body.as_object().is_some_and(|map| map.is_empty()) {
                return Err("move_task: send `state`, `next`, or both".into());
            }
            let scope = world.scope("move_task")?;
            doors.post(
                &format!("{store_url}/tasks/{scope}/{task_id}/move"),
                &body,
            )
        }
        "list_tasks" => {
            let scope = world.scope("list_tasks")?;
            let url = match args.get("state").and_then(Value::as_str) {
                Some(state) => format!("{store_url}/tasks/{scope}?state={state}"),
                None => format!("{store_url}/tasks/{scope}"),
            };
            doors.get(&url)
        }
        "find_member" => {
            let url = match args.get("name").and_then(Value::as_str) {
                Some(name) => format!("{store_url}/members?name={}", query_escape(name)),
                None => format!("{store_url}/members"),
            };
            doors.get(&url)
        }
        "supervise" => {
            // ONE or SEVERAL people: a line can have more than one supervisor (they are the
            // humans who could act on it), and a batch is one call rather than N.
            let targets = match args.get("member") {
                Some(Value::String(one)) => vec![one.as_str()],
                Some(Value::Array(rows)) => rows
                    .iter()
                    .map(|row| {
                        row.as_str()
                            .ok_or_else(|| "supervise: `member` must hold names or ids".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err("supervise: `member` is required (a name, an id, or a list)".into()),
            };
            let channel = world
                .channel
                .ok_or("supervise: this call has no conversation to join anybody to")?;
            let mut joined = Vec::new();
            for target in targets {
                let found = if looks_like_member_id(target) {
                    match doors.get(&format!("{store_url}/members/{target}")) {
                        Ok(row) => vec![row],
                        Err(_) => Vec::new(),
                    }
                } else {
                    match doors.get(&format!("{store_url}/members?name={}", query_escape(target)))? {
                        Value::Array(rows) => rows,
                        other => return Err(format!("supervise: the directory answered {other}")),
                    }
                };
                let row = match found.len() {
                    0 => {
                        return Err(format!(
                            "supervise: nobody in the store is `{target}` — `find_member` lists who is"
                        ))
                    }
                    1 => found[0].clone(),
                    n => {
                        return Err(format!(
                            "supervise: {n} members are `{target}` — name the one you mean by id: {}",
                            found
                                .iter()
                                .filter_map(|row| row.get("member_id").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                    }
                };
                // A supervisor is a person who can ACT on what the line says. An agent
                // supervising an agent is a loop with nobody in it.
                if row.get("role").and_then(Value::as_u64) != Some(0) {
                    return Err(format!(
                        "supervise: `{target}` is not a person — a supervisor is a human"
                    ));
                }
                let member = row
                    .get("member_id")
                    .and_then(Value::as_str)
                    .ok_or("supervise: the store answered without an id")?;
                doors.post(
                    &format!("{store_url}/channels/{channel}/members"),
                    &json!({
                        "member_id": member,
                        "display_name": row.get("display_name").and_then(Value::as_str).unwrap_or(""),
                        "role": 0u8,
                        "since_ms": gravity_core::now_ms(),
                    }),
                )?;
                joined.push(member.to_string());
            }
            Ok(json!({ "supervisors": joined }))
        }
        "create_skill" => create_skill(doors, args, world, store_url),
        "read_code" => read_code(doors, args, world, store_url),
        "write_code" => write_code(doors, args, world, store_url),
        "start" => start(doors, args, world, store_url, walked),
        "advance" => advance_run(doors, args, world, store_url, walked),
        "run" => run_code(doors, args, world, store_url, walked),
        other => Err(format!(
            "unknown tool `{other}`; this deployment serves: {}",
            names().join(", ")
        )),
    }
}

/// A member id is a uuid: 36 characters, four dashes, hex. Anything else the model hands over is
/// a NAME to look up, never an id to address.
fn looks_like_member_id(value: &str) -> bool {
    value.len() == 36
        && value.chars().filter(|c| *c == '-').count() == 4
        && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Percent-encode a query value: a display name can hold spaces and punctuation, and the store's
/// door reads a raw `?name=` — an unescaped `&` in a name would become another parameter.
fn query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `create_skill`: the procedure the model decided is worth keeping (k10r
/// ADR-0015's declaration door, ADR-0004's fifth tool).
///
/// The step-shaped parts arrive as ARRAYS because that is what a model writes
/// naturally; k10r takes them as JSON TEXT and refuses to parse them, so the
/// conversion happens here — at the boundary that owns the wire, not by teaching
/// the store the model's habits (ADR-0012 §2: the producer owns the shape).
fn create_skill(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
) -> Result<Value, String> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or("create_skill: `name` is required (it is the identity)")?;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or("create_skill: `content` is required (what the skill does)")?;
    let scope = world.scope("create_skill")?;
    // Absent parts stay absent: the store merges, so sending "" would erase a
    // part a previous declaration filled.
    let mut body = json!({ "name": name, "content": content });
    if let Some(title) = args.get("title").and_then(Value::as_str) {
        body["title"] = json!(title);
    }
    for field in ["preconditions", "verification"] {
        if let Some(value) = args.get(field) {
            body[field] = json!(value.to_string());
        }
    }
    // The plan is checked HERE, at the declaration: a skill whose steps cannot
    // run is refused while the model still has the shape in hand, rather than
    // discovered at `start` by whoever tried to use it later. The old ordered
    // list is refused by name — an array says "next", a plan says "when the
    // inputs resolve", and only the second can be a run.
    if let Some(value) = args.get("steps") {
        let text = match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if let Err(why) = plan::check(&text) {
            return Ok(json!({ "ok": false, "problems": [format!("create_skill: {why}")] }));
        }
        body["steps"] = json!(text);
    }
    doors.post(&format!("{store_url}/skills/{scope}"), &body)
}

/// `read_code`: the script a step names, as it stands — the current version by
/// default, one exact version when `rev` says so.
///
/// Both addresses are k10r's (ADR-0023): `/code/{scope}/{code_id}` answers the
/// current version, `/code/{scope}/{code_id}/{rev}` one exact version. The turn
/// reads this way before revising, and a person reads it way to see what an older
/// run was actually given.
fn read_code(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
) -> Result<Value, String> {
    let code_id = args
        .get("code_id")
        .and_then(Value::as_u64)
        .ok_or("read_code: `code_id` is required (the number a skill's step names)")?;
    let scope = world.scope("read_code")?;
    match args.get("rev").and_then(Value::as_u64) {
        Some(rev) => doors.get(&format!("{store_url}/code/{scope}/{code_id}/{rev}")),
        None => doors.get(&format!("{store_url}/code/{scope}/{code_id}")),
    }
}

/// `write_code`: a script becomes a code row, and a correction becomes the next
/// version of the SAME row (k10r ADR-0023's chain).
///
/// This is the writing half of execution. Without it `invoke_skill` can only run
/// scripts somebody delivered out of band, so a skill's steps are prose the
/// deployment cannot carry out — the model can declare a procedure and never run
/// it. Two manners are the store's and are not restated here: a `code_id` it
/// never wrote is refused by id, and a revision never overwrites the version it
/// supersedes.
///
/// `parameters` arrives as an OBJECT when a model writes it naturally; the door
/// carries a JSON document in TEXT (the store parses none of it), so the
/// conversion happens at this boundary — the producer owns the shape (ADR-0012
/// §2), exactly as `create_skill`'s step-shaped parts do.
fn write_code(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
) -> Result<Value, String> {
    let language = args
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|language| !language.is_empty())
        .ok_or("write_code: `language` is required (the mount that runs it is chosen by it)")?;
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or("write_code: `source` is required (the script body)")?;
    let scope = world.scope("write_code")?;
    let mut body = json!({ "language": language, "source": source });
    if let Some(description) = args.get("description").and_then(Value::as_str) {
        body["description"] = json!(description);
    }
    match args.get("parameters") {
        Some(Value::String(text)) => body["parameters"] = json!(text),
        Some(doc @ (Value::Object(_) | Value::Array(_))) => body["parameters"] = json!(doc.to_string()),
        _ => {}
    }
    if let Some(code_id) = args.get("code_id").and_then(Value::as_u64) {
        body["code_id"] = json!(code_id);
    }
    doors.post(&format!("{store_url}/code/{scope}"), &body)
}

/// Count one record of an invocation, on the row that owns that count. Silent on
/// failure: the store answers a receipt, and the receipt is not what the turn is
/// for (ADR-0018).
///
/// `area` is the door's row kind — `skills` for the procedure the model invoked,
/// `code` for the script that ran. BOTH are counted, because neither count
/// derives the other: a `generate-pdf` script can be a step in several skills and
/// reachable from more than one tool, so its count belongs to the script, while
/// "this procedure was tried N times" belongs to the skill.
fn touch(
    doors: &mut impl Doors,
    store_url: &str,
    area: &str,
    scope: u64,
    id: u64,
    event: &str,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let _ = doors.post(
        &format!("{store_url}/{area}/{scope}/{id}/touch"),
        &json!({ "event": event, "ts_ms": now }),
    );
}

/// `invoke_skill`: one step, resolved to a script, run on the mount that
/// serves its language.
///
/// The walk is deliberately ONE step (ADR-0004 §3, Phase 4.6): ordering,
/// retry and feeding one step's result into the next are Phase 5's, and a
/// second meaning of "invoke" inside the same tool would make the model's
/// control over the sequence invisible. A multi-step skill is a loop the MODEL
/// drives — it saw the steps in the resolve answer.
/// The subjects this deployment can DELIVER, and which k10r door each belongs to.
///
/// A `send` step names a subject; a deployment that cannot deliver it must leave
/// the step ready rather than drop the message — a send that silently vanished is
/// the one failure mode a message cannot report. `memory/fact` is the ingest door
/// (k10r's `POST /memories/{scope}`), which is the only subject the memory core
/// itself can receive.
const SUBJECTS: &[(&str, &str)] = &[("memory/fact", "memories")];

/// The subject that means "the page", not a store.
///
/// A plan that wants something to HAPPEN on screen declares the intent and stops
/// there — `{"subject": "ui", "payload": {"clear": "ask"}}` says "the ask is over",
/// and this deployment decides what that looks like (today: drop the row whose id is
/// that step's answer address). Plans never spell a frame: the wire belongs to the
/// renderer, and a plan that carried it would have to change when the renderer does.
const UI_SUBJECT: &str = "ui";

/// The last run id this process issued, so two `start` calls in the same
/// millisecond cannot land on one address (the second would REPLACE the first:
/// k10r's run door takes the id it is handed, and the revision would show a single
/// run where two exist).
static LAST_RUN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A run id: the clock in milliseconds, pushed forward if the clock has not moved
/// since the last one this process issued.
///
/// A clock alone is not enough — `SystemTime` has millisecond resolution and a plan
/// that validates in microseconds starts faster than that — and a bare counter is
/// not enough either, because it reads as a number with no meaning. This keeps the
/// clock's meaning and adds the one guarantee that matters: strictly increasing.
fn next_run_id() -> u64 {
    use std::sync::atomic::Ordering;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut last = LAST_RUN_ID.load(Ordering::Relaxed);
    loop {
        let next = now.max(last.saturating_add(1));
        match LAST_RUN_ID.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(current) => last = current,
        }
    }
}

/// One round's ready calls as ONE job (ADR-0019 §5 step 2).
///
/// The fold has already resolved every activation's inputs, so a round is an op
/// list: order is the plan's own and no op waits on another — which is why a job
/// can carry the round even though it cannot carry data between its ops.
///
/// Answers the same `(value, answer)` pair `run_one` does, per call and in the
/// order given, including the failure each call would have reported: the trace
/// reads the same whichever road ran it.
/// What one call answered: its value, and what the run's log records for it.
type CallAnswer = Result<(Value, Value), String>;

fn dispatch_round(
    doors: &mut impl Doors,
    world: &World<'_>,
    store_url: &str,
    calls: &[(u64, Value)],
    who: &str,
    walked: &mut Vec<Walked>,
) -> Result<Vec<CallAnswer>, String> {
    struct Part {
        code_id: u64,
        description: String,
        mount: String,
        language: String,
        source: String,
        arguments: Value,
    }
    let scope = world.scope(who)?;
    let mut parts: Vec<Part> = Vec::with_capacity(calls.len());
    for (code_id, arguments) in calls {
        let code = doors.get(&format!("{store_url}/code/{scope}/{code_id}"))?;
        let (mount, source) = prepare(world, &code, arguments, who, *code_id)?;
        // Counted before anything runs, exactly as the one-call road counts it
        // (k10r ADR-0018): `calls > ok` is what a reader looks for.
        touch(doors, store_url, "code", scope, *code_id, "attempt");
        parts.push(Part {
            code_id: *code_id,
            description: code
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            language: language_of(&code).to_string(),
            mount,
            source,
            arguments: arguments.clone(),
        });
    }
    let steps: Vec<crate::job::Step<'_>> = parts
        .iter()
        .map(|part| crate::job::Step {
            mount: &part.mount,
            language: &part.language,
            source: &part.source,
            args: &part.arguments,
        })
        .collect();
    let job = crate::job::one_turn(
        &format!("gravity-{who}-round-{}", walked.len()),
        world.session,
        &steps,
    );
    // A door that refuses the whole round refuses every op in it. That is still an
    // ANSWER per step, not a failed turn: the run's log is the one thing a failure
    // must not lose, so a budget edge can count the attempt and a resumed run knows
    // where it stopped (ADR-0003 §3).
    let outcome = doors.dispatch(job);

    let mut results = Vec::with_capacity(parts.len());
    for (index, part) in parts.into_iter().enumerate() {
        let value = match &outcome {
            Ok(outcome) => crate::job::op_value(outcome, index),
            Err(reason) => Err(format!("step {index} never reached the door: {reason}")),
        };
        if value.is_ok() {
            touch(doors, store_url, "code", scope, part.code_id, "success");
        }
        results.push(value.map(|value| {
            walked.push(Walked {
                code_id: part.code_id,
                description: part.description,
            });
            let answer = close_bound(doors, world, store_url, scope, part.code_id, value.clone());
            (value, answer)
        }));
    }
    Ok(results)
}

/// A run is driven by a SCORE PROGRAM, and this is the deployment's half of it
/// (ADR-0021): the host that answers `call` with a job at the door, says what a `send`
/// says, parks what a `request` asks, and takes what an `end` hands over. It keeps the
/// log the model reads (`ran`), because the engine's journal is the run's state, not its
/// story.
struct PlanHost<'a, 'w, D: Doors> {
    doors: &'a mut D,
    world: &'a World<'w>,
    store_url: &'a str,
    /// Which door is driving — `start` or `advance`; the store and the counters read it.
    door: &'a str,
    walked: &'a mut Vec<Walked>,
    ran: Vec<Value>,
    result: Option<Value>,
    asks: usize,
    /// The steps this run has already put a row on screen for, from the run's own
    /// document: a `send … clear` names a step that may have fired in an earlier call.
    rows: Vec<String>,
}

impl<D: Doors> plan::Host for PlanHost<'_, '_, D> {
    fn call(&mut self, round: &[plan::Call]) -> Vec<Result<plan::PlanValue, String>> {
        let calls: Vec<(u64, Value)> = round
            .iter()
            .map(|call| (call.code, plan::out(&call.args)))
            .collect();
        let answers = match dispatch_round(
            self.doors,
            self.world,
            self.store_url,
            &calls,
            self.door,
            self.walked,
        ) {
            Ok(answers) => answers,
            // The door refused the round before anything ran, so every op in it gets
            // that one reason: a step that never reached a node is a failed attempt, and
            // a failed attempt is a value the program's own edges decide about
            // (ADR-0003 §3) — never a turn failure.
            Err(reason) => {
                for call in round {
                    self.ran.push(json!({
                        "step": call.node, "failed": true, "reason": reason,
                    }));
                }
                return round.iter().map(|_| Err(reason.clone())).collect();
            }
        };
        answers
            .into_iter()
            .zip(round)
            .map(|(answer, call)| match answer {
                Ok((value, logged)) => {
                    self.ran.push(json!({ "step": call.node, "output": logged }));
                    plan::into(&value)
                }
                Err(reason) => {
                    self.ran.push(json!({
                        "step": call.node, "failed": true, "reason": reason,
                    }));
                    Err(reason)
                }
            })
            .collect()
    }

    fn send(
        &mut self,
        node: &str,
        subject: &str,
        payload: &plan::PlanValue,
    ) -> Result<plan::PlanValue, String> {
        let body = plan::out(payload);
        // THE PAGE IS NOT A STORE. A send to it completes here — nobody reads a send's
        // value, by definition — and the trace carries what the edge must draw. The
        // addresses are resolved against the log, because only the log knows which steps
        // ran; the run's own id belongs to the caller (this fn is given a run, not its
        // address), so the caller composes the final id.
        if subject == UI_SUBJECT {
            let mut entry = json!({ "step": node, "subject": subject, "output": body });
            if let Some(named) = body.get("clear").and_then(Value::as_str) {
                // The rows to drop: named steps the run has shown, in this call or any
                // earlier one — the run's document is what remembers the earlier ones.
                let known = self.rows.iter().any(|row| row == named);
                let ran = self
                    .ran
                    .iter()
                    .any(|past| past.get("step").and_then(Value::as_str) == Some(named));
                let cleared: Vec<Value> = if known || ran {
                    vec![json!({ "step": named })]
                } else {
                    Vec::new()
                };
                entry["clear"] = json!(cleared);
            }
            self.ran.push(entry);
            return Ok(plan::PlanValue::Unit);
        }
        let Some((_, area)) = SUBJECTS.iter().find(|(served, _)| *served == subject) else {
            // A send with no door cannot report itself, so it is refused where it is seen
            // rather than dropped: the program reads the failure and its edges decide.
            let reason = format!("nothing in this deployment serves the subject `{subject}`");
            self.ran.push(json!({ "step": node, "subject": subject, "failed": true, "reason": reason }));
            return Err(reason);
        };
        let scope = self.world.scope(self.door)?;
        let answer = self
            .doors
            .post(&format!("{}/{area}/{scope}", self.store_url), &body)?;
        self.ran.push(json!({ "step": node, "subject": subject, "output": answer }));
        plan::into(&answer)
    }

    fn request(
        &mut self,
        node: &str,
        form: &plan::PlanValue,
        _inputs: &plan::PlanValue,
    ) -> Result<String, String> {
        self.asks += 1;
        // A step that PARKED is in the log too: it fired, and the run has a row a page
        // may now be showing — which is what a later `send … clear` names.
        self.ran.push(json!({
            "step": node, "parked": true, "form": plan::out(form),
        }));
        Ok(format!("{node}#{}", self.asks))
    }

    fn end(&mut self, node: &str, inputs: &plan::PlanValue) -> Result<(), String> {
        let value = plan::out(inputs);
        self.ran.push(json!({ "step": node, "output": value, "terminal": true }));
        self.result = Some(value);
        Ok(())
    }
}

/// What the run is waiting for a PERSON to answer, in the shape a renderer needs: the
/// form as data (the program writes it as a record), and the step it belongs to.
///
/// This is the whole of the engine's opinion about interaction: it says what is missing
/// and where the answer goes. Drawing it is the host's, and so is deciding which of
/// several waiting requests a person sees first.
fn requests(waiting: &[plan::Wait]) -> Vec<Value> {
    waiting
        .iter()
        .map(|wait| {
            json!({
                "step": wait.node,
                "key": wait.key,
                "form": plan::out(&wait.form),
            })
        })
        .collect()
}

/// The run's origin, which is the ONE place `advance` learns which skill a run belongs to
/// — `skill:{scope}/{id}`, the one form this booth writes.
const ORIGIN_PREFIX: &str = "skill:";

/// The run document k10r stores. k10r never reads it, so its shape is this side's; the
/// journal rides inside it as base64 (the store's column is text) and the origin rides
/// beside it, because the journal's inputs are the PROGRAM's — a run does not get to add
/// a field the program never declared.
fn run_doc(origin: &str, journal: &[u8], rows: &[String]) -> String {
    use base64::Engine;
    json!({
        "origin": origin,
        "journal": base64::engine::general_purpose::STANDARD.encode(journal),
        // The steps this run has shown a person something for. The journal holds the
        // same history but reads only through the engine; a page's `clear` names a step
        // that may have fired in an earlier call, so the document keeps the list.
        "rows": rows,
    })
    .to_string()
}

/// The origin and journal a stored run carries.
fn read_run_doc(doc: &str) -> Result<(String, Vec<u8>, Vec<String>), String> {
    use base64::Engine;
    let parsed: Value = serde_json::from_str(doc)
        .map_err(|e| format!("the stored run is not a run document: {e}"))?;
    let origin = parsed
        .get("origin")
        .and_then(Value::as_str)
        .ok_or(
            "the stored run names no origin — a run written by a fold this booth no longer \
             has cannot be advanced, because nothing says which skill it belongs to",
        )?
        .to_string();
    let journal = parsed
        .get("journal")
        .and_then(Value::as_str)
        .ok_or("the stored run carries no journal")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(journal)
        .map_err(|e| format!("the stored run's journal is not base64: {e}"))?;
    let rows = parsed
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok((origin, bytes, rows))
}

/// `start`: a skill's program becomes a run (ADR-0011 §7, ADR-0021).
///
/// The program is VALIDATED before a run exists, and a program with problems is refused
/// whole — `ok: false` plus the problem, nothing written. A run that started from a
/// program the engine already knows is broken would be a half-task the model then has to
/// reason its way out of.
///
/// The snapshot goes to k10r's run table, which stores the engine's document and never
/// reads it: the run's shape belongs to this side.
fn start(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
    walked: &mut Vec<Walked>,
) -> Result<Value, String> {
    let skill_id = args
        .get("skill_id")
        .and_then(Value::as_u64)
        .ok_or("start: `skill_id` is required (the `node_id` resolve_skills answered)")?;
    let scope = world.scope("start")?;
    let skill = doors.get(&format!("{store_url}/skills/{scope}/{skill_id}"))?;
    let text = skill
        .get("steps")
        .and_then(Value::as_str)
        .ok_or("start: the skill answered no `steps`")?;
    let params: std::collections::BTreeMap<String, plan::PlanValue> = match args
        .get("params")
        .and_then(Value::as_object)
    {
        Some(map) => map
            .iter()
            .map(|(name, value)| plan::into(value).map(|v| (name.clone(), v)))
            .collect::<Result<_, _>>()?,
        None => std::collections::BTreeMap::new(),
    };

    // A run IS the skill being used (k10r ADR-0018's counters are about the PROCEDURE, not
    // about which door reached it): the attempt is counted before anything runs, and the
    // success only if the drive came back with no failed entry — `calls > ok` is what a
    // reader looks for.
    touch(doors, store_url, "skills", scope, skill_id, "attempt");
    let (run, ran, result) = {
        let mut host = PlanHost {
            doors,
            world,
            store_url,
            door: "start",
            walked,
            ran: Vec::new(),
            result: None,
            asks: 0,
            rows: Vec::new(),
        };
        match plan::start(text, &mut host, params) {
            Ok(run) => (run, host.ran, host.result),
            Err(why) => return Ok(json!({ "ok": false, "problems": [why] })),
        }
    };
    if !ran.iter().any(|entry| entry.get("failed").is_some()) {
        touch(doors, store_url, "skills", scope, skill_id, "success");
    }

    // The engine issues the run's id: k10r stores what it is handed and never allocates
    // one, because a run is the engine's object, not the corpus's.
    let run_id = next_run_id();
    let rows: Vec<String> = run.waiting.iter().map(|wait| wait.node.clone()).collect();
    let doc = run_doc(&format!("{ORIGIN_PREFIX}{scope}/{skill_id}"), &run.journal, &rows);
    let revision = doors.put(
        &format!("{store_url}/runs/{scope}/{run_id}"),
        &json!({ "doc": doc, "ts_ms": run_id }),
    )?;
    Ok(json!({
        "ok": true,
        "run_id": run_id,
        "graph": run.graph,
        "revision": revision.get("revision").cloned().unwrap_or(Value::Null),
        "ran": ran,
        "result": result.unwrap_or(Value::Null),
        "requests": requests(&run.waiting),
        "complete": run.waiting.is_empty(),
    }))
}

/// The `(scope, skill)` a run's origin spells.
fn origin_of(origin: &str) -> Option<(u64, u64)> {
    let rest = origin.strip_prefix(ORIGIN_PREFIX)?;
    let (scope, skill) = rest.split_once('/')?;
    Some((scope.parse().ok()?, skill.parse().ok()?))
}

/// `advance`: one answer into a run, then whatever it unblocked (ADR-0011 §7, ADR-0021).
///
/// The PROGRAM is re-read rather than trusted from the run: the journal's header carries
/// the graph's fingerprint, and a skill edited mid-run is refused instead of being
/// re-interpreted under the old run — the definition changed, so the run is over as an
/// instance of it.
fn advance_run(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
    walked: &mut Vec<Walked>,
) -> Result<Value, String> {
    let run_id = args
        .get("run_id")
        .and_then(Value::as_u64)
        .ok_or("advance: `run_id` is required (the id `start` answered)")?;
    let step = args
        .get("step")
        .and_then(Value::as_str)
        .ok_or("advance: `step` is required (the step id that finished)")?
        .to_string();
    let output = args.get("output").cloned().unwrap_or(Value::Null);

    // WHICH skill: the RUN says, and only the run. It carries the address it started
    // from, so an advance is possible from anywhere — another device, another day, a page
    // that never saw the starting call. An argument naming the skill would be a second
    // copy of the same fact, and two copies disagree eventually.
    let read_scope = world.scope("advance")?;
    let url = format!("{store_url}/runs/{read_scope}/{run_id}");
    // READ, APPEND, WRITE BACK — conditional on the revision that was read. A run is
    // advanced from more than one place (two devices of one account, a turn and a page),
    // and the log is the whole record: two writers each reading revision N would erase one
    // answer apiece. The store refuses the stale write, and the answer is idempotent — it
    // either lands once or is already there.
    let mut settled: Option<(bool, Vec<Value>, Vec<plan::Wait>)> = None;
    let mut last_error = String::new();
    for _attempt in 0..3 {
        let stored = doors.get(&url)?;
        let doc = stored
            .get("doc")
            .and_then(Value::as_str)
            .ok_or("advance: the run answer carried no document")?;
        let (origin, journal, rows) = read_run_doc(doc)?;
        let (scope, skill_id) = origin_of(&origin).ok_or(
            "advance: this run names no origin — a run started before origins existed \
             cannot be advanced, because nothing says which skill it belongs to",
        )?;
        let skill = doors.get(&format!("{store_url}/skills/{scope}/{skill_id}"))?;
        let text = skill
            .get("steps")
            .and_then(Value::as_str)
            .ok_or("advance: the skill answered no `steps`")?;
        let answer = plan::into(&output)?;
        let (run, ran) = {
            let mut host = PlanHost {
                doors,
                world,
                store_url,
                door: "advance",
                walked,
                ran: Vec::new(),
                result: None,
                asks: 0,
                rows: rows.clone(),
            };
            match plan::resume(text, &journal, &[(step.clone(), answer)], &mut host) {
                Ok(run) => (run, host.ran),
                // An answer nobody is waiting for (a second device answering the same
                // form, a page retrying) is not an error: the run had already heard it.
                Err(why) if why.contains("is not waiting") => {
                    return Ok(json!({ "ok": true, "written": false, "why": why }));
                }
                Err(why) => return Err(format!("advance: {why}")),
            }
        };
        let rev = stored.get("revision").and_then(Value::as_u64).unwrap_or(0) as u32;
        let mut rows = rows;
        for wait in &run.waiting {
            if !rows.contains(&wait.node) {
                rows.push(wait.node.clone());
            }
        }
        let body = json!({ "doc": run_doc(&origin, &run.journal, &rows), "rev": rev });
        match doors.put(&url, &body) {
            Ok(_) => {
                settled = Some((true, ran, run.waiting));
                break;
            }
            // Someone wrote between this read and this write. One more round: the re-read
            // resumes from the journal, so an answer already recorded is not applied twice.
            Err(error) => last_error = error,
        }
    }
    let Some((written, ran, waiting)) = settled else {
        return Err(format!(
            "advance: the run stayed busy across three reads — somebody else is driving it \
             ({last_error})"
        ));
    };
    Ok(json!({
        "ok": true,
        "written": written,
        // What this call's aftermath ran (an answer can unblock steps the engine does
        // itself), each with its own step and answer.
        "ran": ran,
        "requests": requests(&waiting),
        "complete": waiting.is_empty(),
    }))
}

/// What a code row needs before a node is asked to run it: the mount that serves
/// its language, its source, and its arguments checked against the row's own
/// declaration.
///
/// Split out because BOTH doors that run code need exactly this — `invoke_skill`
/// for a skill's step, `run` for a row no skill names — and two doors that
/// disagree about what "ready to run" means is how a script runs with arguments
/// nobody checked, or a language no node serves.
/// The row's language. `prepare` already refused a row without one, so an empty
/// answer here cannot reach a job — it is the same field, read twice rather than
/// threaded through a signature every other caller would have to change.
fn language_of(code: &Value) -> &str {
    code.get("language").and_then(Value::as_str).unwrap_or_default()
}

fn prepare(
    world: &World<'_>,
    code: &Value,
    arguments: &Value,
    who: &str,
    code_id: u64,
) -> Result<(String, String), String> {
    let language = code
        .get("language")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{who}: code row {code_id} answered no `language`"))?;
    let source = code
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{who}: code row {code_id} answered no `source`"))?;

    // Language → mount is a MATCH against the deployment's declaration, not a
    // default: a language no mount serves cannot be called (ADR-0001 §7), and
    // the error names what this deployment does declare.
    let mount = world.mount_for(language).ok_or_else(|| {
        let served: Vec<&str> = world.mounts.iter().map(|(l, _)| l.as_str()).collect();
        format!(
            "{who}: no mount serves `{language}` here (this deployment declares: {})",
            if served.is_empty() {
                "no mounts".to_string()
            } else {
                served.join(", ")
            }
        )
    })?;

    // The code row states what the script takes. Checking here — before a node
    // is asked to run anything — is the difference between a model that learns
    // the contract from one error and a node that fails on a missing key three
    // layers down.
    let parameters = code
        .get("parameters")
        .and_then(Value::as_str)
        .unwrap_or_default();
    check_arguments(parameters, arguments).map_err(|e| format!("{who}: {e}"))?;

    Ok((mount.to_string(), source.to_string()))
}

/// `run`: a code row, on this deployment's node, with no skill in the way.
///
/// A row runs by its id: the row states its language, the language picks the
/// mount, the script rides the call as an argument, and the row's own
/// `parameters` are enforced before a node is asked to run anything.
///
/// The counters differ on purpose: there is no skill row to count, so only the
/// code row records the attempt. Closing bound tasks and the walk stay the same —
/// neither is about which door was used.
/// Run ONE code row on the mount that serves its language — the shared half of
/// `run` and of every `call` step a run drives.
///
/// Returns the script's own answer (a plan step's output) and the answer the
/// MODEL reads (the same, wrapped with what the call closed). Counting, walking
/// and closing are the same work whichever door reached the row.
fn run_one(
    doors: &mut impl Doors,
    world: &World<'_>,
    store_url: &str,
    code_id: u64,
    arguments: &Value,
    who: &str,
    walked: &mut Vec<Walked>,
) -> Result<(Value, Value), String> {
    // The scope is the deployment's, not the caller's: `Facts::scope` answers the
    // same number whoever asks, and only names the tool in its refusal.
    let scope = world.scope(who)?;
    let code = doors.get(&format!("{store_url}/code/{scope}/{code_id}"))?;
    let (mount, source) = prepare(world, &code, arguments, who, code_id)?;

    // A call that never comes back must still be visible (k10r ADR-0018): the
    // attempt is counted before the node is asked to run anything, and the
    // success is the second record — so `calls > ok` is what a reader looks for.
    touch(doors, store_url, "code", scope, code_id, "attempt");
    // One door, one answer: every tool that runs code — `run`, a plan's step —
    // assembles the same one-op job here and nowhere else (ADR-0019 §5).
    // THE RETURN TRIP OF A WAIT (ADR-0019 §6 step 4a): the same step, carrying the
    // journal a parked call handed out and the answers that came back. The program
    // travels again because nothing of the run survived its realm; the mount is the
    // one the deployment declares for this language, as always.
    let resumed = arguments.get("resume");
    let id = format!("gravity-{who}-{code_id}-{}", walked.len());
    let step = crate::job::Step {
        mount: &mount,
        language: language_of(&code),
        source: &source,
        args: arguments,
    };
    let job = match resumed {
        Some(resume) => {
            let journal = resume
                .get("journal")
                .and_then(Value::as_str)
                .ok_or("resume: `journal` is required — it is what the parked call answered with")?;
            let answers = resume.get("answers").cloned().unwrap_or_else(|| json!({}));
            crate::job::resume_step(&id, world.session, &step, journal, &answers)
        }
        None => crate::job::one_turn(&id, world.session, &[step]),
    };
    let value = doors
        .dispatch(job)
        .and_then(|outcome| crate::job::op_value(&outcome, 0));
    if value.is_ok() {
        touch(doors, store_url, "code", scope, code_id, "success");
    }
    let value = value?;

    // Recorded like any other step: "this turn ran this row" is the same fact
    // whichever door reached it, and the composition rule filters singletons.
    walked.push(Walked {
        code_id,
        description: code
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    });
    let answer = close_bound(doors, world, store_url, scope, code_id, value.clone());
    Ok((value, answer))
}

fn run_code(
    doors: &mut impl Doors,
    args: &Value,
    world: &World<'_>,
    store_url: &str,
    walked: &mut Vec<Walked>,
) -> Result<Value, String> {
    let code_id = args
        .get("code_id")
        .and_then(Value::as_u64)
        .ok_or("run: `code_id` is required (the row to run — `read_code` names it)")?;
    let arguments = args.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let (_, answer) = run_one(doors, world, store_url, code_id, &arguments, "run", walked)?;
    Ok(answer)
}

/// Close every open task bound to `code_id`, and say so in the value the model
/// reads. Best effort in the same sense as a counter: the step already ran, and
/// a store that cannot take the move must not turn a success into a failure —
/// it must be VISIBLE instead, so the answer carries the error rather than
/// swallowing it.
fn close_bound(
    doors: &mut impl Doors,
    world: &World<'_>,
    store_url: &str,
    scope: u64,
    code_id: u64,
    value: Value,
) -> Value {
    let Some(task_ids) = world.ends_on.get(&code_id) else {
        return value;
    };
    if task_ids.is_empty() {
        return value;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default();
    let mut closed: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for task_id in task_ids {
        let moved = doors.post(
            &format!("{store_url}/tasks/{scope}/{task_id}/move"),
            &json!({ "state": "done", "ts_ms": now }),
        );
        match moved {
            Ok(_) => closed.push(task_id.clone()),
            Err(error) => errors.push(format!("task {task_id}: {error}")),
        }
    }
    // The step's own document is NEVER edited: it is wrapped, so a caller (or a
    // model reading the transcript) finds the script's answer whole under
    // `result`, and what the call closed beside it. Merging keys into the script's
    // object would be this booth rewriting somebody else's answer.
    let mut out = json!({ "result": value });
    if let Value::Object(map) = &mut out {
        if !closed.is_empty() {
            map.insert("finished_tasks".into(), json!(closed));
        }
        if !errors.is_empty() {
            map.insert("finish_errors".into(), json!(errors));
        }
    }
    out
}

/// One code row this turn walked, in order. The description rides along because
/// the proposal a human reviews shows what each step does, and the walk is the
/// only moment all of them are in hand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Walked {
    pub code_id: u64,
    pub description: String,
}

/// The composition as the store spells it (ADR-0016: the walker names it, since
/// Whether this call should FILE the walk it just extended (k10r ADR-0016 as
/// re-cut): the walk must have GROWN — a retried step leaves the recorder as it
/// was, and filing it again would count one walk twice — and what it grew to
/// must be a composition, two different code rows.
pub fn should_file(before: usize, after: usize, walked: &[Walked]) -> bool {
    after > before && is_composition(walked)
}

/// k10r does not parse `steps`).
pub fn composition_key(walked: &[Walked]) -> String {
    walked
        .iter()
        .map(|step| step.code_id.to_string())
        .collect::<Vec<_>>()
        .join("+")
}

/// The steps document a proposal carries — the same shape a skill's `steps`
/// takes, so promotion copies it into a skill unchanged (k10r ADR-0016).
pub fn steps_json(walked: &[Walked]) -> String {
    Value::Array(
        walked
            .iter()
            .map(|step| json!({ "code_id": step.code_id, "note": step.description }))
            .collect(),
    )
    .to_string()
}

/// Is this walk worth reporting? Two DIFFERENT rows ran in one turn — a single
/// row twice is a retry, not a composition.
pub fn is_composition(walked: &[Walked]) -> bool {
    let mut ids: Vec<u64> = walked.iter().map(|step| step.code_id).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.len() >= 2
}

/// Does `arguments` honour the contract a code row declares in `parameters`?
///
/// The field is TEXT the store never parses (k10r ADR-0012 §2: the producer owns
/// the shape), so the only shape this can check is one the producer DECLARED. A
/// document that declares nothing — `{}`, an empty string, or prose somebody wrote
/// for a human — constrains nothing, and passing it means exactly that: nothing
/// was checked, because nothing was claimed. Inventing a rejection for it would
/// break rows whose author chose description over schema, and the model could do
/// nothing about that either.
///
/// The declared form is a JSON Schema SUBSET, because that is what people already
/// write and a custom format would be one more thing to learn:
///   { "type": "object",
///     "required": ["repo"],
///     "properties": { "repo": {"type": "string"}, "n": {"type": "integer"} },
///     "additionalProperties": false }
fn check_arguments(declared: &str, given: &Value) -> Result<(), String> {
    let text = declared.trim();
    if text.is_empty() {
        return Ok(());
    }
    let Ok(schema) = serde_json::from_str::<Value>(text) else {
        // Prose, not a contract. See the doc comment: silence is the honest
        // answer, and the review belongs on the producer's side.
        return Ok(());
    };
    let Some(object) = schema.as_object() else {
        return Ok(());
    };
    let required = object.get("required").and_then(Value::as_array);
    let properties = object.get("properties").and_then(Value::as_object);
    if required.is_none() && properties.is_none() {
        return Ok(());
    }

    let Some(given) = given.as_object() else {
        return Err(format!(
            "the code row declares parameters, so `arguments` must be an object; the contract is: {text}"
        ));
    };

    if let Some(required) = required {
        let missing: Vec<&str> = required
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| !given.contains_key(*name))
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "`arguments` is missing required {}: {}; the contract is: {text}",
                if missing.len() == 1 { "key" } else { "keys" },
                missing.join(", ")
            ));
        }
    }

    if let Some(properties) = properties {
        for (name, rule) in properties {
            let Some(value) = given.get(name) else {
                continue;
            };
            let wanted = rule.get("type").and_then(type_names).unwrap_or_default();
            if wanted.is_empty() || wanted.iter().any(|kind| is_kind(value, kind)) {
                continue;
            }
            return Err(format!(
                "`arguments.{name}` is {}, and the code row wants {}; the contract is: {text}",
                kind_of(value),
                wanted.join(" or ")
            ));
        }
    }

    if object.get("additionalProperties") == Some(&Value::Bool(false)) {
        let unknown: Vec<&str> = given
            .keys()
            .filter(|name| {
                properties
                    .map(|declared| !declared.contains_key(*name))
                    .unwrap_or(true)
            })
            .map(String::as_str)
            .collect();
        if !unknown.is_empty() {
            return Err(format!(
                "the code row takes no `{}`; the contract is: {text}",
                unknown.join("`, no `")
            ));
        }
    }

    Ok(())
}

/// `"type": "string"` and `"type": ["string", "null"]` are both idiomatic.
fn type_names(value: &Value) -> Option<Vec<&str>> {
    if let Some(name) = value.as_str() {
        return Some(vec![name]);
    }
    value
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn is_kind(value: &Value, kind: &str) -> bool {
    match kind {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        // JSON has no integer, so this is a number that survived the trip
        // whole; a float that arrived as 4.0 is still the integer 4.
        "integer" => value
            .as_f64()
            .is_some_and(|n| n.is_finite() && n.fract() == 0.0),
        "array" => value.is_array(),
        "object" => value.is_object(),
        // An unknown keyword is not a constraint we can honour; it must not
        // become one that rejects valid arguments.
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Every door, recorded: what the call asked of each, and canned answers
    /// keyed by a substring of the URL. Enough to pin WHERE a call goes and
    /// WHAT it carries — the doors' own behaviour is k10r's and the realm's.
    #[derive(Default)]
    struct Recorder {
        posts: Vec<(String, Value)>,
        puts: Vec<(String, Value)>,
        gets: Vec<String>,
        answers: Vec<(String, Value)>,
        /// Jobs handed to the door and how it answered — default: a one-op
        /// outcome saying the step ran.
        dispatches: Vec<Value>,
        dispatch_error: Option<String>,
        dispatch_answer: Option<Value>,
        /// How many writes to refuse before one lands — the race a run's
        /// conditional write is built to survive.
        put_conflicts: usize,
    }

    impl Recorder {
        fn answering(mut self, needle: &str, answer: Value) -> Self {
            self.answers.push((needle.to_string(), answer));
            self
        }

        /// A node that refuses the run — the failure class a task binding must
        /// not paper over.
        fn losing_writes(mut self, conflicts: usize) -> Self {
            self.put_conflicts = conflicts;
            self
        }

        fn refusing_the_door(mut self, reason: &str) -> Self {
            self.dispatch_error = Some(reason.to_string());
            self
        }
    }

    impl Doors for Recorder {
        fn post(&mut self, url: &str, body: &Value) -> Result<Value, String> {
            self.posts.push((url.to_string(), body.clone()));
            Ok(json!({ "posted": true }))
        }

        fn put(&mut self, url: &str, body: &Value) -> Result<Value, String> {
            self.puts.push((url.to_string(), body.clone()));
            if self.put_conflicts > 0 {
                self.put_conflicts -= 1;
                return Err(format!("{url}: HTTP 409: revision conflict"));
            }
            Ok(json!({ "revision": 1 }))
        }

        fn get(&mut self, url: &str) -> Result<Value, String> {
            self.gets.push(url.to_string());
            self.answers
                .iter()
                .find(|(needle, _)| url.contains(needle.as_str()))
                .map(|(_, answer)| answer.clone())
                .ok_or_else(|| format!("{url}: no canned answer"))
        }

        fn dispatch(&mut self, job: Value) -> Result<Value, String> {
            self.dispatches.push(job);
            if let Some(reason) = &self.dispatch_error {
                return Err(reason.clone());
            }
            Ok(self.dispatch_answer.clone().unwrap_or_else(|| {
                json!({ "ops": [{ "op": 0, "result": { "result": "done", "value": { "ran": true } } }] })
            }))
        }
    }

    /// The ordinary case: nothing bound, so nothing closes.
    static NOTHING_BOUND: std::collections::BTreeMap<u64, Vec<String>> =
        std::collections::BTreeMap::new();

    /// A door that does not answer: the job fails, every other door passes
    /// through to the recorder underneath.
    struct Broken(Recorder);

    impl Doors for Broken {
        fn post(&mut self, url: &str, body: &Value) -> Result<Value, String> {
            self.0.post(url, body)
        }
        fn put(&mut self, url: &str, body: &Value) -> Result<Value, String> {
            self.0.put(url, body)
        }
        fn get(&mut self, url: &str) -> Result<Value, String> {
            self.0.get(url)
        }
        fn dispatch(&mut self, _job: Value) -> Result<Value, String> {
            Err("the node did not answer".into())
        }
    }

    fn world<'a>(mounts: &'a [(String, String)], session: &'a str) -> World<'a> {
        World {
            store_url: "http://mem.test/",
            memory_scope: Some(37),
            mounts,
            session,
            channel: Some(7),
            ends_on: &NOTHING_BOUND,
        }
    }

    fn python_mount() -> Vec<(String, String)> {
        vec![("python".to_string(), "runner_py".to_string())]
    }

    #[test]
    fn every_entry_is_an_openai_function_shape() {
        let array = tools_array();
        let entries = array.as_array().expect("an array");
        assert_eq!(entries.len(), specs().len());
        for (entry, spec) in entries.iter().zip(specs()) {
            assert_eq!(entry["type"], "function");
            assert_eq!(entry["function"]["name"], spec.name);
            assert!(
                entry["function"]["description"].as_str().unwrap_or("").len() > 40,
                "a tool without a usable description is a tool the model cannot choose"
            );
            assert_eq!(entry["function"]["parameters"]["type"], "object");
            assert!(entry["function"]["parameters"]["required"].is_array());
        }
    }

    #[test]
    fn an_unlisted_tool_is_refused_by_name() {
        let mounts = python_mount();
        let mut doors = Recorder::default();
        let Err(error) = call(
            &mut doors,
            "task_open",
            &json!({}),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        ) else {
            panic!("an unlisted tool must be refused");
        };
        assert!(error.contains("unknown tool `task_open`"), "{error}");
        assert!(error.contains("recall_memory"), "{error}");
    }


    /// The program k10r hands back as the skill's `steps`: one call, its value wired into
    /// the exit. A plan is a score program (ADR-0021), so an input is an EDGE and the
    /// `end` step is what the run's result is.
    const PLAN: &str = "fetch = call(code: 7, url: \"https://example.invalid/a\")\n\
                        done = end()\n\
                        fetch -> done<body|>\n";

    /// Two entry calls and one exit: both calls are ready in the same phase.
    const TWO_CALLS: &str = "a = call(code: 7, who: \"me\")\n\
                             b = call(code: 8, who: \"you\")\n\
                             done = end()\n\
                             a -> done<va|>\n\
                             b -> done<vb|>\n";

    /// A run's document, made the way the booth makes one: by RUNNING the program. A
    /// journal is the engine's, so a test cannot draw one — and that is the point of the
    /// seam (ADR-0021).
    fn started(program: &str, mounts: &[(String, String)]) -> String {
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": program }))
            .answering(
                "/code/37/7",
                json!({ "language": "python", "source": "fetch()", "description": "fetch it" }),
            )
            .answering(
                "/code/37/8",
                json!({ "language": "python", "source": "b()", "description": "second" }),
            );
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the program started");
        assert_eq!(value["ok"], true, "{value}");
        doors
            .puts
            .first()
            .expect("the run was written")
            .1["doc"]
            .as_str()
            .expect("a document")
            .to_string()
    }

    /// The journal inside a stored run document, decoded — what a reader of the log sees.
    fn journal_of(doc: &str) -> String {
        use base64::Engine;
        let parsed: Value = serde_json::from_str(doc).expect("a run document");
        let text = parsed["journal"].as_str().expect("a journal");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text)
            .expect("base64");
        String::from_utf8_lossy(&bytes).to_string()
    }

    /// A round's calls leave as ONE job (ADR-0019 §5 step 2): the fold resolved both
    /// inputs already, so the two entry steps of a program are two ops in the same
    /// envelope, in the program's order — not two door round-trips.
    #[test]
    fn a_round_goes_out_as_one_job_with_one_op_per_step() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": TWO_CALLS }))
            .answering(
                "/code/37/7",
                json!({ "language": "python", "source": "a()", "description": "first" }),
            )
            .answering(
                "/code/37/8",
                json!({ "language": "python", "source": "b()", "description": "second" }),
            );
        doors.dispatch_answer = Some(json!({
            "ops": [
                { "op": 0, "result": { "result": "done", "value": { "v": 1 } } },
                { "op": 1, "result": { "result": "done", "value": { "v": 2 } } }
            ]
        }));
        let world = world(&mounts, "s-2");

        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world,
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(doors.dispatches.len(), 1, "one round, one job: {:?}", doors.dispatches);
        let ops = doors.dispatches[0]["ops"].as_array().expect("ops");
        assert_eq!(ops.len(), 2, "one op per ready step: {}", doors.dispatches[0]);
        assert_eq!(ops[0]["call"]["args"]["code"], "a()");
        assert_eq!(ops[1]["call"]["args"]["code"], "b()");
        assert_eq!(ops[0]["call"]["args"]["args"], json!({ "who": "me" }));
        assert_eq!(ops[1]["call"]["args"]["args"], json!({ "who": "you" }));

        // Both steps are in the run's log, each with the answer its own op gave.
        let ran: Vec<&Value> = value["ran"]
            .as_array()
            .expect("a trace")
            .iter()
            .filter(|entry| entry["step"] == "a" || entry["step"] == "b")
            .collect();
        assert_eq!(ran.len(), 2, "two calls ran: {value}");
        assert_eq!(ran[0]["step"], "a");
        assert_eq!(ran[0]["output"]["v"], 1);
        assert_eq!(ran[1]["step"], "b");
        assert_eq!(ran[1]["output"]["v"], 2);
    }

    /// A mount that refuses is a failed ATTEMPT in the log, not an aborted drive: the run
    /// still exists, the step's value is `{failed, reason}` (ADR-0003 §3), and the
    /// program's own edges decide what happens next.
    #[test]
    fn a_mount_that_refuses_is_a_failed_attempt_in_the_log() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PLAN }))
            .answering("/code/37/7", json!({ "language": "python", "source": "fetch()" }));
        doors.dispatch_answer = Some(json!({
            "ops": [{ "op": 0, "result": { "result": "failed", "error": "the node did not answer" } }]
        }));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-3"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        let ran = value["ran"].as_array().expect("a trace");
        assert_eq!(ran[0]["step"], "fetch");
        assert_eq!(ran[0]["failed"], true, "{value}");
        assert!(
            ran[0]["reason"].as_str().unwrap().contains("did not answer"),
            "the node's own words travel: {value}"
        );
        // The exit still ran: a refusal is a VALUE, so the edge into `done` carried it.
        assert_eq!(ran[1]["step"], "done", "the exit fired on the failure value: {value}");
        assert_eq!(ran[1]["output"]["body"]["failed"], true, "{value}");
    }

    /// `start` writes ONE snapshot: the run's journal and the origin it came from, and
    /// the whole program runs as far as it can in this call.
    #[test]
    fn start_writes_the_snapshot_and_runs_what_it_can() {
        let mounts = python_mount();
        const PARAMETRISED: &str = "input who: Text\n\
                                    fetch = call(code: 7, by: who)\n\
                                    done = end()\n\
                                    fetch -> done<body|>\n";
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PARAMETRISED }))
            .answering(
                "/code/37/7",
                json!({ "language": "python", "source": "fetch()", "description": "fetch it" }),
            );
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9, "params": { "who": "me" } }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(value["ok"], true, "{value}");
        // The engine drove both steps: the row ran on the mount that serves its language,
        // and the exit took what the edge delivered.
        let ran = value["ran"].as_array().expect("a trace");
        assert_eq!(ran.len(), 2, "the call and the exit: {value}");
        assert_eq!(ran[0]["step"], "fetch");
        assert_eq!(ran[1]["step"], "done");
        assert_eq!(value["complete"], true, "nothing is left waiting: {value}");
        // The snapshot names the program it is an instance of, and the skill it came from.
        let (url, body) = doors.puts.first().expect("the run was written");
        assert!(url.contains("/runs/37/"), "{url}");
        let doc = body["doc"].as_str().expect("a document");
        assert!(doc.contains("\"origin\":\"skill:37/9\""), "{doc}");
        assert_eq!(value["graph"], value["graph"].as_str().expect("a fingerprint"));
        assert_eq!(doc.matches("\"journal\"").count(), 1, "{doc}");
    }

    /// A program that cannot run is refused WHOLE, before a run exists.
    #[test]
    fn start_refuses_a_plan_that_cannot_run_and_writes_nothing() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": "a = call(code: 7)\nb = nope()\nzzz -> b<x|>\n" }));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a bad program is an answer");

        assert_eq!(value["ok"], false, "{value}");
        assert!(
            !value["problems"].as_array().unwrap().is_empty(),
            "the refusal names what is wrong"
        );
        assert!(doors.puts.is_empty(), "nothing was written");
    }

    /// A `send` to the page is not a store's business: it completes here, it POSTs
    /// nothing, and it resolves the step addresses the edge needs — the program said
    /// "the ask is over", not which rows that is.
    #[test]
    fn a_send_to_the_page_completes_here_and_names_the_rows() {
        const UI_PLAN: &str = "ask = request(form: {fields: [{name: \"branch\", type: \"string\"}]})\n\
                               close = send(subject: \"ui\", payload: {clear: \"ask\"})\n\
                               done = end()\n\
                               ask -> close<answer|>\n\
                               close -> done<saw|>\n";
        let mounts = python_mount();
        let run_doc = started(UI_PLAN, &mounts);
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": UI_PLAN }))
            .answering("/runs/37/", json!({ "doc": run_doc, "revision": 1 }));

        let value = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "ask", "output": { "branch": "left" } }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the ask lands");

        assert!(
            doors.posts.is_empty(),
            "a page is not a store: {:?}",
            doors.posts
        );
        let ran = value["ran"].as_array().expect("a walk");
        assert_eq!(ran[0]["step"], "close", "{value}");
        assert_eq!(ran[0]["subject"], "ui", "{value}");
        assert_eq!(
            ran[0]["clear"],
            json!([{ "step": "ask" }]),
            "the rows the page must drop, resolved against the log: {value}"
        );
        assert_eq!(value["complete"], true, "{value}");
    }

    /// `advance` appends one answer, writes the run back, and carries on to whatever the
    /// answer unblocked — and the journal it stores is the run's whole state.
    #[test]
    fn advance_appends_once_and_answers_the_next_ready_set() {
        let mounts = python_mount();
        // A program whose exit waits for a person: start parks on the request.
        const PARKING: &str = "ask = request(form: {fields: [{name: \"body\", type: \"string\"}]})\n\
                               done = call(code: 7)\n\
                               ask -> done<body|>\n";
        let run_doc = started(PARKING, &mounts);
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PARKING }))
            .answering(
                "/code/37/7",
                json!({ "language": "python", "source": "fetch()" }),
            )
            .answering("/runs/37/", json!({ "doc": run_doc, "revision": 1 }));
        let value = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "ask", "output": { "body": "hi" } }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(value["ok"], true, "{value}");
        assert_eq!(value["written"], true);
        assert_eq!(value["complete"], true, "{value}");
        assert_eq!(value["ran"][0]["step"], "done", "the exit ran: {value}");
        let (url, body) = doors.puts.first().expect("the run was written back");
        assert!(url.contains("/runs/37/5"), "{url}");
        assert_eq!(body["rev"], 1, "the write names the revision it read");
        let journal = journal_of(body["doc"].as_str().unwrap());
        assert!(
            journal.contains("ask"),
            "the answered step is in the stored journal: {journal}"
        );
    }

    /// A run is an instance of ONE program: a skill edited after the run started refuses
    /// the advance instead of re-interpreting the old run under a new definition.
    #[test]
    fn advance_refuses_a_run_whose_plan_moved() {
        let mounts = python_mount();
        // A journal that belongs to a different program than the skill now carries.
        let run_doc = started("a = call(code: 7)\n", &mounts);
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PLAN }))
            .answering("/runs/37/", json!({ "doc": run_doc, "revision": 1 }));
        let error = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "fetch" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("the program moved under the run");
        assert!(error.contains("another program"), "{error}");
        assert!(doors.puts.is_empty(), "nothing was written");
    }

    /// A skill written before programs existed says so instead of being guessed at: an
    /// ordered array means "next", a program means "when the inputs resolve".
    #[test]
    fn start_refuses_the_old_ordered_list_with_the_migration() {
        let mounts = python_mount();
        let mut doors = Recorder::default().answering(
            "/skills/37/9",
            json!({ "steps": r#"[{"code_id": 4}]"# }),
        );
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the refusal is an answer");

        assert_eq!(value["ok"], false, "{value}");
        let problems = value["problems"].as_array().expect("problems");
        assert!(
            problems.iter().any(|p| p.as_str().unwrap_or_default().contains("PROGRAM")),
            "the refusal names the migration: {value}"
        );
        assert!(doors.puts.is_empty(), "nothing was written");
    }

    #[test]
    fn find_member_asks_the_directory_and_supervise_joins_the_person_it_found() {
        let alice = json!({
            "member_id": "6f1d3d0e-0000-4000-8000-00000000000a",
            "display_name": "Alice",
            "role": 0
        });
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/members?name=Alice", json!([alice.clone()]))
            .answering("/members?name=Drift%20Check", json!([]));

        let found = call(
            &mut doors,
            "find_member",
            &json!({ "name": "Alice" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the directory answers");
        assert_eq!(found[0]["member_id"], alice["member_id"]);
        // A name can hold a space, and an unescaped one would not reach the door.
        call(
            &mut doors,
            "find_member",
            &json!({ "name": "Drift Check" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a name with a space is escaped, not dropped");
        assert!(
            doors.gets.iter().any(|url| url.ends_with("/members?name=Drift%20Check")),
            "{:?}",
            doors.gets
        );

        call(
            &mut doors,
            "supervise",
            &json!({ "member": "Alice" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a person can be joined");
        let (url, body) = doors.posts.last().expect("one join");
        assert!(url.ends_with("/channels/7/members"), "{url}");
        assert_eq!(body["member_id"], alice["member_id"]);
        assert_eq!(body["role"], 0, "a supervisor is a person: {body}");
        assert_eq!(body["display_name"], "Alice");
    }

    /// Two people can share a name — the store answers both, and the model is told to pick by id.
    /// An agent cannot supervise anything: that is a loop with nobody in it.
    #[test]
    fn supervise_refuses_an_ambiguous_name_and_a_fellow_agent() {
        let mounts = python_mount();
        let mut doors = Recorder::default().answering(
            "/members?name=Alice",
            json!([
                { "member_id": "6f1d3d0e-0000-4000-8000-00000000000a", "display_name": "Alice", "role": 0 },
                { "member_id": "6f1d3d0e-0000-4000-8000-00000000000b", "display_name": "Alice", "role": 0 }
            ]),
        )
        .answering(
            "/members?name=gravity",
            json!([
                { "member_id": "01900000-0000-7000-8000-000000000001", "display_name": "gravity", "role": 1 }
            ]),
        );

        let ambiguous = call(
            &mut doors,
            "supervise",
            &json!({ "member": "Alice" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("two Alices is a question");
        assert!(ambiguous.contains("2 members are `Alice`"), "{ambiguous}");
        assert!(ambiguous.contains("00000000000a"), "the ids are the answer: {ambiguous}");

        let agent = call(
            &mut doors,
            "supervise",
            &json!({ "member": "gravity" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("an agent is not a supervisor");
        assert!(agent.contains("not a person"), "{agent}");
        assert!(doors.posts.is_empty(), "nothing was joined");
    }

    /// SEVERAL supervisors in one call: a line can have more than one person who could act on it,
    /// and asking the model to make N calls to say so would be N round-trips for one decision.
    #[test]
    fn supervise_joins_every_person_it_was_given() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering(
                "/members?name=Alice",
                json!([
                    { "member_id": "6f1d3d0e-0000-4000-8000-00000000000a", "display_name": "Alice", "role": 0 }
                ]),
            )
            .answering(
                "/members?name=Bob",
                json!([
                    { "member_id": "6f1d3d0e-0000-4000-8000-00000000000b", "display_name": "Bob", "role": 0 }
                ]),
            );
        let joined = call(
            &mut doors,
            "supervise",
            &json!({ "member": ["Alice", "Bob"] }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("two people, one call");
        assert_eq!(joined["supervisors"].as_array().map(Vec::len), Some(2), "{joined}");
        let posts: Vec<&Value> = doors.posts.iter().map(|(_, body)| body).collect();
        assert_eq!(posts.len(), 2, "one join per person");
        assert!(posts.iter().all(|body| body["role"] == 0));
    }

    #[test]
    fn the_list_carries_the_tool_faces_names() {
        assert_eq!(
            names(),
            vec![
                "recall_memory",
                "commit_memory",
                "resolve_skills",
                "start",
                "advance",
                "run",
                "create_skill",
                "read_code",
                "write_code",
                "open_task",
                "move_task",
                "list_tasks",
                // The identity doors: who exists, and who ought to see this line.
                "find_member",
                "supervise",
            ]
        );
    }

    /// `run` (and, through `run_one`, every `call` step a run drives): the
    /// attempt is counted BEFORE the node is asked, the success after, and a
    /// failure leaves the count alone — `calls > ok` is the visible difference.
    #[test]
    fn a_row_counts_its_attempt_before_it_runs_and_its_success_after() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/code/37/4", json!({ "language": "python", "source": "print(1)" }));
        call(
            &mut doors,
            "run",
            &json!({ "code_id": 4, "arguments": {} }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the node answered");
        let events: Vec<&Value> = doors
            .posts
            .iter()
            .filter(|(url, _)| url.contains("/code/37/4/touch"))
            .map(|(_, body)| &body["event"])
            .collect();
        assert_eq!(events, vec!["attempt", "success"], "{:?}", doors.posts);

        // The same row, with a node that does not answer: the attempt is still
        // counted, and there is no success beside it.
        let mut broken = Broken(Recorder::default().answering(
            "/code/37/4",
            json!({ "language": "python", "source": "print(1)" }),
        ));
        let error = call(
            &mut broken,
            "run",
            &json!({ "code_id": 4 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("the node did not answer");
        assert!(error.contains("did not answer"), "{error}");
    }

    /// A language no mount serves is refused with what this deployment declares,
    /// and the row's own `parameters` are enforced before a node is asked.
    #[test]
    fn a_row_is_checked_against_the_deployment_and_its_own_parameters() {
        let mounts = vec![("python".to_string(), "runner_py".to_string())];
        let mut doors = Recorder::default().answering(
            "/code/37/5",
            json!({ "language": "ruby", "source": "puts 1" }),
        );
        let error = call(
            &mut doors,
            "run",
            &json!({ "code_id": 5 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("no mount serves ruby");
        assert!(error.contains("no mount serves `ruby`"), "{error}");
        assert!(doors.dispatches.is_empty(), "nothing ran");

        let mut doors = Recorder::default().answering(
            "/code/37/6",
            json!({
                "language": "python",
                "source": "print(1)",
                "parameters": r#"{"type":"object","required":["url"]}"#
            }),
        );
        let error = call(
            &mut doors,
            "run",
            &json!({ "code_id": 6, "arguments": {} }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("`url` is required by the row");
        assert!(error.contains("url"), "{error}");
        assert!(doors.dispatches.is_empty(), "the node was never asked");
    }

    /// A skill is declared with a PLAN, and the declaration is where a plan is
    /// checked: a broken graph is refused while the model still has it in hand,
    /// and the old ordered list is refused by name.
    #[test]
    fn create_skill_holds_the_steps_to_the_plan_form() {
        let mounts = python_mount();
        let mut doors = Recorder::default();
        call(
            &mut doors,
            "create_skill",
            &json!({ "name": "fetch_page", "content": "get a page", "steps": PLAN }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");
        let (url, body) = &doors.posts[0];
        assert_eq!(url, "http://mem.test/skills/37");
        let stored = body["steps"].as_str().expect("steps travel as text");
        assert!(stored.contains("call(code: 7"), "the program was stored: {stored}");

        // An ordered list is not a program: the refusal names the migration.
        let value = call(
            &mut doors,
            "create_skill",
            &json!({ "name": "legacy", "content": "old", "steps": [{"code_id": 4}] }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a refusal is an answer");
        assert_eq!(value["ok"], false, "{value}");
        assert!(
            value["problems"][0].as_str().unwrap_or_default().contains("PROGRAM"),
            "{value}"
        );

        // A program that cannot run is refused with its problems and nothing is sent.
        let before = doors.posts.len();
        let value = call(
            &mut doors,
            "create_skill",
            &json!({ "name": "broken", "content": "x", "steps": "a = call(code: 7)\nzzz -> a<code|>\n" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a refusal is an answer");
        assert_eq!(value["ok"], false, "{value}");
        assert_eq!(doors.posts.len(), before, "nothing reached the store");
    }

    /// A `send` leaves the run through the door its subject names, and a subject
    /// no deployment here serves leaves the step READY — a message that vanished
    /// cannot report that it vanished.
    #[test]
    fn a_send_is_delivered_by_subject_or_left_ready() {
        let mounts = python_mount();
        let delivered = "tell = send(subject: \"memory/fact\", \
                         payload: [[\"alice\", \"person\", {}, \"likes\", {}, \"tea\", \"drink\", {}]])\n\
                         done = end()\n\
                         tell -> done<saw|>\n";
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": delivered }))
            .answering("/memories/37", json!({ "landed": 1 }));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(value["ok"], true, "{value}");
        let ingest = doors
            .posts
            .iter()
            .find(|(url, _)| url.ends_with("/memories/37"))
            .unwrap_or_else(|| panic!("the subject picked the ingest door: {:?}", doors.posts));
        assert_eq!(ingest.1[0][0], "alice", "the payload was the body");
        assert_eq!(value["complete"], true, "the path closed: {value}");

        // A subject with no deliverer: a FAILURE VALUE where the step was, never a
        // message that vanished (ADR-0003 §3) — the program's edges decide what next.
        let undelivered = "tell = send(subject: \"mail/out\", payload: {x: 1})\n\
                           done = end()\n\
                           tell -> done<saw|>\n";
        let mut doors = Recorder::default().answering("/skills/37/9", json!({ "steps": undelivered }));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");
        assert!(
            !doors.posts.iter().any(|(url, _)| url.contains("/memories/")),
            "nothing was delivered: {:?}",
            doors.posts
        );
        assert_eq!(value["ok"], true, "{value}");
        let ran = value["ran"].as_array().expect("a trace");
        assert_eq!(ran[0]["step"], "tell", "{value}");
        assert_eq!(ran[0]["failed"], true, "the send is refused where it is seen: {value}");
        assert!(
            ran[0]["reason"].as_str().unwrap().contains("mail/out"),
            "and the reason names the subject: {value}"
        );
    }

    /// A `request` is what a run waits on a person for: `start` answers it with the
    /// form as data, the inputs as values, and the address `advance` takes — the
    /// engine says what is missing and where the answer goes, and draws nothing.
    #[test]
    fn a_request_step_is_answered_as_a_form_and_an_address() {
        let mounts = python_mount();
        let plan = "ask = request(form: {title: \"Pick a branch\", \
                    fields: [{name: \"branch\", type: \"choice\"}]})\n\
                    done = end()\n\
                    ask -> done<answer|>\n";
        let mut doors = Recorder::default().answering("/skills/37/9", json!({ "steps": plan }));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(value["ok"], true, "{value}");
        let waiting = value["requests"].as_array().expect("a waiting set");
        assert_eq!(waiting.len(), 1, "{value}");
        assert_eq!(waiting[0]["step"], "ask");
        assert_eq!(waiting[0]["form"]["fields"][0]["name"], "branch");
        assert_eq!(waiting[0]["form"]["title"], "Pick a branch");
        assert_eq!(value["complete"], false, "nothing ran: a person has to answer");
    }

    /// A step that fails leaves a RECORD: the run is written with the failure in
    /// its log (so a budget edge can count it and a resumed run knows where it
    /// stopped), and the drive carries on to whatever the plan's fallback says.
    #[test]
    fn a_failed_step_is_recorded_in_the_run_instead_of_aborting_it() {
        let mounts = python_mount();
        let mut doors = Broken(Recorder::default().answering(
            "/skills/37/9",
            json!({ "steps": PLAN }),
        ).answering(
            "/code/37/7",
            json!({ "language": "python", "source": "boom()" }),
        ));
        let value = call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("a failed step is an answer, not a turn failure");

        assert_eq!(value["ok"], true, "{value}");
        let ran = value["ran"].as_array().expect("a trace");
        assert_eq!(ran[0]["failed"], true, "the trace names the failure");
        assert!(
            ran[0]["reason"].as_str().unwrap().contains("did not answer"),
            "with the reason the node gave: {value}"
        );
        // Written anyway: the snapshot is the one thing a failure must not lose.
        let (url, body) = doors.0.puts.first().expect("the run was written");
        assert!(url.contains("/runs/37/"), "{url}");
        let journal = journal_of(body["doc"].as_str().unwrap());
        assert!(journal.contains("did not answer"), "the failure is in the log: {journal}");
    }

    /// Two runs started in the same millisecond are two runs: the id is pushed
    /// forward rather than shared, because k10r's door takes the id it is handed
    /// and the second write would REPLACE the first.
    #[test]
    fn run_ids_are_strictly_increasing() {
        let first = next_run_id();
        let second = next_run_id();
        let third = next_run_id();
        assert!(first < second && second < third, "{first} {second} {third}");
    }

    /// Two writers, one row: a write refused because the revision moved is
    /// re-read and re-applied — the entry is idempotent, so the retry lands once
    /// and nothing is lost.
    #[test]
    fn advance_retries_a_write_the_store_refused() {
        let mounts = python_mount();
        const PARKING: &str = "ask = request(form: {fields: [{name: \"body\", type: \"string\"}]})\n\
                               done = call(code: 7)\n\
                               ask -> done<body|>\n";
        let run_doc = started(PARKING, &mounts);
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PARKING }))
            .answering("/runs/37/", json!({ "doc": run_doc, "revision": 1 }))
            .losing_writes(1);
        let value = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "ask", "output": { "body": "hi" } }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(value["ok"], true, "{value}");
        assert_eq!(value["written"], true, "the answer landed on the retry");
        assert_eq!(doors.puts.len(), 2, "one refused write, one taken");
    }

    /// A run says where it came from, so whoever picks it up later does not need
    /// the skill id the starting model had in hand — and a run that names no
    /// origin is refused rather than guessed at.
    #[test]
    fn advance_finds_its_skill_in_the_run_it_reads() {
        let mounts = python_mount();
        const PARKING: &str = "ask = request(form: {fields: [{name: \"body\", type: \"string\"}]})\n\
                               done = call(code: 7)\n\
                               ask -> done<body|>\n";
        let run_doc = started(PARKING, &mounts);
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PARKING }))
            .answering("/runs/37/", json!({ "doc": run_doc, "revision": 1 }));
        let value = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "ask", "output": { "body": "hi" } }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");
        assert_eq!(value["ok"], true, "{value}");
        assert!(
            doors.gets.iter().any(|url| url.ends_with("/skills/37/9")),
            "the origin named the skill: {:?}",
            doors.gets
        );

        // A run with no origin, and no skill in the args: an answer, not a guess.
        let mut doors = Recorder::default().answering(
            "/runs/37/",
            json!({ "doc": json!({ "journal": "" }).to_string(), "revision": 1 }),
        );
        let error = call(
            &mut doors,
            "advance",
            &json!({ "run_id": 5, "step": "ask" }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect_err("nothing names the skill");
        assert!(error.contains("names no origin"), "{error}");
    }

    /// Starting a run counts on the SKILL: the procedure was used, whichever door
    /// reached it, and a drive with a failed step is not a success.
    #[test]
    fn start_counts_the_skill_before_and_after() {
        let mounts = python_mount();
        let mut doors = Recorder::default()
            .answering("/skills/37/9", json!({ "steps": PLAN }))
            .answering(
                "/code/37/7",
                json!({ "language": "python", "source": "fetch()" }),
            );
        call(
            &mut doors,
            "start",
            &json!({ "skill_id": 9 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");
        let events: Vec<&Value> = doors
            .posts
            .iter()
            .filter(|(url, _)| url.contains("/skills/37/9/touch"))
            .map(|(_, body)| &body["event"])
            .collect();
        assert_eq!(events, vec!["attempt", "success"], "{:?}", doors.posts);
    }

    #[test]
    fn resolve_skills_posts_to_the_skill_door_with_the_scope_in_the_path() {
        let mounts = python_mount();
        let mut doors = Recorder::default();
        call(
            &mut doors,
            "resolve_skills",
            &json!({ "query": "list github issues", "limit": 3 }),
            &world(&mounts, "s-1"),
            &mut Vec::new(),
        )
        .expect("the door answered");

        let (url, body) = &doors.posts[0];
        assert_eq!(
            url, "http://mem.test/skills/37/resolve",
            "a skill is a node in the graph, so the graph's scope addresses it"
        );
        assert_eq!(body["query"], "list github issues");
        assert_eq!(body["limit"], 3);
    }

    #[test]
    fn a_missing_scope_names_the_fact_instead_of_guessing() {
        let mounts = python_mount();
        let mut doors = Recorder::default();
        let world = World {
            store_url: "http://mem.test",
            memory_scope: None,
            mounts: &mounts,
            session: "s-1",
            channel: Some(7),
            ends_on: &Default::default(),
        };
        let Err(error) = call(
            &mut doors,
            "recall_memory",
            &json!({ "query": "x" }),
            &world,
            &mut Vec::new(),
        ) else {
            panic!("a tool with no scope must be refused");
        };
        assert!(error.contains("memory_scope"), "{error}");
    }

    /// ADR-0003 §3: `task --finishes_on--> code`, and the CALL SITE closes it. The
    /// model dispatched the step; nothing about the close is its judgement, and
    /// nothing about it is a round trip the model could have skipped.
    #[test]
    fn a_composition_is_two_different_rows_and_the_wire_shape_is_the_walkers() {
        let one = Walked {
            code_id: 4,
            description: "fetch".to_string(),
        };
        let two = Walked {
            code_id: 7,
            description: "format".to_string(),
        };

        assert!(!is_composition(&[]), "nothing ran");
        assert!(
            !is_composition(&[one.clone(), one.clone()]),
            "one row twice is a retry, not a composition"
        );
        assert!(is_composition(&[one.clone(), two.clone()]), "two rows ran");

        assert_eq!(composition_key(&[one.clone(), two.clone()]), "4+7");
        assert_eq!(
            composition_key(&[two.clone(), one.clone()]),
            "7+4",
            "ORDER is the composition: the reverse is a different run"
        );
        assert_eq!(
            steps_json(&[one, two]),
            r#"[{"code_id":4,"note":"fetch"},{"code_id":7,"note":"format"}]"#,
            "the shape a skill's steps takes, so promotion copies it (k10r ADR-0016)"
        );
    }

    #[test]
    fn create_skill_posts_the_declaration_and_keeps_absent_parts_absent() {
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let value = call(
            &mut doors,
            "create_skill",
            &json!({
                "name": "list-github-issues",
                "title": "List issues",
                "content": "Lists the open issues of a repository.",
                "steps": "fetch = call(code: 4)\ndone = end()\nfetch -> done<body|>\n",
                "preconditions": ["the repo is cloned"],
            }),
            &world,
            &mut Vec::new(),
        )
        .expect("the declaration lands");
        assert_eq!(value["posted"], true);

        let (url, body) = &doors.posts[0];
        assert_eq!(url, "http://mem.test/skills/37", "the scope is the deployment's");
        assert_eq!(body["name"], "list-github-issues");
        let stored = body["steps"].as_str().expect("the program travels as text");
        assert!(
            stored.contains("call(code: 4)"),
            "the step graph travels as the JSON TEXT k10r stores (it parses nothing): {stored}"
        );
        assert_eq!(body["preconditions"], r#"["the repo is cloned"]"#);
        assert!(
            body.get("verification").is_none(),
            "a part the model did not state stays ABSENT — the store merges, \
             so an empty one would erase what a previous declaration filled"
        );
    }

    #[test]
    fn read_code_asks_the_current_version_unless_a_revision_is_named() {
        // The ordinary read is the version `invoke_skill` would run, so the URL
        // must not carry a revision. Naming one asks for that EXACT version —
        // what an older run was given (k10r ADR-0023).
        let mut doors = Recorder {
            answers: vec![(
                "/code/37/4".to_string(),
                json!({ "rev": 2, "language": "python", "source": "print(2)" }),
            )],
            ..Recorder::default()
        };
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let value = call(&mut doors, "read_code", &json!({ "code_id": 4 }), &world, &mut Vec::new())
            .expect("the read lands");
        assert_eq!(value["source"], "print(2)");
        assert_eq!(
            doors.gets,
            vec!["http://mem.test/code/37/4"],
            "no revision in the path = the current version"
        );

        let mut doors = Recorder {
            answers: vec![(
                "/code/37/4/1".to_string(),
                json!({ "rev": 1, "language": "python", "source": "print(1)" }),
            )],
            ..Recorder::default()
        };
        let value = call(
            &mut doors,
            "read_code",
            &json!({ "code_id": 4, "rev": 1 }),
            &world,
            &mut Vec::new(),
        )
        .expect("the version reads");
        assert_eq!(value["rev"], 1);
        assert_eq!(value["source"], "print(1)");
        assert_eq!(doors.gets, vec!["http://mem.test/code/37/4/1"]);
    }

    #[test]
    fn read_code_refuses_a_call_without_a_script_to_read() {
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");
        let err = call(&mut doors, "read_code", &json!({}), &world, &mut Vec::new())
            .expect_err("no id, nothing to read");
        assert!(err.contains("code_id"), "{err}");
        assert!(doors.gets.is_empty(), "nothing was fetched");
    }

    #[test]
    fn write_code_delivers_a_new_script_and_stringifies_its_parameters() {
        // The writing half of execution: a model states a script and its
        // arguments the way it writes naturally (parameters as an OBJECT); the
        // door carries TEXT, so the conversion is this boundary's.
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let value = call(
            &mut doors,
            "write_code",
            &json!({
                "language": "python",
                "source": "print(sum(args[\"n\"]))",
                "description": "sum the numbers",
                "parameters": { "n": "array of integers" },
            }),
            &world,
            &mut Vec::new(),
        )
        .expect("the script lands");
        assert_eq!(value["posted"], true);

        let (url, body) = &doors.posts[0];
        assert_eq!(url, "http://mem.test/code/37", "scoped like every door now");
        assert_eq!(body["language"], "python");
        assert_eq!(body["source"], "print(sum(args[\"n\"]))", "verbatim");
        assert_eq!(
            body["parameters"],
            r#"{"n":"array of integers"}"#,
            "the object travels as the JSON TEXT k10r stores (it parses nothing)"
        );
        assert!(
            body.get("code_id").is_none(),
            "a write with no `code_id` is a NEW script — the store assigns the id"
        );
    }

    #[test]
    fn write_code_revises_in_place_by_naming_the_id() {
        // A correction keeps the address: skills that name this `code_id`, tasks
        // bound to it and its counters all keep pointing at the same script,
        // while the version that ran stays readable (k10r ADR-0023).
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let value = call(
            &mut doors,
            "write_code",
            &json!({ "language": "python", "source": "print(2)", "code_id": 4 }),
            &world,
            &mut Vec::new(),
        )
        .expect("the revision lands");
        assert_eq!(value["posted"], true);

        let (url, body) = &doors.posts[0];
        assert_eq!(url, "http://mem.test/code/37");
        assert_eq!(body["code_id"], 4);
        assert_eq!(body["source"], "print(2)");
    }

    #[test]
    fn write_code_refuses_a_call_it_cannot_carry_out() {
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");
        let err = call(
            &mut doors,
            "write_code",
            &json!({ "source": "print(1)" }),
            &world,
            &mut Vec::new(),
        )
        .expect_err("a script without a language cannot be routed");
        assert!(err.contains("language"), "{err}");

        let err = call(
            &mut doors,
            "write_code",
            &json!({ "language": "python" }),
            &world,
            &mut Vec::new(),
        )
        .expect_err("a language without a body is not code");
        assert!(err.contains("source"), "{err}");
        assert!(doors.posts.is_empty(), "nothing was posted");
    }

    #[test]
    fn create_skill_refuses_what_it_cannot_identify() {
        let mut doors = Recorder::default();
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let unnamed = call(
            &mut doors,
            "create_skill",
            &json!({ "content": "does a thing" }),
            &world,
            &mut Vec::new(),
        );
        assert!(unnamed.unwrap_err().contains("`name` is required"));

        let empty = call(
            &mut doors,
            "create_skill",
            &json!({ "name": "  ", "content": "does a thing" }),
            &world,
            &mut Vec::new(),
        );
        assert!(empty.unwrap_err().contains("`name` is required"));

        let no_body = call(
            &mut doors,
            "create_skill",
            &json!({ "name": "x" }),
            &world,
            &mut Vec::new(),
        );
        assert!(no_body.unwrap_err().contains("`content` is required"));

        assert!(
            doors.posts.is_empty(),
            "nothing reaches the store when the declaration cannot be made"
        );
    }

    /// The door that was missing: a script no skill names. `write_code` could put a
    /// row in the store and nothing could run it, so a model could write a tool it
    /// could never use.
    ///
    /// THE ONLY WAY TO RUN IT IS A JOB (ADR-0019 §5): the row is read directly — no
    /// skill, no step — and goes out as a one-op envelope at the realm's door, with
    /// the mount the row's language picks, the session as the residency key, and the
    /// script as an argument. The answer the tool returns is the op's own value.
    #[test]
    fn run_reaches_the_mount_as_a_one_op_job_without_a_skill_in_the_way() {
        let mut doors = Recorder::default().answering(
            "/code/37/4",
            json!({
                "language": "python",
                "description": "adds",
                "parameters": r#"{"type":"object","properties":{"n":{"type":"array"}}}"#,
                "source": "print(sum(args['n']))",
            }),
        );
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let value = call(
            &mut doors,
            "run",
            &json!({ "code_id": 4, "arguments": { "n": [1, 2, 3] } }),
            &world,
            &mut Vec::new(),
        )
        .expect("the door answered");

        assert_eq!(
            doors.gets,
            vec!["http://mem.test/code/37/4".to_string()],
            "the row is read directly — no skill, no step"
        );
        let job = doors.dispatches.first().expect("one job went out");
        assert_eq!(job["ops"][0]["call"]["executor"], "runner_py/channel-7",
                   "the row's own language chose the mount, the session is the key");
        assert_eq!(job["ops"][0]["call"]["entry"], "execute");
        assert_eq!(job["ops"][0]["call"]["args"]["code"], "print(sum(args['n']))");
        assert_eq!(job["ops"][0]["call"]["args"]["args"]["n"], json!([1, 2, 3]));
        assert_eq!(
            value,
            json!({ "ran": true }),
            "the tool's answer is the op's value, returned exactly as a mount's answer was: {value}"
        );
    }

    /// A door that refuses must not be mistaken for a step that did nothing: the
    /// tool fails and says so, the same way a failing mount does.
    #[test]
    fn a_door_that_refuses_fails_the_run_in_its_own_words() {
        let mut doors = Recorder::default()
            .answering(
                "/code/37/4",
                json!({ "language": "python", "parameters": "{}", "source": "print(1)" }),
            )
            .refusing_the_door("op 0 names booth type `runner_py`, which the job does not declare");
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        let why = call(
            &mut doors,
            "run",
            &json!({ "code_id": 4 }),
            &world,
            &mut Vec::new(),
        )
        .expect_err("the door refused");
        assert!(why.contains("does not declare"), "{why}");
    }

    #[test]
    fn run_counts_the_row_once_and_no_skill() {
        let mut doors = Recorder::default().answering(
            "/code/37/4",
            json!({ "language": "python", "parameters": "{}", "source": "print(1)" }),
        );
        let mounts = python_mount();
        let world = world(&mounts, "channel-7");

        call(
            &mut doors,
            "run",
            &json!({ "code_id": 4 }),
            &world,
            &mut Vec::new(),
        )
        .expect("the row runs");

        let touches: Vec<&(String, Value)> = doors
            .posts
            .iter()
            .filter(|(url, _)| url.ends_with("/touch"))
            .collect();
        assert_eq!(touches.len(), 2, "one row, one attempt and one success");
        assert_eq!(touches[0].0, "http://mem.test/code/37/4/touch");
        assert_eq!(touches[0].1["event"], "attempt");
        assert_eq!(touches[1].1["event"], "success");
    }

    #[test]
    fn run_refuses_a_language_no_mount_serves() {
        let mut doors = Recorder::default().answering(
            "/code/37/4",
            json!({ "language": "steel", "parameters": "{}", "source": "(code)" }),
        );
        let mounts = python_mount();
        let err = call(
            &mut doors,
            "run",
            &json!({ "code_id": 4 }),
            &world(&mounts, "channel-7"),
            &mut Vec::new(),
        )
        .expect_err("nothing serves steel here");
        assert!(err.contains("no mount serves `steel`"), "{err}");
        assert!(err.contains("python"), "the error names what IS declared: {err}");
        assert!(doors.dispatches.is_empty(), "no node was asked to run anything");
    }

    #[test]
    fn run_enforces_the_rows_own_parameters() {
        let schema = r#"{"type":"object","required":["n"],"properties":{"n":{"type":"array"}}}"#;
        let mut doors = Recorder::default().answering(
            "/code/37/4",
            json!({ "language": "python", "parameters": schema, "source": "print(sum(args['n']))" }),
        );
        let mounts = python_mount();
        let err = call(
            &mut doors,
            "run",
            &json!({ "code_id": 4, "arguments": {} }),
            &world(&mounts, "channel-7"),
            &mut Vec::new(),
        )
        .expect_err("the row says `n` is required");
        assert!(err.starts_with("run: "), "{err}");
        assert!(err.contains('n'), "{err}");
        assert!(doors.dispatches.is_empty(), "the refusal happens before the node");
    }

    /// The filing rule (k10r ADR-0016 as re-cut): one report per step that
    /// EXTENDED the walk, and only once the walk is a composition.
    #[test]
    fn a_walk_files_when_it_grows_into_a_composition() {
        let one = vec![
            Walked { code_id: 4, description: "fetch".into() },
        ];
        let two = vec![
            Walked { code_id: 4, description: "fetch".into() },
            Walked { code_id: 7, description: "format".into() },
        ];
        assert!(!should_file(0, 1, &one), "one row is not a composition");
        assert!(should_file(1, 2, &two), "a second DIFFERENT row is");
        assert!(
            !should_file(1, 2, &[
                Walked { code_id: 4, description: "fetch".into() },
                Walked { code_id: 4, description: "fetch".into() },
            ]),
            "the same row twice is a retry, not a composition"
        );
        assert!(
            !should_file(2, 2, &two),
            "a step that did not grow the walk files nothing: the composition \
             was already recorded when it appeared"
        );
    }

    // ---- tasks (k10r ADR-0021) ------------------------------------------

    #[test]
    fn open_task_posts_the_name_and_only_what_was_stated() {
        let mut doors = Recorder::default();
        call(
            &mut doors,
            "open_task",
            &json!({ "name": "ship-the-face-change" }),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(doors.posts.len(), 1);
        assert_eq!(doors.posts[0].0, "http://mem.test/tasks/37");
        assert_eq!(doors.posts[0].1, json!({ "name": "ship-the-face-change" }));

        // Stated parts ride along; absent ones are absent, not null.
        let mut doors = Recorder::default();
        call(
            &mut doors,
            "open_task",
            &json!({ "name": "x", "state": "doing", "next": "read the diff" }),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            doors.posts[0].1,
            json!({ "name": "x", "state": "doing", "next": "read the diff" })
        );
    }

    #[test]
    fn move_task_sends_only_the_move() {
        let mut doors = Recorder::default();
        let task = "0190aaaa-0000-7000-8000-000000000009";
        call(
            &mut doors,
            "move_task",
            &json!({ "task_id": task, "state": "blocked" }),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            doors.posts[0].0,
            format!("http://mem.test/tasks/37/{task}/move")
        );
        assert_eq!(doors.posts[0].1, json!({ "state": "blocked" }));
    }

    #[test]
    fn move_task_with_nothing_to_move_is_refused_before_the_door() {
        let mut doors = Recorder::default();
        let Err(error) = call(
            &mut doors,
            "move_task",
            &json!({ "task_id": "0190aaaa-0000-7000-8000-000000000009" }),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        ) else {
            panic!("a move that names nothing is a mistake, not a no-op");
        };
        assert!(error.contains("send `state`, `next`, or both"), "{error}");
        assert!(doors.posts.is_empty(), "nothing was sent");
    }

    #[test]
    fn list_tasks_asks_for_the_state_it_was_given() {
        let mut doors = Recorder::default().answering("/tasks/37?state=open", json!([]));
        call(
            &mut doors,
            "list_tasks",
            &json!({ "state": "open" }),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(doors.gets, vec!["http://mem.test/tasks/37?state=open"]);

        // No state: every task the scope holds.
        let mut doors = Recorder::default().answering("/tasks/37", json!([]));
        call(
            &mut doors,
            "list_tasks",
            &json!({}),
            &world(&[], "channel-7"),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(doors.gets, vec!["http://mem.test/tasks/37"]);
    }

}