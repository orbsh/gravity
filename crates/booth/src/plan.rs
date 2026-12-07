//! A skill's plan is a score program (ADR-0021): the host side of `score_core::exec`.
//!
//! This booth folds nothing. `Instance::claim` hands out the steps one frame has ready;
//! a step whose op is `call` or `send` is the DEPLOYMENT's to answer (a code row on a
//! node, a thing said), a `request` is a person's (it parks and comes back by token), and
//! every other op is the language's — `None` means "the engine answers it". `submit_values`
//! takes those answers back. What the run wrote is a JOURNAL, and that is also what a
//! resume reads: the run's state is the log, not a document this booth invents.
//!
//! Why the host answers steps instead of sitting in a `Methods` layer: a method table is
//! `Send + Sync` (a phase's steps may run on several threads), and this booth's door is the
//! turn's own, on the turn's thread. `claim` + `submit_values` is the seam for exactly that
//! case — the host holds the run, asks what is ready, and answers in its own place.

use std::collections::BTreeMap;
use std::sync::Arc;

use score_core::ast::Graph;
use score_core::exec::{self, Instance};
use score_core::journal::{self, Record};
use score_core::methods::Answer;
use score_core::value::{self, Value};

/// What a program asks of the deployment — the three host ops a plan may name.
///
/// A trait rather than a struct so the plan's tests can watch it without a node, and so
/// the booth can implement it over whatever door the turn holds.
pub trait Host {
    /// `call(code: N, …)`: run that code row with these inputs and answer what it answered.
    /// The ports other than `code` are the row's own arguments, by name.
    fn call(&mut self, code: u64, args: &Value) -> Result<Value, String>;

    /// `send(subject, payload)`: say a thing as this booth.
    fn send(&mut self, subject: &str, payload: &Value) -> Result<(), String>;

    /// `request(form)`: a step that waits for a person. The key names the wait; it is the
    /// host's own, and the engine stores it without reading it (score ADR-0016).
    fn request(&mut self, form: &Value) -> Result<String, String>;
}

/// A step that fired and is waiting for its answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Wait {
    /// What an answer is given back by.
    pub token: u64,
    /// The node that parked.
    pub node: String,
    /// The host's own name for the wait (`request`'s key).
    pub key: String,
}

/// What one run did and what it left behind.
#[derive(Debug)]
pub struct Run {
    /// The program's identity: the graph's fingerprint, the same number the journal's
    /// header carries. It replaces `plan_hash` — one number, computed by the thing that
    /// owns it (ADR-0021).
    pub graph: u64,
    /// The journal: the run's whole state, binary. This is what a run row stores and what
    /// a resume reads.
    pub journal: Vec<u8>,
    /// One entry per firing, in the order they happened, as the model reads them.
    pub trace: Vec<serde_json::Value>,
    /// Steps still waiting — empty for a run that finished.
    pub waiting: Vec<Wait>,
}

/// Start a run of `text`, answering the deployment's steps through `host`.
pub fn start(
    text: &str,
    host: &mut dyn Host,
    args: BTreeMap<String, Value>,
) -> Result<Run, String> {
    let graph = score_lang::parser::parse(text)?;
    let seed = exec::input_seed(&graph, &args)?;
    let mut wrote: Vec<Record> = Vec::new();
    let mut inst = Instance::new(
        Arc::new(graph.clone()),
        &seed,
        Arc::new(score_core::Methods::std()),
        0,
    )?;
    drive(&mut inst, &graph, host, &mut wrote)?;
    settle(graph, args, inst, wrote)
}

/// Take a run up again from its journal, answering what a person answered.
///
/// The answers are `(token, value)` — the tokens the journal's parks named, which the page
/// carried out and back. A token nobody waits for is refused by the engine, which is what
/// keeps a second answer from silently replacing a first.
pub fn resume(
    text: &str,
    journal: &[u8],
    answers: &[(u64, Value)],
    host: &mut dyn Host,
) -> Result<Run, String> {
    let graph = score_lang::parser::parse(text)?;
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
    for (token, value) in answers {
        inst.answer(*token, value.clone(), false, &mut |r| wrote.push(r.clone()))?;
    }
    drive(&mut inst, &graph, host, &mut wrote)?;
    settle(graph, back.inputs, inst, wrote)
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
        let mut values = Vec::with_capacity(phase.len());
        for step in phase.steps() {
            let answered = match step.op() {
                "call" => Some(Answer::Value(answer_call(step, graph, host)?)),
                "send" => {
                    answer_send(step, host)?;
                    Some(Answer::Value(Value::Unit))
                }
                "request" => Some(Answer::Pending {
                    key: answer_request(step, host)?,
                }),
                // Not the deployment's: the engine evaluates it.
                _ => None,
            };
            values.push(answered);
        }
        inst.submit_values(phase, values, false, &mut sink)?;
    }
}

/// `call(code: N, …)`: the row's number is an argument, everything else is its input.
fn answer_call(
    step: &score_core::exec::Step,
    graph: &Graph,
    host: &mut dyn Host,
) -> Result<Value, String> {
    let code = step
        .inputs()
        .get("code")
        .and_then(|v| match v {
            Value::Int(n) => u64::try_from(*n).ok(),
            _ => None,
        })
        .or_else(|| literal_arg(graph, step.node(), "code"))
        .ok_or_else(|| {
            format!(
                "`{}` names no code row: `call` takes one as `code` (`call(code: 7)`)",
                step.node()
            )
        })?;
    let mut args = BTreeMap::new();
    for (port, value) in step.inputs() {
        if port != "code" {
            args.insert(port.clone(), value.clone());
        }
    }
    host.call(code, &Value::Record(args))
}

