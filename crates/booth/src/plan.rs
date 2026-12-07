//! A skill's plan is a score program (ADR-0021): the host side of `score_core::exec`.
//!
//! This booth folds nothing. `Instance::claim` hands out the steps one frame has ready; a
//! step whose op is `call`, `send`, `request` or `end` is the DEPLOYMENT's to answer (a code
//! row on a node, a thing said, a person asked, the run's result taken), and every other op
//! is the language's — `None` means "the engine answers it". `submit_values` takes those
//! answers back. What the run wrote is a JOURNAL, and that is also what a resume reads: the
//! run's state is the log, not a document this booth invents.
//!
//! Why the host answers steps instead of sitting in a `Methods` layer: a method table is
//! `Send + Sync` (a phase's steps may run on several threads), and this booth's door is the
//! turn's own, on the turn's thread. `claim` + `submit_values` is the seam for exactly that
//! case — the host holds the run, asks what is ready, and answers in its own place.
//!
//! A phase's calls go out as ONE batch: the fold has already resolved every input of that
//! phase, so it carries no data edges and one job can carry all of its operations
//! (ADR-0019 §2). The host is handed the batch and answers it in order.

use std::collections::BTreeMap;
use std::sync::Arc;

use score_core::ast::Graph;
use score_core::exec::{self, Instance};
use score_core::journal::{self, Record};
use score_core::methods::Answer;
use score_core::value::{self, Value};

/// The language's value, re-exported so a host answers in the same currency the program
/// speaks without naming the crate it came from.
pub use score_core::value::Value as PlanValue;

/// One `call` step, as a host that runs code rows reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The node that asked.
    pub node: String,
    /// The code row, from the program's `call(code: N)`.
    pub code: u64,
    /// The node's other ports, by name — the row's arguments.
    pub args: Value,
}

/// What a program asks of the deployment — the four host ops a plan may name.
///
/// A trait rather than a struct so the plan's tests can watch it without a node, and so
/// the booth can implement it over whatever door the turn holds.
pub trait Host {
    /// `call(code: N, …)`: run those rows and answer what they answered, one entry per
    /// call, in the order given. A failed ATTEMPT is `Err`, and the program sees it as the
    /// value `{failed: true, reason}` — a failure is a value (ADR-0003 §3), so the plan's
    /// own fallback edge decides what happens next.
    fn call(&mut self, round: &[Call]) -> Vec<Result<Value, String>>;

    /// `send(subject, payload)`: say a thing as this booth, and answer what the door did.
    /// The node comes along because a host's log names the step it acted for.
    fn send(&mut self, node: &str, subject: &str, payload: &Value) -> Result<Value, String>;

    /// `request(form)`: a step that waits for a person. The key names the wait; it is the
    /// host's own, and the engine stores it without reading it (score ADR-0016).
    fn request(&mut self, node: &str, form: &Value, inputs: &Value) -> Result<String, String>;

    /// `end(…)`: the run reached its result. The host keeps what it was given; nothing
    /// happens, because a result is data, not an effect.
    fn end(&mut self, node: &str, inputs: &Value) -> Result<(), String>;
}

/// A step that fired and is waiting for its answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Wait {
    /// The node that parked.
    pub node: String,
    /// The host's own name for the wait (`request`'s key).
    pub key: String,
    /// What the person is asked, and what the step was given beside it.
    pub form: Value,
    pub inputs: Value,
}

/// What one run did and what it left behind.
#[derive(Debug)]
pub struct Run {
    /// The program's identity: the graph's fingerprint in hex, sixteen digits. It replaces
    /// `plan_hash` — one number, computed by the thing that owns it (ADR-0021).
    pub graph: String,
    /// The journal: the run's whole state, binary. This is what a run row stores (base64)
    /// and what a resume reads.
    pub journal: Vec<u8>,
    /// Steps still waiting — empty for a run that finished.
    pub waiting: Vec<Wait>,
}

/// Start a run of `text`, answering the deployment's steps through `host`.
pub fn start(
    text: &str,
    host: &mut dyn Host,
    args: BTreeMap<String, Value>,
) -> Result<Run, String> {
    let (graph, parked) = program(text)?;
    let seed = exec::input_seed(&graph, &args)?;
    let mut wrote: Vec<Record> = Vec::new();
    let mut inst = Instance::new(
        Arc::new(graph.clone()),
        &seed,
        Arc::new(score_core::Methods::std()),
        0,
    )?;
    drive(&mut inst, &graph, host, &mut wrote)?;
    settle(graph, args, inst, wrote, parked)
}

