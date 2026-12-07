//! A run that stops on a person comes back to the SAME step, through both doors gravity has.
//!
//! The venue destroys the realm that ran the step (aura ADR-0051), so nothing of the run
//! survives except the journal the carrier handed out. The answer therefore travels as an
//! argument to the step that parked, and the step runs again: the program is an input every
//! time, because no copy of it outlived the call.
//!
//! The door here is a FAKE, and that is the point: what this file pins is gravity's own half —
//! that the parked value leaves untouched, that the second call carries `resume` to the same
//! mount with the same script, and that the answer comes back as that call's value. What a real
//! node adds on top is a process boundary (effector ADR-0007 for the carrier's end), and the
//! turn-side witness that drives this twice is `turnlog_tests` in the binary.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::panic_in_result_fn,
    clippy::unwrap_in_result
)]

use gravity_booth::tools::{self, Doors, Walked, World};
use serde_json::{json, Value};

/// The parked answer as the carrier spells it (effector ADR-0007): the booth does not invent
/// this shape, it passes whatever the mount answered through unchanged.
fn parked() -> Value {
    json!({ "parked": { "tokens": [1], "journal": "AQID" } })
}

/// A door that answers what a mount says and remembers what it was asked.
struct FakeDoors {
    /// What the mount answers the next time it is asked, then the ordinary reply.
    next: Option<Value>,
    /// Every `mount` call in order: `(type, key, args)`.
    mounts: Vec<(String, String, Value)>,
    /// Every dispatched job in order.
    jobs: Vec<Value>,
}

impl FakeDoors {
    fn new() -> Self {
        Self {
            next: None,
            mounts: Vec::new(),
            jobs: Vec::new(),
        }
    }

    fn code_row() -> Value {
        // A step row as k10r hands it back: the language picks the mount, the source is the
        // program, and the parameters are the contract the arguments are checked against.
        json!({
            "language": "exec",
            "source": "printf hello",
            "parameters": "",
            "description": "a step that may stop to wait",
        })
    }
}

impl Doors for FakeDoors {
    fn post(&mut self, _url: &str, _body: &Value) -> Result<Value, String> {
        // The counters (`…/touch`) are best effort and nothing here reads them back.
        Ok(json!({}))
    }

    fn put(&mut self, _url: &str, _body: &Value) -> Result<Value, String> {
        Ok(json!({}))
    }

    fn get(&mut self, url: &str) -> Result<Value, String> {
        // A door that answers any other read would let a call pass for the wrong reason: the
        // fetch that matters here is the step row itself.
        if !url.contains("/code/") {
            return Err(format!("the step is the only row this call fetches: {url}"));
        }
        Ok(Self::code_row())
    }

    fn mount(&mut self, type_name: &str, key: &str, args: Value) -> Result<Value, String> {
        self.mounts
            .push((type_name.to_string(), key.to_string(), args));
        Ok(self.next.take().unwrap_or_else(|| json!({ "ok": true })))
    }

    fn dispatch(&mut self, job: Value) -> Result<Value, String> {
        self.jobs.push(job);
        let value = self.next.take().unwrap_or_else(|| json!({ "ok": true }));
        // The outcome's shape is the door's document (aura ADR-0056): one entry per op.
        Ok(json!({ "ops": [{ "result": { "result": "done", "value": value } }] }))
    }
}

fn world<'a>(mounts: &'a [(String, String)], session: &'a str, dispatch: bool) -> World<'a> {
    World {
        store_url: "http://store",
        memory_scope: Some(9),
        mounts,
        session,
        channel: Some(7),
        ends_on: &EMPTY,
        dispatch,
    }
}

// A step bound to no task is the ordinary case, and the empty table says exactly that.
static EMPTY: std::sync::LazyLock<std::collections::BTreeMap<u64, Vec<String>>> =
    std::sync::LazyLock::new(std::collections::BTreeMap::new);

fn mounts() -> Vec<(String, String)> {
    vec![("exec".to_string(), "exec-node".to_string())]
}