/// `send(subject, payload)`: both are ports; `subject` has to be text to be a subject.
fn answer_send(step: &score_core::exec::Step, host: &mut dyn Host) -> Result<(), String> {
    let subject = step
        .inputs()
        .get("subject")
        .and_then(|v| match v {
            Value::Text(t) => Some(t.clone()),
            _ => None,
        })
        .ok_or_else(|| {
            format!(
                "`{}` names no subject: `send` takes one as text (`send(subject: \"ui:x\")`)",
                step.node()
            )
        })?;
    let payload = step
        .inputs()
        .get("payload")
        .cloned()
        .unwrap_or(Value::Unit);
    host.send(&subject, &payload)
}

/// `request(form)`: the form travels as the port, the key comes back from the host.
fn answer_request(step: &score_core::exec::Step, host: &mut dyn Host) -> Result<String, String> {
    let form = step.inputs().get("form").cloned().unwrap_or(Value::Unit);
    host.request(&form)
}

/// A port that was never wired but was written as a literal in the program
/// (`call(code: 7)`): the value is in the graph, not in the step's arrivals.
fn literal_arg(graph: &Graph, node: &str, port: &str) -> Option<u64> {
    match graph.node(node)?.args.get(port)? {
        score_core::ast::Arg::Lit(Value::Int(n)) => u64::try_from(*n).ok(),
        _ => None,
    }
}

/// What the run left: its journal, its firings, and what is waiting.
fn settle(
    graph: Graph,
    args: BTreeMap<String, Value>,
    inst: Instance,
    wrote: Vec<Record>,
) -> Result<Run, String> {
    let finished = inst.run(false, None)?;
    let waiting = finished
        .suspended
        .iter()
        .map(|w| Wait {
            token: w.token,
            node: w.node.clone(),
            key: w.key.clone(),
        })
        .collect();
    let trace = finished
        .entries
        .iter()
        .map(|e| {
            let mut entry = serde_json::Map::new();
            entry.insert("step".to_string(), serde_json::Value::String(e.node.clone()));
            entry.insert("output".to_string(), out(&e.value));
            serde_json::Value::Object(entry)
        })
        .collect();
    Ok(Run {
        graph: graph.fingerprint(),
        journal: journal::write_with(graph.fingerprint(), &args, &wrote),
        trace,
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
        parks: usize,
    }

    impl Host for Fake {
        fn call(&mut self, code: u64, args: &Value) -> Result<Value, String> {
            self.calls.push((code, args.clone()));
            // Ten times the row's number: a value the next step can be seen to carry.
            Ok(Value::Int(code as i64 * 10))
        }

        fn send(&mut self, subject: &str, payload: &Value) -> Result<(), String> {
            self.sends.push((subject.to_string(), payload.clone()));
            Ok(())
        }

        fn request(&mut self, _form: &Value) -> Result<String, String> {
            self.parks += 1;
            Ok(format!("ask-{}", self.parks))
        }
    }

    /// The thing the old fold could not do (ADR-0019 §6, ADR-0021): one step's value
    /// arrives at the next step's port, inside one run, with no job carrying it.
    #[test]
    fn a_second_step_reads_the_first_steps_output() {
        let text = "a = call(code: 1)\nb = call(code: 2)\na -> b<n|>\n";
        let mut host = Fake::default();
        let run = start(text, &mut host, BTreeMap::new()).expect("the program ran");

        assert_eq!(host.calls.len(), 2, "both rows ran: {:?}", host.calls);
        assert_eq!(host.calls[0].0, 1);
        assert_eq!(host.calls[0].1, Value::Record(BTreeMap::new()), "the first row takes no input");
        assert_eq!(host.calls[1].0, 2);
        assert_eq!(
            host.calls[1].1,
            Value::Record(BTreeMap::from([("n".to_string(), Value::Int(10))])),
            "the first row's value travelled to the second row's port"
        );
        assert!(run.waiting.is_empty(), "nothing is left waiting");
        assert!(!run.journal.is_empty(), "the run left a journal");
        assert_eq!(run.graph, score_lang::parser::parse(text).unwrap().fingerprint());
    }

    /// A `request` parks the run rather than failing it, and the answer comes back by the
    /// token the journal named — with the program travelling again, because nothing of the
    /// run survives except the log.
    #[test]
    fn a_request_parks_and_the_answer_comes_back_by_token() {
        let text = "q = request(form: \"which branch?\")\nr = call(code: 3)\nq -> r<answer|>\n";
        let mut host = Fake::default();
        let parked = start(text, &mut host, BTreeMap::new()).expect("the program started");

        assert_eq!(parked.waiting.len(), 1, "one step is waiting: {:?}", parked.waiting);
        assert_eq!(parked.waiting[0].node, "q");
        assert_eq!(parked.waiting[0].key, "ask-1");
        assert!(host.calls.is_empty(), "the row waits for the answer");

        let token = parked.waiting[0].token;
        let resumed = resume(text, &parked.journal, &[(token, Value::Int(5))], &mut host)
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
}