/// Take a run up again from its journal, answering what a person answered.
///
/// An answer names the NODE that asked, not the token: the token is the engine's and a page
/// never sees one it did not learn from us — the journal's parks are matched to the nodes
/// they belong to here, which is also what makes an answer from a second device (a page
/// that never saw the starting call) an ordinary case.
pub fn resume(
    text: &str,
    journal: &[u8],
    answers: &[(String, Value)],
    host: &mut dyn Host,
) -> Result<Run, String> {
    let (graph, parked) = program(text)?;
    let back = journal::read(journal)?;
    if let Some(fingerprint) = back.graph {
        if fingerprint != graph.fingerprint() {
            return Err(format!(
                "the journal belongs to another program ({} here, {} in it) — the program \
                 changed, so the run is not an instance of it",
                graph.fingerprint(),
                fingerprint
            ));
        }
    }
    let seed = exec::input_seed(&graph, &back.inputs)?;
    let mut wrote: Vec<Record> = Vec::new();
    let mut inst = exec::resume_instance(
        &graph,
        &back.records,
        &seed,
        0,
        &score_core::Methods::std(),
    )?;
    for (node, value) in answers {
        let token = inst
            .suspended()
            .iter()
            .find(|wait| &wait.node == node)
            .map(|wait| wait.token)
            .ok_or_else(|| {
                format!("`{node}` is not waiting: nothing in this run parked on that step")
            })?;
        inst.answer(token, value.clone(), false, &mut |r| wrote.push(r.clone()))?;
    }
    drive(&mut inst, &graph, host, &mut wrote)?;
    settle(graph, back.inputs, inst, wrote, parked)
}

/// Whether `text` is a program this booth could run — the check a skill's declaration
/// makes while the model still has the shape in hand, rather than leaving it to whoever
/// tries to use it later.
pub fn check(text: &str) -> Result<(), String> {
    program(text).map(|_| ())
}

/// The program's graph, and where each node's `request` form is written (the form is the
/// node's own literal, and the journal does not carry it — a park records the key, not what
/// the person was asked).
fn program(text: &str) -> Result<(Graph, BTreeMap<String, Value>), String> {
    // A skill written before programs existed carries an ORDERED ARRAY of steps. The two
    // shapes mean different things (an array says "next", a program says "when the inputs
    // resolve"), so the refusal names the migration instead of performing it.
    if text.trim_start().starts_with('[') {
        return Err(
            "the steps are an ordered ARRAY of the old fold — a plan is a PROGRAM now, where a              step is a line (`a = call(code: 7)`) and its inputs are edges (`a -> b<n|>`).              Re-declare the skill as a program; there is no conversion, because an array says              \"next\" and a program says \"when the inputs resolve\""
                .to_string(),
        );
    }
    let graph = score_lang::parser::parse(text)?;
    score_core::validate::validate(&graph)?;
    let mut parked = BTreeMap::new();
    for node in &graph.nodes {
        if node.op == "request" {
            if let Some(score_core::ast::Arg::Lit(form)) = node.args.get("form") {
                parked.insert(node.name.clone(), form.clone());
            }
        }
    }
    Ok((graph, parked))
}

/// The loop: claim what is ready, answer the deployment's steps, give the rest back to the
/// engine, commit. It ends when a frame has nothing ready — the engine says `None`.
fn drive(
    inst: &mut Instance,
    graph: &Graph,
    host: &mut dyn Host,
    wrote: &mut Vec<Record>,
) -> Result<(), String> {
    loop {
        let mut sink = |r: &Record| wrote.push(r.clone());
        let Some(phase) = inst.claim(&mut sink)? else {
            return Ok(());
        };
        // The phase's calls go to the door as one round, then their answers are handed
        // back in the order the steps came in.
        let mut round: Vec<Call> = Vec::new();
        for step in phase.steps() {
            if step.op() == "call" {
                round.push(call_of(step, graph)?);
            }
        }
        let mut attempts: std::vec::IntoIter<Result<Value, String>> = if round.is_empty() {
            Vec::new().into_iter()
        } else {
            let answered = host.call(&round);
            if answered.len() != round.len() {
                return Err(format!(
                    "the host answered {} calls of {} — every call needs an answer, a failure \
                     included",
                    answered.len(),
                    round.len()
                ));
            }
            answered.into_iter()
        };
        let mut values = Vec::with_capacity(phase.len());
        for step in phase.steps() {
            let answer = match step.op() {
                "call" => {
                    let attempt = attempts
                        .next()
                        .ok_or_else(|| format!("`{}` came without its answer", step.node()))?;
                    Some(Answer::Value(match attempt {
                        Ok(value) => value,
                        Err(reason) => failure(&reason),
                    }))
                }
                "send" => {
                    let subject = text_port(step, "subject").ok_or_else(|| {
                        format!(
                            "`{}` names no subject: `send` takes one as text \
                             (`send(subject: \"ui\")`)",
                            step.node()
                        )
                    })?;
                    let payload = step
                        .inputs()
                        .get("payload")
                        .cloned()
                        .unwrap_or(Value::Unit);
                    let said = host
                        .send(step.node(), &subject, &payload)
                        .unwrap_or_else(|reason| failure(&reason));
                    Some(Answer::Value(said))
                }
                "request" => {
                    let form = step.inputs().get("form").cloned().unwrap_or(Value::Unit);
                    let inputs = Value::Record(step.inputs().clone());
                    Some(Answer::Pending {
                        key: host.request(step.node(), &form, &inputs)?,
                    })
                }
                "end" => {
                    host.end(step.node(), &Value::Record(step.inputs().clone()))?;
                    Some(Answer::Value(Value::Unit))
                }
                // Not the deployment's: the engine evaluates it.
                _ => None,
            };
            values.push(answer);
        }
        inst.submit_values(phase, values, false, &mut sink)?;
    }
}