/// The park leaves the booth as the mount answered it, and the answer goes back to the SAME
/// step: same mount, same script, with the journal and the answers among its arguments.
#[test]
fn a_parked_run_leaves_as_a_journal_and_the_answer_goes_back_to_the_same_step() {
    let mounts = mounts();
    let world = world(&mounts, "channel-7-member-u1", false);
    let mut walked: Vec<Walked> = Vec::new();
    let mut doors = FakeDoors::new();

    doors.next = Some(parked());
    let first = tools::call(
        &mut doors,
        "run",
        &json!({ "code_id": 7, "arguments": { "which": "one" } }),
        &world,
        &mut walked,
    )
    .expect("the step ran");
    assert_eq!(
        first,
        parked(),
        "the carrier's parked value is passed through, not reshaped"
    );

    let answer = tools::call(
        &mut doors,
        "run",
        &json!({
            "code_id": 7,
            "arguments": { "resume": { "journal": "AQID", "answers": { "1": 42 } } }
        }),
        &world,
        &mut walked,
    )
    .expect("the resumption ran");
    assert_eq!(answer, json!({ "ok": true }), "the step's answer, as it came");

    let calls = &doors.mounts;
    assert_eq!(calls.len(), 2, "one call for the park, one for the answer");
    let (first_type, first_key, first_args) = &calls[0];
    let (second_type, second_key, second_args) = &calls[1];
    assert_eq!(first_type, second_type, "the SAME mount serves both");
    assert_eq!(second_type, "exec-node");
    assert_eq!(
        first_key, second_key,
        "and the same residency carries the step's own state across the wait"
    );
    assert_eq!(
        second_args["code"], first_args["code"],
        "the program is an input of every call: nothing of it survived the realm"
    );
    assert_eq!(
        second_args["args"]["resume"]["journal"], "AQID",
        "the journal the wait handed out is what the second call carries back: {second_args}"
    );
    assert_eq!(
        second_args["args"]["resume"]["answers"]["1"], 42,
        "and the person's answer with it: {second_args}"
    );
    assert!(
        first_args["args"].get("resume").is_none(),
        "the first call asked nothing about resuming: {first_args}"
    );
}

/// The job door carries the same thing: the flag changes the transport, never the arguments a
/// step sees. This is the second door, and nothing in `tools.rs` exercised it before.
#[test]
fn the_job_door_carries_the_resume_to_the_same_step() {
    let mounts = mounts();
    let world = world(&mounts, "channel-7-member-u1", true);
    let mut walked: Vec<Walked> = Vec::new();
    let mut doors = FakeDoors::new();

    doors.next = Some(parked());
    let first = tools::call(
        &mut doors,
        "run",
        &json!({ "code_id": 7, "arguments": { "which": "one" } }),
        &world,
        &mut walked,
    )
    .expect("the step ran");
    assert_eq!(first, parked(), "a job does not reshape the answer either");

    let answer = tools::call(
        &mut doors,
        "run",
        &json!({
            "code_id": 7,
            "arguments": { "resume": { "journal": "AQID", "answers": { "1": 42 } } }
        }),
        &world,
        &mut walked,
    )
    .expect("the resumption ran");
    assert_eq!(answer, json!({ "ok": true }));

    assert_eq!(doors.jobs.len(), 2, "one job per call, as the flag says");
    let op = |job: &Value| job["ops"][0]["call"].clone();
    assert_eq!(
        op(&doors.jobs[0])["executor"], op(&doors.jobs[1])["executor"],
        "the same mount, so the same executor on both sides of the wait"
    );
    assert_eq!(
        op(&doors.jobs[1])["args"]["args"]["resume"]["journal"], "AQID",
        "the resume rides the op's arguments: {}",
        op(&doors.jobs[1])["args"]
    );
    assert_eq!(
        op(&doors.jobs[1])["args"]["code"], op(&doors.jobs[0])["args"]["code"],
        "the program travels again: the realm that ran it is gone"
    );
    assert!(
        op(&doors.jobs[0])["args"]["args"].get("resume").is_none(),
        "and the first job never mentions one"
    );
}