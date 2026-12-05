//! A turn's work as a Job (gravity ADR-0019, aura ADR-0056).
//!
//! The envelope is effector's (ADR-0005): an idempotency id, the ops in order,
//! and nothing about what may run before what — ORDER IS THE DEPENDENCY. This
//! module only shapes it; the realm's door does the judging (declarations, op
//! targets, `needs`) and the running, and this booth reads the outcome.
//!
//! A step is a CALL to a mount, and the mount is a deployment artifact: its
//! source is the runner, its entry is `execute` by convention, and the operation
//! script is an ARGUMENT (`args.code`) — ADR-0002's ruling, unchanged here. That
//! is why an op carries an empty `code` reference: a local body's code is data
//! the runner receives, and content addressing (ADR-0027) is for code that
//! crosses to another node, which is the remote path's business, not this one's.

use serde_json::{json, Value};

/// One step, already resolved against the deployment: which mount serves it,
/// what language it is, its text, and what it receives.
pub struct Step<'a> {
    pub mount: &'a str,
    pub language: &'a str,
    pub source: &'a str,
    pub args: &'a Value,
}

/// Assemble the envelope for one turn.
///
/// `session` is the residency key the ops run under (ADR-0001 §6): the caller
/// chooses it, and gravity chooses the conversation — a script's state survives
/// the turns of one conversation and nothing else.
///
/// `booth` is deliberately ABSENT: the door fills it from the caller's instance,
/// and a job that names its own submitting booth would be naming someone else's
/// state as the place its results land.
pub fn one_turn(id: &str, session: &str, steps: &[Step<'_>]) -> Value {
    let ops: Vec<Value> = steps
        .iter()
        .enumerate()
        .map(|(index, step)| op(index, session, step, step.args))
        .collect();
    json!({ "id": id, "ops": ops })
}

/// The return trip of a wait: the same step, the same mount, the same script — with
/// the journal a parked call handed out and the answers that came back, instead of
/// the arguments the step started with.
///
/// The script has to travel again because nothing of the run survived its realm
/// (aura ADR-0051 destroys it): the carrier replays the journal into a fresh carrier
/// and drives on, so the program is an input of the resume, not a leftover. The
/// answers are keyed by the tokens the parked value named.
pub fn resume_step(
    id: &str,
    session: &str,
    step: &Step<'_>,
    journal: &str,
    answers: &Value,
) -> Value {
    let args = json!({ "resume": { "journal": journal, "answers": answers } });
    json!({ "id": id, "ops": [op(0, session, step, &args)] })
}

/// One op's envelope: the mount, the entry by convention, and the script as an
/// argument (`args.code`), with whatever this op receives in `args.args`.
fn op(index: usize, session: &str, step: &Step<'_>, args: &Value) -> Value {
    json!({
        "call": {
            // The op's identity in the outcome: position plus a stable label,
            // because an `Op` carries no name of its own.
            "call_id": format!("step-{index}"),
            // `type/key`: the mount's type, and the session as the key.
            "executor": format!("{}/{}", step.mount, session),
            "entry": "execute",
            "language": step.language,
            "args": { "code": step.source, "args": args },
            // Local execution: the program travels as an argument to a runner
            // that is already registered (see the module note).
            "code": { "url": "", "sha256": "" }
        }
    })
}

/// What an op's outcome says happened — the value the script answered, or the
/// failure in the realm's own words.
///
/// The outcome is the door's document, not this booth's: it carries one entry
/// per op with `{ "result": "done" | "failed" | …, "value" | "error": … }`.
pub fn op_value(outcome: &Value, index: usize) -> Result<Value, String> {
    let ops = outcome
        .get("ops")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("the door answered no ops: {outcome}"))?;
    let op = ops
        .get(index)
        .ok_or_else(|| format!("the door answered {} ops, and step {index} was asked for", ops.len()))?;
    match op.get("result").and_then(|r| r.get("result")).and_then(Value::as_str) {
        Some("done") => Ok(op
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null)),
        Some(other) => Err(format!(
            "step {index} ended `{other}`: {}",
            op.get("result")
                .and_then(|r| r.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("the door named no reason")
        )),
        None => Err(format!("step {index} has no result: {op}")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn args(v: Value) -> Value {
        v
    }

    #[test]
    fn order_is_the_dependency_and_the_envelope_says_nothing_else() {
        let a = args(json!({ "q": 1 }));
        let b = args(json!({ "q": 2 }));
        let job = one_turn(
            "turn-1",
            "conv-9",
            &[
                Step { mount: "nu", language: "nu", source: "1", args: &a },
                Step { mount: "py", language: "python", source: "2", args: &b },
            ],
        );
        let ops = job["ops"].as_array().expect("ops");
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0]["call"]["call_id"], "step-0");
        assert_eq!(ops[1]["call"]["call_id"], "step-1");
        for (op, mount) in ops.iter().zip(["nu", "py"]) {
            assert_eq!(op["call"]["executor"], format!("{mount}/conv-9"));
            assert_eq!(op["call"]["entry"], "execute");
        }
        assert!(job.get("edges").is_none(), "an envelope has no edge list");
        assert!(
            job.get("booth").is_none(),
            "the door fills the submitting booth; a job that names it is naming someone else"
        );
    }

    #[test]
    fn the_program_travels_as_an_argument_to_the_runner() {
        let a = args(json!({}));
        let job = one_turn(
            "turn-2",
            "s",
            &[Step { mount: "nu", language: "nu", source: "print 1", args: &a }],
        );
        let call = &job["ops"][0]["call"];
        assert_eq!(call["args"]["code"], "print 1");
        assert_eq!(call["args"]["args"], json!({}));
        assert_eq!(
            call["code"],
            json!({ "url": "", "sha256": "" }),
            "a local body's code is data, not an address"
        );
    }

    #[test]
    fn an_outcome_is_read_as_the_value_the_step_answered() {
        let done = json!({
            "ops": [{ "op": 0, "result": { "result": "done", "value": { "n": 7 } } }]
        });
        assert_eq!(op_value(&done, 0).unwrap(), json!({ "n": 7 }));

        let failed = json!({
            "ops": [{ "op": 0, "result": { "result": "failed", "error": "no such mount" } }]
        });
        let why = op_value(&failed, 0).unwrap_err();
        assert!(why.contains("failed"), "{why}");
        assert!(why.contains("no such mount"), "the reason travels: {why}");

        let short = json!({ "ops": [] });
        let why = op_value(&short, 0).unwrap_err();
        assert!(why.contains("0 ops"), "{why}");
    }

    /// The return trip is the same op with the run in its arguments: a resume that
    /// named a different mount or dropped the script would be a different step.
    #[test]
    fn a_resume_is_the_same_step_carrying_the_journal_and_the_answers() {
        let step = Step {
            mount: "score",
            language: "score",
            source: "a = ask(q: \"who?\")",
            args: &json!({ "n": 1 }),
        };
        let job = resume_step("job-1", "channel-3", &step, "AQID", &json!({ "1": 42 }));

        assert_eq!(job["id"], "job-1");
        let call = &job["ops"][0]["call"];
        assert_eq!(call["executor"], "score/channel-3");
        assert_eq!(call["entry"], "execute");
        assert_eq!(call["language"], "score");
        assert_eq!(call["args"]["code"], "a = ask(q: \"who?\")", "the program travels again");
        assert_eq!(
            call["args"]["args"],
            json!({ "resume": { "journal": "AQID", "answers": { "1": 42 } } })
        );
    }
}