/// One `call` step: the row's number is `code`, every other port is its argument.
fn call_of(step: &score_core::exec::Step, graph: &Graph) -> Result<Call, String> {
    let code = step
        .inputs()
        .get("code")
        .and_then(int)
        .or_else(|| literal(graph, step.node(), "code"))
        .ok_or_else(|| {
            format!(
                "`{}` names no code row: `call` takes one as `code` (`call(code: 7)`)",
                step.node()
            )
        })?;
    let mut args = step.inputs().clone();
    args.remove("code");
    Ok(Call {
        node: step.node().to_string(),
        code,
        args: Value::Record(args),
    })
}

/// The subject a `send` names, if it names a text one.
fn text_port(step: &score_core::exec::Step, port: &str) -> Option<String> {
    match step.inputs().get(port) {
        Some(Value::Text(text)) => Some(text.clone()),
        _ => None,
    }
}

fn int(value: &Value) -> Option<u64> {
    match value {
        Value::Int(n) => u64::try_from(*n).ok(),
        _ => None,
    }
}

/// A port written as a literal in the program rather than wired: the value is in the graph,
/// not among the step's arrivals.
fn literal(graph: &Graph, node: &str, port: &str) -> Option<u64> {
    match graph.node(node)?.args.get(port)? {
        score_core::ast::Arg::Lit(Value::Int(n)) => u64::try_from(*n).ok(),
        _ => None,
    }
}

/// What a program sees when a host step failed: a value, because the plan's own edges decide
/// what a failure means (ADR-0003 §3).
fn failure(reason: &str) -> Value {
    Value::Record(BTreeMap::from([
        ("failed".to_string(), Value::Bool(true)),
        ("reason".to_string(), Value::Text(reason.to_string())),
    ]))
}

/// What the run left: its journal and what is still waiting.
fn settle(
    graph: Graph,
    args: BTreeMap<String, Value>,
    inst: Instance,
    wrote: Vec<Record>,
    parked: BTreeMap<String, Value>,
) -> Result<Run, String> {
    let finished = inst.run(false, None)?;
    let waiting = finished
        .suspended
        .iter()
        .map(|w| Wait {
            node: w.node.clone(),
            key: w.key.clone(),
            form: parked.get(&w.node).cloned().unwrap_or(Value::Unit),
            // What the parked step was given beside its form: the journal has the ports,
            // but a caller reads them from the trace it drove — this is the form's neighbour
            // and not a second copy of the run's state.
            inputs: Value::Unit,
        })
        .collect();
    Ok(Run {
        graph: format!("{:016x}", graph.fingerprint()),
        journal: journal::write_with(graph.fingerprint(), &args, &wrote),
        waiting,
    })
}

/// A score value as JSON text. The two languages do not share a value type, and the text is
/// the one canonical form between them (`Value::to_json` / `value::from_json`).
pub fn out(value: &Value) -> serde_json::Value {
    serde_json::from_str(&value.to_json()).unwrap_or(serde_json::Value::Null)
}

/// JSON as a score value — the way back for an argument a host hands in.
pub fn into(value: &serde_json::Value) -> Result<Value, String> {
    value::from_json(&value.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A deployment that answers without a node: what the plan asked for, and what it says.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(u64, Value)>,
        sends: Vec<(String, Value)>,
        ends: Vec<Value>,
        parks: usize,
    }

    impl Host for Fake {
        fn call(&mut self, round: &[Call]) -> Vec<Result<Value, String>> {
            round
                .iter()
                .map(|call| {
                    self.calls.push((call.code, call.args.clone()));
                    // Ten times the row's number: a value the next step can be seen to carry.
                    Ok(Value::Int(call.code as i64 * 10))
                })
                .collect()
        }

        fn send(&mut self, _node: &str, subject: &str, payload: &Value) -> Result<Value, String> {
            self.sends.push((subject.to_string(), payload.clone()));
            Ok(Value::Bool(true))
        }

        fn request(&mut self, _node: &str, _form: &Value, _inputs: &Value) -> Result<String, String> {
            self.parks += 1;
            Ok(format!("ask-{}", self.parks))
        }

        fn end(&mut self, _node: &str, inputs: &Value) -> Result<(), String> {
            self.ends.push(inputs.clone());
            Ok(())
        }
    }

    /// The thing the old fold could not do (ADR-0019 §6, ADR-0021): one step's value arrives
    /// at the next step's port, inside one run, with no job carrying it.
    #[test]
    fn a_second_step_reads_the_first_steps_output() {
        let text = "a = call(code: 1)\nb = call(code: 2)\na -> b<n|>\n";
        let mut host = Fake::default();
        let run = start(text, &mut host, BTreeMap::new()).expect("the program ran");

        assert_eq!(host.calls.len(), 2, "both rows ran: {:?}", host.calls);
        assert_eq!(host.calls[0].0, 1);
        assert_eq!(
            host.calls[0].1,
            Value::Record(BTreeMap::new()),
            "the first row takes no input"
        );
        assert_eq!(host.calls[1].0, 2);
        assert_eq!(
            host.calls[1].1,
            Value::Record(BTreeMap::from([("n".to_string(), Value::Int(10))])),
            "the first row's value travelled to the second row's port"
        );
        assert!(run.waiting.is_empty(), "nothing is left waiting");
        assert!(!run.journal.is_empty(), "the run left a journal");
        assert_eq!(
            run.graph,
            format!("{:016x}", score_lang::parser::parse(text).unwrap().fingerprint())
        );
    }

    /// A `request` parks the run rather than failing it, and the answer comes back by the
    /// NODE that asked — with the program travelling again, because nothing of the run
    /// survives except its log.
    #[test]
    fn a_request_parks_and_the_answer_comes_back_by_its_node() {
        let text = "q = request(form: {fields: []})\nr = call(code: 3)\nq -> r<answer|>\n";
        let mut host = Fake::default();
        let parked = start(text, &mut host, BTreeMap::new()).expect("the program started");

        assert_eq!(parked.waiting.len(), 1, "one step is waiting: {:?}", parked.waiting);
        assert_eq!(parked.waiting[0].node, "q");
        assert_eq!(parked.waiting[0].key, "ask-1");
        assert!(host.calls.is_empty(), "the row waits for the answer");

        let resumed = resume(text, &parked.journal, &[("q".to_string(), Value::Int(5))], &mut host)
            .expect("the answer resumed the run");

        assert_eq!(host.calls.len(), 1, "the row ran after the answer");
        assert_eq!(
            host.calls[0].1,
            Value::Record(BTreeMap::from([("answer".to_string(), Value::Int(5))])),
            "the person's answer reached the row's port"
        );
        assert!(resumed.waiting.is_empty(), "the run finished");
    }

    /// A run is not an instance of a program that changed under it.
    #[test]
    fn a_journal_of_another_program_is_refused() {
        let first = "a = call(code: 1)\n";
        let mut host = Fake::default();
        let run = start(first, &mut host, BTreeMap::new()).expect("ran");

        let why = resume("a = call(code: 2)\n", &run.journal, &[], &mut host)
            .expect_err("the fingerprint does not match");
        assert!(why.contains("another program"), "{why}");
    }

    /// `end` names the run's result, and the program is not finished until it fires.
    #[test]
    fn an_end_step_hands_the_run_its_result() {
        let text = "a = call(code: 4)\ne = end()\na -> e<value|>\n";
        let mut host = Fake::default();
        start(text, &mut host, BTreeMap::new()).expect("the program ran");

        assert_eq!(
            host.ends,
            vec![Value::Record(BTreeMap::from([(
                "value".to_string(),
                Value::Int(40)
            )]))],
            "the run's result is what the end step was given"
        );
    }
}