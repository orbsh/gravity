//! The booth binding contract (PLAN Phase 4): the turn execution as a Rust guest process,
//! the provider as a sibling guest, one realm, and the venue's own wire as the output.
//!
//! The shape under test is the one prism serves: the venue emits `ui:turn.submit` with an
//! envelope (`{name, device, sender, data}`), the turn runs to its end inside one
//! handler call, and every chunk it draws is its OWN emit — nothing pulls, so a pull face
//! that stopped existing cannot break the turn. The LLM wire is stubbed by a local SSE
//! server, the memory seam rides a real mem-server, and a compiled collector booth
//! subscribed to the `ui:` prefix is the renderer's stand-in.
//!
//! What is pinned:
//!
//! - the STREAMING round trip: each token arrives as its own emit while the stream is live
//!   (not one buffered answer), the chunks assemble the reply, and the memory seam sees the
//!   one-ts-two-subs exchange after the stream ends;
//! - the ENVELOPE the venue reads: `name` names the event, `channel_id` the address, and
//!   the frames hang off `data` (a delivery, not a request);
//! - a failed provider appends nothing (the turn function's oldest rule, through the booth
//!   form) and the failure crosses as a value.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_in_result,
    clippy::panic_in_result_fn
)]

use std::sync::Arc;
use std::time::Duration;

use aura_booth::{
    call::CallSlot, Body, BoothType, InstanceId, InstanceKey, IterateOp, ReceiveDecl,
    RouteResolution,
};
use aura_engine::Engine;
use aura_realm::Realm;
use gravity_booth::TURN_TYPE;
use gravity_core::surface::MemorySurface;
use serde_json::{json, Value};

fn turn_bin() -> String {
    env!("CARGO_BIN_EXE_gravity-turn").to_string()
}

/// What the collector booth saw: the `data` payload of every `ui:` emit, in arrival
/// order. The renderer's stand-in — a compiled body, because a script would need the frame
/// vocabulary to say what it observed.
///
/// THE VENUE'S HALF OF THE WIRE (ADR-0013 §3). The turn booth declares acc
/// (`register`'s `.encoded(…)`, exactly as production does), so its `data` arrives as
/// `{"$acc": "<base64>"}` — the shape the carrier forces on it, since every frame is
/// decoded into a `serde_json::Value` and a `Value` has no byte string. prism's
/// `ui::decode_content` unwraps that at its edge; this fixture does the same, so the
/// assertions below read what a RENDERER finally gets rather than an encoding accident.
/// A frame that arrives plain (the JSON path) is stored as it came.
#[derive(Clone, Default)]
struct Seen(Arc<std::sync::Mutex<Vec<Value>>>);

impl Seen {
    fn push(&self, mut value: Value) {
        if let Some(bytes) = value.get("data").and_then(induction_guest::payload_bytes) {
            match induction_protocol::decode_acc_value(bytes.as_slice()) {
                Ok((mut decoded, lifted)) => {
                    if let Some(lifted) = lifted {
                        assert!(
                            lifted.embed(&mut decoded),
                            "the turn emitted acc bytes outside a resolvable field"
                        );
                    }
                    if let Some(object) = value.as_object_mut() {
                        object.insert("data".to_string(), decoded);
                    }
                }
                Err(e) => panic!("the turn emitted an undecodable acc payload: {e}"),
            }
        }
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(value);
    }

    fn events(&self) -> Vec<Value> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn len(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    fn all(&self, event: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|e| e.get("name").and_then(Value::as_str) == Some(event))
            .collect()
    }
}

/// A minimal OpenAI-compatible SSE endpoint: answers one streamed
/// reply assembled from `body_chunks`, then `[DONE]`.
async fn sse_server(body_chunks: Vec<&'static str>) -> String {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move || {
            let chunks = body_chunks.clone();
            async move {
                let mut sse = String::new();
                for c in chunks {
                    let payload = json!({ "choices": [{"delta": {"content": c}}] });
                    sse.push_str(&format!("data: {payload}\n\n"));
                }
                sse.push_str("data: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// One SSE body assembled from `chunks` (the reply is their concatenation,
/// one chunk per token) and closed by `[DONE]`.
fn sse_body(chunks: &[&'static str]) -> String {
    let mut sse = String::new();
    for c in chunks {
        let payload = json!({ "choices": [{ "delta": { "content": c } }] });
        sse.push_str(&format!("data: {payload}\n\n"));
    }
    sse.push_str("data: [DONE]\n\n");
    sse
}

/// An SSE stub that answers the answer, the compression branch and the review
/// branch DIFFERENTLY, keyed on the request itself: k10r's tail prompt is the last
/// message of the side branch (the turn appends it in place of the user's
/// message), so a request that ends with it asks for the summary and every
/// other request asks for the reply.
async fn sse_server_three_branches(
    reply: Vec<&'static str>,
    summary: Vec<&'static str>,
    review: Vec<&'static str>,
) -> String {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |body: axum::body::Bytes| {
            let reply = reply.clone();
            let summary = summary.clone();
            let review = review.clone();
            async move {
                let asked = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| {
                        v.get("messages")
                            .and_then(|m| m.as_array())
                            .and_then(|m| m.last())
                            .and_then(|m| m.get("content"))
                            .and_then(|c| c.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                // The branch is recognised by the PROMPT it was handed: k10r
                // serves one prompt per operation, so the stub needs no ordering
                // assumptions about which branch connects first.
                let chunks = if asked.starts_with("Two products from the conversation span") {
                    summary
                } else if asked.starts_with("Review the conversation span") {
                    review
                } else {
                    reply
                };
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse_body(&chunks)))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// Boot the realm: both guests, the turn registered with the venue's subscription route
/// (what `gravity_booth::register` does in a deployment), and a collector standing in for
/// the renderer.
async fn boot(store_url: &str, endpoint: &str) -> (Engine, Seen) {
    let (engine, seen) = boot_bare().await;
    seed(&engine, store_url, endpoint).await;
    (engine, seen)
}

/// The realm with both guests and the collector, and NO deployment rows — the state a fresh
/// deployment is in before anyone configures it.
async fn boot_bare() -> (Engine, Seen) {
    // The turn opens the LLM stream itself, reading the key from the env var its
    // args NAME (`key_env`) — that var rides the PROCESS environment this test
    // process sets, and the turn guest child inherits it. The fixture owns the
    // requirement: without it the stream bails on open and every happy-path turn
    // ends empty, so the suite would depend on an ambient variable no machine is
    // told to export.
    std::env::set_var("GRAVITY_TEST_KEY", "test-key");
    let engine = Engine::start(&Default::default())
        .await
        .expect("engine boot");
    engine
        .register(
            // Production's codec, exactly as `register` declares it (acc: one unframed
            // acc variant value per frame). The concurrent reader routes both codecs, and
            // a fixture that spoke JSON would leave the branch the stack actually runs
            // untested.
            BoothType::script(TURN_TYPE, "induction", turn_bin())
                .encoded(aura_booth::Encoding::Acc)
                // The production declaration (ADR-0046): one process, every round at
                // once — a device's next message is served while one is running.
                .unbounded()
                // The venue's own word for "run a turn", exactly as `register` declares it:
                // the entry is `turn`, the address field is the envelope's `channel_id`.
                .on_as("ui:turn.submit", "device", "turn")
                // The configuration door, exactly as `register` declares it.
                .on_as("ui:gravity-model.save", "device", "save")
                .on_as("ui:gravity-model", "device", "screen")
                .on_as("ui:connect", "device", "shell")
                // The cancel, exactly as `register` declares it: key-less, so it lands on the
                // type's singleton instance — the one that is never busy while a turn runs.
                .on_as("ui:turn.cancel", "", "cancel")
                // ADR-0065 §1, exactly as `register` declares it: the fixed vocabulary plus
                // the pattern `**` for the caller-named data delta event.
                .declares_emit("ui:turn")
                .declares_emit("ui:turn.opened")
                .declares_emit("ui:turn.done")
                .declares_emit("ui:turn.error")
                .declares_emit("ui:run.page")
                .declares_emit("ui:run.done")
                .declares_emit("ui:gravity-model.saved")
                .declares_emit("ui:gravity-model.error")
                .declares_emit("ui:gravity-model.notice")
                .declares_emit("ui:gravity-model.screen")
                .declares_emit("ui:layout")
                .declares_emit("**"),
        )
        .await
        .unwrap();
    let seen = Seen::default();
    let collector = seen.clone();
    engine
        .register(BoothType {
            name: "collector".into(),
            body: Body::Rust(Arc::new(move |_ctx, args| {
                let collector = collector.clone();
                Box::pin(async move {
                    collector.push(args);
                    Ok(Value::Null)
                })
            })),
            idle_ttl: None,
            max_exec: None,
            hooks: std::collections::BTreeMap::new(),
            // TWO ROUTES: the prefix every UI-facing emit uses (the renderer's declaration,
            // prism's `install`) and the data event this fixture's callers name — a booth
            // sees exactly what it declared, and the data protocol is a DIFFERENT event, not
            // a `ui:` one.
            receives: vec![
                ReceiveDecl {
                    event: "ui:*".into(),
                    entry: None,
                    resolution: RouteResolution::Singleton,
                    wildcard: true,
                    auth: false,
                    delivery: aura_booth::Delivery::Durable,
                    priority: 0,
                },
                ReceiveDecl {
                    event: "turn.delta".into(),
                    entry: None,
                    resolution: RouteResolution::Singleton,
                    wildcard: false,
                    auth: false,
                    delivery: aura_booth::Delivery::Durable,
                    priority: 0,
                },
            ],
            concurrency: aura_booth::Concurrency::Queued,
            emits: Vec::new(),
            dispatches: Vec::new(),
        })
        .await
        .unwrap();
    (engine, seen)
}

/// THE DEPLOYMENT FACTS ARE ROWS (ADR-0007): every fixture writes them into the turn type's own
/// namespace before driving a turn — which is also the proof that the induction carrier's
/// `storage` block reaches the realm as a plan (the guest declares it; `Engine::register`
/// persists the schema and allocates the type's ns).
async fn seed(engine: &Engine, store_url: &str, endpoint: &str) {
    let (store, plan) = {
        // AWAIT the realm, never `try_lock` it: the engine's own boot tasks hold it for a moment,
        // and a full suite run hit `TryLockError` in two tests that were green when run alone.
        let realm = engine.realm.lock().await;
        (
            realm.mq.clone(),
            realm
                .plan_of(TURN_TYPE)
                .cloned()
                .expect("the turn declares `settings` + `models`"),
        )
    };
    let put = |collection: &str, key: Value, doc: Value| {
        aura_realm::store_exec::execute(
            &store,
            &plan,
            &aura_booth::StoreOp {
                collection: collection.to_string(),
                op: aura_booth::StoreOpKind::PutDocument { key, doc },
            },
        )
        .expect("seed")
    };
    put(
        "models",
        json!({ "kind": 2, "id": 1 }),
        json!({"alias": "default", "endpoint": endpoint, "model": "test-model", "key_env": "GRAVITY_TEST_KEY", "weight": 1, "enabled": 1}),
    );
    put(
        "settings",
        json!({ "kind": 1, "id": 1 }),
        json!({"store_url": store_url, "memory_scope": 37, "memory_format": "plaintext", "default_model": 1}),
    );
}

async fn mem_server() -> String {
    let dir = tempfile::TempDir::new().unwrap();
    let app = mem_server::open(dir.path().to_path_buf()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Leak the guard: the store files must outlive the test (the same
    // discipline the python-cut tests used).
    std::mem::forget(dir);
    format!("http://{addr}")
}

/// A mem-server whose compression policy fires on any non-empty increment
/// (k10r's own budget-only recipe, copied from its compression surface test):
/// the turn's session read then carries a `compress` verdict, which is what
/// the side branch rides. The cache clock is out of reach, so only the budget
/// can speak.
async fn mem_server_with_compression() -> String {
    let dir = tempfile::TempDir::new().unwrap();
    let app = mem_server::open_with_compression(
        dir.path().to_path_buf(),
        None,
        mem_core::CompressionParams {
            context_bytes: 100,
            budget_percent: 50,
            cache_ttl_ms: 3_600_000,
            floor_bytes: 1,
        },
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::mem::forget(dir);
    format!("http://{addr}")
}

/// The ONE member this fixture writes as: k10r's default member (its uuid is all zeros with a
/// trailing 1). Member ids are identities since k10r ADR-0025 — "1" is a uuid, not a counter.
const TEST_MEMBER: &str = "00000000-0000-0000-0000-000000000001";
/// A member the store has never seen, registered as an AGENT by the name the turn carries.
const CONTEXT_MEMBER: &str = "6f1d3d0e-0000-4000-8000-0000000000cc";

/// The caller's payload. `event` is the data protocol's name for its chunks — gravity owns
/// no event names, so a consumer that wants `{"delta": …}` says what to call it.
fn turn_args(msg: &str) -> Value {
    json!({
        // What the page knows: the conversation it is in, the text, and the output shape it wants.
        // The deployment facts (store, scope, model recipe) are the application's own rows now.
        "channel_id": 7,
        "member_id": TEST_MEMBER,
        "user_message": msg,
        "event": "turn.delta",
    })
}

/// The same payload asking for FRAMES. `protocol: fluxen` is the whole declaration: the
/// application serves the layout, so it names its own slot and asks the caller nothing about
/// the renderer's vocabulary.
fn view_args(msg: &str) -> Value {
    let mut args = turn_args(msg);
    args["protocol"] = json!("fluxen");
    args
}

/// Drive the handler directly (the sibling-booth / test shape: flat args, no envelope) and
/// await the turn's terminal. Returns the failure text when the turn failed — a guest
/// handler's error crosses the seam as a STRING value, so reading `done` alone would turn
/// "the provider never started" into "the model said nothing".
async fn start_turn(engine: &Engine, args: Value) -> Result<(), String> {
    let slot = Realm::iterate(
        &engine.realm,
        IterateOp::Start {
            target: InstanceId {
                booth_type: TURN_TYPE.into(),
                key: InstanceKey::Named("s1".into()),
            },
            handler: "turn".into(),
            args,
        },
    )
    .await
    .unwrap();
    let rx = match slot {
        CallSlot::Hot { rx, .. } => rx,
        _ => panic!("iterate is hot-only"),
    };
    let v = match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(Ok(v))) => v,
        Ok(Ok(Err(e))) => return Err(e.to_string()),
        Ok(Err(_)) => panic!("reply dropped"),
        Err(_) => panic!("the turn stalled for 30s"),
    };
    assert_eq!(
        v.get("done").and_then(Value::as_bool),
        Some(true),
        "a handler that opens no stream answers the terminal shape: {v}"
    );
    match v.get("value").and_then(Value::as_str) {
        Some(error) => Err(error.to_string()),
        None => Ok(()),
    }
}

/// Drive one of the booth's other handlers directly (the test shape: flat args, no envelope) and
/// return its failure text if it refused — the same seam `start_turn` uses, without the terminal
/// shape a turn answers.
async fn drive(engine: &Engine, handler: &str, args: Value) -> Result<(), String> {
    drive_on(engine, "s-door", handler, args).await
}

/// The same seam with the caller choosing the instance: a cancel must reach the SAME instance
/// that is running the turn, or the test proves nothing about a busy instance serving a second
/// activation (ADR-0046).
async fn drive_on(
    engine: &Engine,
    key: &str,
    handler: &str,
    args: Value,
) -> Result<(), String> {
    let slot = Realm::iterate(
        &engine.realm,
        IterateOp::Start {
            target: InstanceId {
                booth_type: TURN_TYPE.into(),
                key: InstanceKey::Named(key.into()),
            },
            handler: handler.into(),
            args,
        },
    )
    .await
    .unwrap();
    let rx = match slot {
        CallSlot::Hot { rx, .. } => rx,
        _ => panic!("iterate is hot-only"),
    };
    // Failure is a VALUE (ADR-0012): a refused handler answers a terminal shape whose `value` is
    // the error text, so reading the reply alone would call a refusal a success.
    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(Ok(value))) => match value.get("value").and_then(Value::as_str) {
            Some(error) => Err(error.to_string()),
            None => Ok(()),
        },
        Ok(Ok(Err(e))) => Err(e.to_string()),
        Ok(Err(_)) => panic!("reply dropped"),
        Err(_) => panic!("`{handler}` stalled for 30s"),
    }
}

/// Emitted events are queued on the realm MQ and drained by the consumer's own instance, so
/// "the guest has written them" and "the collector has read them" are two moments. The pipe
/// order is fixed (every emit precedes the handler's reply on the same channel), so a quiet
/// window after the terminal is enough — and it is the only wait this fixture has.
async fn settle(seen: &Seen) {
    let mut last = seen.len();
    let mut quiet = 0;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let now = seen.len();
        if now == last {
            quiet += 1;
            if quiet >= 10 {
                return;
            }
        } else {
            last = now;
            quiet = 0;
        }
    }
}

/// One turn through the direct route, returning the deltas the caller's event saw.
async fn run_turn(engine: &Engine, seen: &Seen, args: Value) -> Result<Vec<String>, String> {
    let before = seen.len();
    let outcome = start_turn(engine, args).await;
    settle(seen).await;
    // An emit's payload is the ENVELOPE the venue reads: `{name, data}` — the chunk is the
    // envelope's `data`, which is what a consumer destructures.
    let deltas = seen.events()[before..]
        .iter()
        .filter_map(|e| e.get("data").and_then(|d| d.get("delta")))
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    outcome.map(|()| deltas)
}

/// An SSE stub that answers per QUESTION and DELAYS before answering: the delay is
/// what tells a turn that accepted the next round from one that queued it.
async fn sse_server_delayed(pairs: Vec<(&'static str, Vec<&'static str>, u64)>) -> String {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |body: axum::body::Bytes| {
            let pairs = pairs.clone();
            async move {
                let asked = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| {
                        v.get("messages")
                            .and_then(|m| m.as_array())
                            .and_then(|m| m.last())
                            .and_then(|m| m.get("content"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                let (chunks, delay) = pairs
                    .into_iter()
                    .find(|(needle, _, _)| asked.contains(needle))
                    .map(|(_, chunks, delay)| (chunks, delay))
                    .unwrap_or_else(|| (vec!["?"], 0));
                if delay > 0 {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                let mut sse = String::new();
                for c in chunks {
                    let payload = json!({ "choices": [{ "delta": { "content": c } }] });
                    sse.push_str(&format!("data: {payload}\n\n"));
                }
                sse.push_str("data: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn turn_args_in(channel: u64, msg: &str) -> Value {
    let mut args = turn_args(msg);
    args["channel_id"] = json!(channel);
    args
}

async fn start_turn_on(engine: &Engine, key: &str, args: Value) -> Result<(), String> {
    let slot = Realm::iterate(
        &engine.realm,
        IterateOp::Start {
            target: InstanceId {
                booth_type: TURN_TYPE.into(),
                key: InstanceKey::Named(key.into()),
            },
            handler: "turn".into(),
            args,
        },
    )
    .await
    .unwrap();
    let rx = match slot {
        CallSlot::Hot { rx, .. } => rx,
        _ => panic!("iterate is hot-only"),
    };
    let v = match tokio::time::timeout(Duration::from_secs(60), rx).await {
        Ok(Ok(Ok(v))) => v,
        Ok(Ok(Err(e))) => return Err(e.to_string()),
        Ok(Err(_)) => panic!("reply dropped"),
        Err(_) => panic!("the turn stalled for 60s"),
    };
    match v.get("value").and_then(Value::as_str) {
        Some(error) => Err(error.to_string()),
        None => Ok(()),
    }
}

#[tokio::test]
async fn a_turn_takes_the_next_round_while_it_is_still_running() {
    // One turn instance (one device) and two rounds, both slow on the wire: 1.5 s and
    // 0.8 s before a byte. Queued, the pair takes 2.3 s; overlapped, 1.5 s — the
    // timing is what tells a booth whose type serves every call at once from one that
    // queues. The type declares `unbounded` (ADR-0046), so both rounds run in the one
    // resident process.
    let endpoint = sse_server_delayed(vec![
        ("slow", vec!["slow ", "answer"], 1_500),
        ("quick", vec!["quick ", "answer"], 800),
    ])
    .await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let started = std::time::Instant::now();
    let (first, second) = tokio::join!(
        start_turn_on(&engine, "s1", turn_args_in(7, "slow")),
        start_turn_on(&engine, "s1", turn_args_in(8, "quick")),
    );
    first.expect("the slow turn finishes");
    second.expect("the quick turn finishes");
    let elapsed = started.elapsed();
    settle(&seen).await;

    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let quick = surface.fetch_session(8, gravity_core::surface::default_member(), None).await.unwrap();
    assert_eq!(
        quick
            .increment
            .last()
            .map(|(_, message)| message.content.as_str())
            .unwrap_or_default(),
        "quick answer"
    );
    // Both rounds overlapped: had the second been queued, the pair could not have
    // finished in much less than the slow round's own delay twice over.
    assert!(
        elapsed < std::time::Duration::from_millis(1_900),
        "the rounds overlap (took {elapsed:?}); a queued handler would take 2.3 s"
    );

    // AND THE CHUNKS STAY APART. Two answers arrive at one device, so every chunk names
    // the turn it belongs to; taken from the wire they group back into two replies.
    // Without it a second answer interleaves into the first and neither can be read —
    // the same reason the induction wire carries `call`.
    let mut by_turn: std::collections::BTreeMap<String, String> = Default::default();
    for event in seen.events() {
        let Some(turn) = event.get("turn").and_then(Value::as_str) else {
            continue;
        };
        if let Some(chunk) = event.get("data").and_then(|d| d.get("delta")).and_then(Value::as_str) {
            by_turn.entry(turn.to_string()).or_default().push_str(chunk);
        }
    }
    let mut answers: Vec<&str> = by_turn.values().map(String::as_str).collect();
    answers.sort_unstable();
    assert_eq!(
        answers,
        vec!["quick answer", "slow answer"],
        "each chunk came back under its own turn's id: {by_turn:?}"
    );
    // And the id is the STORE's, spelled the way the store scopes it: `<channel>:<turn>`,
    // the log key's first two segments — k10r mints a turn id PER channel, so a bare
    // number would name another conversation's turn.
    let mut ids: Vec<&str> = by_turn.keys().map(String::as_str).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec!["7:1", "8:1"], "one id per turn, named by its log key");
}


#[tokio::test]
async fn a_cancelled_turn_stops_and_closes_no_turn() {
    // One turn, deliberately slow before its first byte — the window in which a person changes
    // their mind. The cancel rides the VENUE route (an event, like the submit), so it is served
    // by the same instance that is running the turn: the type is `unbounded` (ADR-0046), which
    // is what makes "cancel" writable while the turn is mid-stream (ADR-0008).
    let endpoint = sse_server_delayed(vec![("slow", vec!["one ", "two ", "three "], 1_500)]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";

    Realm::emit(
        &engine.realm,
        None,
        "ui:turn.submit",
        json!({
            "name": "ui:turn.submit",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": view_args("slow"),
        }),
    )
    .await
    .unwrap();

    // The id the store minted arrives on its own receipt — the id a page binds its cancel
    // control to, and the only name a person's second thought can carry.
    let mut minted: Option<String> = None;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        minted = seen
            .all("ui:turn.opened")
            .into_iter()
            .next()
            .and_then(|event| event.get("data").and_then(|d| d.get("turn")).and_then(Value::as_str).map(str::to_string));
        if minted.is_some() {
            break;
        }
    }
    let minted = minted.expect("the store minted a turn id before the stream opened");
    assert!(minted.ends_with(":1"), "the store's id is `<channel>:<turn>`: {minted}");

    // THE STOP IS A BIT, NOT AN EVENT (ADR-0008 as revised, ADR-0047 stage one): the venue holds
    // authority over the connection, so it sets the bit on the instance it is addressing. An
    // event would be the wrong shape here — a delivery to the instance that is running the turn
    // waits behind it (measured), which is exactly why the first shape failed.
    // The clock is part of the assertion: this provider holds its first byte for 1.5 s,
    // so a turn that stops only at its next CHUNK BOUNDARY would take that whole 1.5 s.
    // Stopping inside the pull is the difference the pump buys (turn.rs), and a tick is
    // 50 ms — anything near the provider's own delay means the stop is still waiting for
    // the read to come back.
    let clicked = std::time::Instant::now();
    {
        let realm = engine.realm.lock().await;
        let target = InstanceId {
            booth_type: TURN_TYPE.into(),
            key: InstanceKey::Named(device.into()),
        };
        // Both actions, exactly as the venue sends them for a click (prism's cancel arm):
        // the bit is what the guest can read, the interrupt is what reaches a turn parked
        // inside one pull — and the clock below tells them apart.
        realm.stop_set(&target);
        assert!(
            realm.stop_interrupt(&target),
            "the turn's call is in flight, so there is a wait to interrupt"
        );
    }

    let mut done = None;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        done = seen.all("ui:turn.done").into_iter().next();
        if done.is_some() {
            break;
        }
    }
    let done = done.expect("the turn said it ended");
    // THE CLOCK IS THE ASSERTION: this provider holds its first byte for 1.5 s, and the
    // connect alone takes that long (measured) — the longest stretch in a turn with no
    // boundary in it. The interrupt rides the call into the carrier, the guest's reader
    // raises the token, and the pump sees it on its next 50 ms tick even while the socket
    // has not answered. Anything near the provider's own delay means the stop is still
    // waiting for a read instead of reaching past it.
    assert!(
        clicked.elapsed() < Duration::from_millis(1_000),
        "a stop inside a pull ends the turn on a tick, not after the provider's 1.5 s: {:?}",
        clicked.elapsed()
    );

    // THE END SAYS WHY, on the event a whole turn ends on: no new vocabulary, and no
    // `cancelled: true` flag a consumer could forget to read (ADR-0008 point 4).
    assert_eq!(
        done["data"]["reason"], "cancelled",
        "a cancelled turn says so on `ui:turn.done`: {done}"
    );

    // AND IT CLOSED NOTHING. The question row stays OPEN, so the projection has no exchange to
    // show: that is the difference between "stopped" and "forgotten" (k10r ADR-0024).
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let session = surface
        .fetch_session(7, gravity_core::surface::default_member(), None)
        .await
        .unwrap();
    assert!(
        session.increment.is_empty(),
        "a cancelled turn appends nothing: {:?}",
        session.increment
    );
}

#[tokio::test]
async fn the_turn_streams_its_chunks_as_events() {
    let endpoint = sse_server(vec!["hel", "lo ", "wor", "ld"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();
    assert_eq!(
        deltas.join(""),
        "hello world",
        "tokens arrive as their own events, in order"
    );
}

#[tokio::test]
async fn the_exchange_lands_after_the_stream_ends() {
    let endpoint = sse_server(vec!["hel", "lo"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();
    assert_eq!(deltas.join(""), "hello");

    // The memory seam saw the exchange as ONE turn (k10r ADR-0024): the question
    // and the answer are two rows of the same turn, each with the clock it was
    // written on, and the turn is CLOSED — that is what makes them readable.
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    assert_eq!(view.increment.len(), 2, "question and answer, nothing else");
    assert_eq!(view.increment[0].1.role.as_deref(), Some("user"));
    assert_eq!(view.increment[0].1.content, "hi");
    assert_eq!(view.increment[1].1.role.as_deref(), Some("assistant"));
    assert_eq!(view.increment[1].1.content, "hello");
    assert_eq!(
        view.increment[0].0.turn_id, view.increment[1].0.turn_id,
        "one exchange, one turn"
    );
    assert!(
        view.increment[0].0.ts_ms <= view.increment[1].0.ts_ms,
        "the rows are written as the turn runs, so the answer cannot precede the question"
    );
}

#[tokio::test]
async fn failed_provider_appends_nothing() {
    // A server that rejects the request — the provider's open fails,
    // the turn fails through as a value, and nothing appends.
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let failure = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap_err();
    assert!(
        failure.contains("provider stream failed to open"),
        "the failure names itself: {failure}"
    );
    // A failed turn DRAWS nothing — but it speaks its receipt first, and that is the
    // useful part: the client that sent the message learns which turn it was even
    // though nothing came of it (ADR-0010). Everything after the receipt must be
    // silent.
    let spoken = seen.events();
    assert_eq!(
        spoken.first().and_then(|e| e.get("name")).and_then(Value::as_str),
        Some("ui:turn.opened"),
        "the receipt is the only thing said: {spoken:?}"
    );
    assert!(
        spoken.iter().all(|e| e["name"] == "ui:turn.opened"),
        "a failed turn draws nothing: {spoken:?}"
    );

    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    assert!(view.increment.is_empty(), "a failed turn appends nothing");
}

/// Transport-level retry (Phase 1): transient failures (503) are
/// retried with constant backoff — the turn succeeds once the endpoint
/// recovers; a client error (401) is NOT transient and fails through
/// on the first attempt.
#[tokio::test]
async fn transient_endpoint_failures_are_retried() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_for_route = hits.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move || {
            let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                if n < 2 {
                    axum::response::Response::builder()
                        .status(axum::http::StatusCode::SERVICE_UNAVAILABLE)
                        .body(axum::body::Body::empty())
                        .unwrap()
                } else {
                    let mut sse = String::new();
                    sse.push_str(r#"data: {"choices":[{"delta":{"content":"recovered"}}]}"#);
                    sse.push_str("\n\ndata: [DONE]\n\n");
                    axum::response::Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(axum::body::Body::from(sse))
                        .unwrap()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();
    assert_eq!(deltas.join(""), "recovered", "the retry landed the stream");
    assert!(
        hits.load(std::sync::atomic::Ordering::SeqCst) >= 3,
        "the provider actually retried"
    );
}

#[tokio::test]
async fn client_errors_fail_through_without_retry() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_for_route = hits.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move || {
            let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                assert_eq!(n, 0, "a 401 must not be retried");
                axum::response::Response::builder()
                    .status(axum::http::StatusCode::UNAUTHORIZED)
                    .body(axum::body::Body::empty())
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let failure = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap_err();
    assert!(
        failure.contains("rejected the request (401)"),
        "the 401 fails through: {failure}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "exactly one attempt — a 401 is not transient"
    );
}

/// Phase 2 e2e, on the fixed list (ADR-0004): the provider asks for a tool by
/// name, the turn dispatches it to the DOOR that name belongs to, the result
/// feeds back into the next inference round, and the write actually landed in
/// k10r (read back over the graph door, not trusted from the tool's own text).
///
/// `commit_memory` is the entry chosen because its door is deterministic: the
/// ingest answer says which of landed / rewritten / dropped happened, and the
/// graph read needs no embedding, so the test proves the path without an
/// engine under the fixture.
#[tokio::test]
async fn a_tool_call_reaches_its_door_and_feeds_back() {
    // The provider answers the loop's TWO inference rounds the way a real
    // endpoint does: the first asks for the tool, the SECOND (the re-open
    // carrying the fed-back result) answers content. The bodies are kept so
    // the test can assert what the model was OFFERED, not just what it got.
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let hits_for_route = hits.clone();
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let mut sse = String::new();
                if n == 0 {
                    sse.push_str(
                        r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"commit_memory","arguments":"{\"facts\":[[\"alice\",\"person\",{},\"likes\",{},\"tea\",\"drink\",{}]]}"}}]}}]}"#,
                    );
                } else {
                    sse.push_str(r#"data: {"choices":[{"delta":{"content":"all good"}}]}"#);
                }
                sse.push_str("\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();
    // The wire carries the ANSWER and nothing else (a tool result is the model's).
    assert_eq!(
        deltas.join(""),
        "all good",
        "the answer streamed after the tool round"
    );

    // The list rode BOTH rounds: the first request offered it, and the
    // re-open (the next inference round) carried the same affordances.
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2, "two inference rounds");
    for body in &bodies {
        let request: Value = serde_json::from_str(body).expect("a JSON request");
        let tools = request["tools"]
            .as_array()
            .expect("the tools array is sent");
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            names,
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
                "find_member",
                "supervise"
            ],
            "{body}"
        );
    }
    // The tool's answer rode back INTO the loop: the re-open carries the
    // assistant's call and the tool message (OpenAI's wire shape), which is
    // the only place a tool result belongs.
    let second: Value = serde_json::from_str(&bodies[1]).expect("a JSON request");
    let tool_message = second["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("the tool result is fed back to the model");
    assert_eq!(tool_message["tool_call_id"], "c1");
    assert!(
        tool_message["content"]
            .as_str()
            .unwrap_or("")
            .contains("outcome"),
        "the ingest's answer reached the model: {tool_message}"
    );

    // And the write LANDED: the graph door shows the entity the tuple named.
    let graph_url = format!("{store_url}/graph/37");
    let graph = tokio::task::spawn_blocking(move || {
        ureq::get(&graph_url)
            .call()
            .unwrap()
            .into_body().read_json::<Value>()
            .unwrap()
    })
    .await
    .unwrap();
    assert!(
        graph.to_string().contains("alice"),
        "the fact reached k10r through commit_memory: {graph}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the loop re-opened the provider exactly once"
    );
}

/// Two requests answered in ONE round: one assistant message carrying both
/// calls, one result per call, and the user still gets an answer.
///
/// The fragments are split the way a real endpoint splits them (id and name
/// first, then slices of the argument document, calls interleaved by `index`),
/// because that is what made this defect invisible: a stub that streams one
/// whole call per delta never exercises either half.
#[tokio::test]
async fn two_calls_in_one_round_reach_the_model_as_one_round() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let hits_for_route = hits.clone();
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let mut sse = String::new();
                if n == 0 {
                    for fragment in [
                        r#"{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"open_task","arguments":""}}]}}"#,
                        r#"{"delta":{"tool_calls":[{"index":1,"id":"c2","type":"function","function":{"name":"open_task","arguments":""}}]}}"#,
                        r#"{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"name\":\"alpha\","}}]}}"#,
                        r#"{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"{\"name\":\"beta\"}"}}]}}"#,
                        r#"{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"next\":\"a\"}"}}]}}"#,
                    ] {
                        sse.push_str(&format!("data: {{\"choices\":[{fragment}]}}\n\n"));
                    }
                } else {
                    sse.push_str(r#"data: {"choices":[{"delta":{"content":"both opened"}}]}"#);
                }
                sse.push_str("\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(
        &engine,
        &seen,
        turn_args("open alpha and beta"),
    )
    .await
    .unwrap();
    assert_eq!(
        deltas.join(""),
        "both opened",
        "the round's answer reached the user"
    );

    // One assistant message, two calls — not one per call. This is the shape the
    // endpoint reported as malformed by answering an empty string.
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(
        bodies.len(),
        2,
        "two inference rounds: the round of calls, then the answer"
    );
    let second: Value = serde_json::from_str(&bodies[1]).expect("a JSON request");
    let messages = second["messages"].as_array().expect("messages");
    let assistants: Vec<&Value> = messages
        .iter()
        .filter(|message| message["role"] == "assistant")
        .collect();
    assert_eq!(
        assistants.len(),
        1,
        "the call round is fed back once: {messages:?}"
    );
    let round = assistants[0]["tool_calls"]
        .as_array()
        .expect("the one assistant message carries the calls");
    assert_eq!(round.len(), 2, "and it carries both of them");
    let ids: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["tool_call_id"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        ids,
        vec!["c1", "c2"],
        "one result per call, in the calls' order"
    );

    // Both doors ran: the fragments reassembled into two complete argument documents.
    let tasks_url = format!("{store_url}/tasks/37");
    let tasks = tokio::task::spawn_blocking(move || {
        ureq::get(&tasks_url)
            .call()
            .unwrap()
            .into_body().read_json::<Value>()
            .unwrap()
    })
    .await
    .unwrap();
    let names: Vec<String> = tasks
        .as_array()
        .expect("a task list")
        .iter()
        .map(|task| task["name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(names, vec!["alpha", "beta"], "the store kept both: {tasks}");

    // The NET EFFECT of the round lands in the history: one row per successful
    // call, between the question and the answer (k10r ADR-0008's one-ts exchange,
    // `sub` ordering the events). A tool record is a SYSTEM row of kind
    // TOOL_CALL — never a protocol `role:"tool"` message, which is only legal
    // directly after the assistant's `tool_calls` and would be rejected three
    // turns later. The line is self-describing so a reader is not parsing it.
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    // The whole KEY, not the sub: since k10r ADR-0024 a row's position is
    // `(turn, ts_ms, sub)`, and each row carries the clock it was written on.
    type Row = ((u64, u64), Option<String>, u8, String);
    let rows: Vec<Row> = view
        .increment
        .iter()
        .map(|(key, message)| {
            (
                (key.ts_ms, u64::from(key.sub)),
                message.role.clone(),
                message.kind,
                message.content.clone(),
            )
        })
        .collect();
    assert!(
        view.increment.windows(2).all(|pair| {
            (pair[0].0.turn_id, pair[0].0.ts_ms, pair[0].0.sub)
                <= (pair[1].0.turn_id, pair[1].0.ts_ms, pair[1].0.sub)
        }),
        "the rows come back in key order"
    );
    assert_eq!(rows.len(), 4, "question + two calls + answer: {rows:#?}");
    assert_eq!(rows[0].1.as_deref(), Some("user"));
    assert_eq!(rows[0].2, 0, "the question is text");
    for (index, name) in [(1usize, "open_task"), (2, "open_task")] {
        assert_eq!(rows[index].1.as_deref(), Some("system"), "a record, not a speaker");
        assert_eq!(rows[index].2, 1, "kind TOOL_CALL");
        assert!(
            rows[index].3.starts_with(&format!("[tool] {name} ")),
            "the line names the tool it records: {}",
            rows[index].3
        );
    }
    assert_eq!(rows[3].1.as_deref(), Some("assistant"), "the answer is last");
}

/// The dispatch loop's cap is a runaway stop, not a budget to spend
/// quietly: a provider that answers tool calls to EVERY inference round
/// never hands the turn a content stream, and the turn fails with a
/// NAMED error — never an empty first token, never a stream that opens
/// and then dies on an empty reply.
#[tokio::test]
async fn a_provider_that_never_stops_asking_for_tools_fails_the_turn() {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(|| async {
            let mut sse = String::new();
            sse.push_str(
                r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"echo","arguments":"{\"x\":42}"}}]}}]}"#,
            );
            sse.push_str("\n\ndata: [DONE]\n\n");
            axum::response::Response::builder()
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from(sse))
                .unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let failure = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap_err();
    assert!(
        failure.contains("did not converge"),
        "the round cap names itself: {failure}"
    );

    // Nothing appended: a turn that never produced content is not an
    // exchange (the oldest rule, through the loop's failure path).
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    assert!(view.increment.is_empty(), "a failed turn appends nothing");
}

/// Phase 3's turn-loop half: k10r's verdict rode the projection, so the turn
/// fires the side branch from the SAME prefix (without this turn's message),
/// runs it alongside the answer, and lands the summary through the checkpoint
/// door before the next message — k10r derives the coverage point from the
/// verdict it served, so the caller never states one.
#[tokio::test]
async fn the_compression_branch_lands_the_served_summary() {
    let endpoint = sse_server_three_branches(
        vec!["hel", "lo ", "wor", "ld"],
        vec!["compressed ", "span"],
        vec![r#"{"facts": []}"#],
    )
    .await;
    let store_url = mem_server_with_compression().await;
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    // Three records with a wide gap before the last one: the verdict's split
    // is that gap's end (k10r's own recipe).
    for (ts, text) in [
        (1_000u64, "first message of the span"),
        (2_000, "second message of the span"),
        (9_000, "third message of the span"),
    ] {
        surface.append_message(7, ts, 0, 0, 0, text, None).await.unwrap();
    }

    let (engine, seen) = boot(&store_url, &endpoint).await;
    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();
    assert_eq!(deltas.join(""), "hello world", "the answer still streams");

    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    assert_eq!(
        view.summary.as_deref(),
        Some("compressed span"),
        "the checkpoint door took the summary the side branch produced"
    );
    assert_eq!(view.coverage_ts, 2_000, "the split k10r proposed");
}

/// A COMPRESSION NOBODY'S MESSAGE ASKED FOR (ADR-0016): the store owes a compression, no turn
/// exists to open the branch, and the field's clock delivers `__on_timer` carrying the tag this
/// booth armed itself. The wake asks, the store answers yes, and the summary lands through the same
/// checkpoint door a turn uses — the difference is only who caused the read.
///
/// The tag is written out LITERALLY here: it is the contract the delivery carries (`{"tags":
/// [...]}` and nothing else — the guest is told no instance key), so the test should see what the
/// clock sees. A lone timer is a one-element list (aura ADR-0016 §1).
#[tokio::test]
async fn a_wake_folds_a_span_that_no_turn_is_watching() {
    let endpoint = sse_server(vec!["compressed ", "span"]).await;
    let store_url = mem_server_with_compression().await;
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    for (ts, text) in [
        (1_000u64, "first message of the span"),
        (2_000, "second message of the span"),
        (9_000, "third message of the span"),
    ] {
        surface.append_message(7, ts, 0, 0, 0, text, None).await.unwrap();
    }
    let (engine, _seen) = boot(&store_url, &endpoint).await;
    seed(&engine, &store_url, &endpoint).await;

    // NO TURN: the delivery is the whole cause of this compression — and it arrives through the
    // PRODUCTION DOOR, `deliver_timer`, which is what the realm's wheel calls when a timer comes
    // due (an `__on_timer` job → the carrier → the guest's hook). Invoking the handler directly
    // would have proved the handler and missed the seam a reserved-name mistake breaks.
    aura_realm::Realm::deliver_timer(
        engine.realm.clone(),
        InstanceId {
            booth_type: TURN_TYPE.into(),
            key: InstanceKey::Named("s-door".into()),
        },
        &[format!("compress:7:{TEST_MEMBER}")],
    )
    .await;

    // The product lands off the entry's stack (ADR-0016 §5 — the wake does not wait for its own
    // branch either), so the test polls the store instead of reading a return value.
    let mut view = surface
        .fetch_session(7, gravity_core::surface::default_member(), None)
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while view.summary.as_deref() != Some("compressed span")
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
        view = surface
            .fetch_session(7, gravity_core::surface::default_member(), None)
            .await
            .unwrap();
    }
    assert_eq!(
        view.summary.as_deref(),
        Some("compressed span"),
        "the wake opened the branch the store asked for and landed its summary"
    );
    assert_eq!(view.coverage_ts, 2_000, "the split k10r proposed");
    // A WAKE IS MAINTENANCE (ADR-0016 §6): the log holds the three records it folded, and nothing
    // the wake said — it has no words of its own to put there.
    assert_eq!(
        view.increment.last().map(|e| e.1.content.as_str()),
        Some("third message of the span"),
        "the wake wrote no exchange row: {:?}",
        view.increment.iter().map(|e| e.1.content.clone()).collect::<Vec<_>>()
    );
}

/// The compression's SECOND product: the pass says where the span would have
/// been better cut, the turn resolves that INDEX against the records it numbered,
/// and the checkpoint records it beside the summary without moving the coverage
/// point.
// A blocking ureq call against a mem-server sharing this process would starve a
// single-threaded runtime (the deadlock this suite already knows); two workers
// keep the server live while the assertion's request blocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cut_the_pass_chooses_lands_beside_the_summary() {
    let endpoint = sse_server_three_branches(
        vec!["hel", "lo ", "wor", "ld"],
        vec![r#"{"summary": "the span in three lines", "cut": 1}"#],
        vec![r#"{"facts": []}"#],
    )
    .await;
    let store_url = mem_server_with_compression().await;
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    for (ts, text) in [
        (1_000u64, "first message of the span"),
        (2_000, "second message of the span"),
        (9_000, "third message of the span"),
    ] {
        surface.append_message(7, ts, 0, 0, 0, text, None).await.unwrap();
    }

    let (engine, seen) = boot(&store_url, &endpoint).await;
    run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();

    let raw: Value = ureq::get(&format!(
        "{store_url}/channels/7/members/{TEST_MEMBER}/session?format=plaintext"
    ))
    .call()
    .unwrap()
    .into_body().read_json()
    .unwrap();
    assert_eq!(
        raw["summary"], "the span in three lines",
        "the JSON product is unwrapped"
    );
    assert_eq!(
        raw["suggested_ts"], 1_000,
        "the index the model gave, resolved to the record it numbered"
    );
    assert_eq!(
        raw["coverage_ts"], 2_000,
        "the label does NOT move the coverage point: the node closes where the verdict said"
    );
}

/// The review pass (k10r ADR-0017 §4): the second operation the SAME verdict asks
/// for. It reads the span from the cut compression suggested and writes what the
/// conversation did not — through the memory door `commit_memory` uses, so a
/// review needs no vocabulary of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_review_branch_writes_the_facts_it_found() {
    let endpoint = sse_server_three_branches(
        vec!["hel", "lo ", "wor", "ld"],
        vec![r#"{"summary": "a span", "cut": 0}"#],
        vec![r#"{"facts": [["acme","repository",{},"OWNS",{},"issues-api","repository",{}]]}"#],
    )
    .await;
    let store_url = mem_server_with_compression().await;
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    for (ts, text) in [
        (1_000u64, "first message of the span"),
        (2_000, "second message of the span"),
        (9_000, "third message of the span"),
    ] {
        surface.append_message(7, ts, 0, 0, 0, text, None).await.unwrap();
    }

    let (engine, seen) = boot(&store_url, &endpoint).await;
    run_turn(&engine, &seen, turn_args("hi"))
        .await
        .unwrap();

    // The fact landed in the graph the review posted it to (scope 37, the turn's
    // `memory_scope`): the proof is a node the conversation never named.
    let graph: Value = ureq::get(&format!("{store_url}/graph/37"))
        .call()
        .unwrap()
        .into_body().read_json()
        .unwrap();
    // `GET /graph/{scope}` answers `{nodes, links}`; the fact is a node the
    // conversation never named, so its presence is the review's own doing.
    let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
    assert!(
        nodes
            .iter()
            .any(|node| node["name"].as_str() == Some("acme")),
        "the review's fact reached the graph: {graph}"
    );
}

/// THE VENUE ROUTE, which is the one a page actually uses: `ui:turn.submit` with an
/// envelope reaches the booth by subscription, the turn draws without anyone pulling, the
/// frames are addressed to the device the envelope named, and the end is said as its own
/// event.
#[tokio::test]
async fn the_venue_route_draws_a_turn_nobody_pulls() {
    let endpoint = sse_server(vec!["hel", "lo"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";

    Realm::emit(
        &engine.realm,
        None,
        "ui:turn.submit",
        json!({
            "name": "ui:turn.submit",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": view_args("hi"),
        }),
    )
    .await
    .unwrap();

    // The end is the signal this leg has: the page's submit was an emit, so it cannot read
    // an answer — `ui:turn.done` is what stops its streaming state.
    let mut done = None;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        done = seen.all("ui:turn.done").into_iter().next();
        if done.is_some() {
            break;
        }
    }
    let done = done.expect("the turn said it was done");

    // Every emit carries the ACCOUNT that asked — one conversation, every device of theirs
    // (the venue performs the fan-out; a booth cannot enumerate devices, ADR-0018 §3) — and
    // names the event its payload is for. No channel, and no `sender`: the venue excludes a
    // sender from its own event's fan-out, so naming the asker there would send the answer to
    // everyone but the asker.
    //
    // The collector subscribes to the prefix, so it also sees the page's own request
    // (`ui:turn.submit`) — that one is the input, not the booth's speech, and the venue
    // drops it from the fan-out because it names a sender.
    let emits: Vec<Value> = seen
        .events()
        .into_iter()
        .filter(|event| event.get("name").and_then(Value::as_str) != Some("ui:turn.submit"))
        .collect();
    assert!(emits.len() >= 3, "frames + done: {emits:?}");
    for event in emits {
        assert_eq!(
            event.get("user").and_then(Value::as_str),
            Some(TEST_MEMBER),
            "an emit reaches the account that asked: {event}"
        );
        assert!(
            event.get("device").is_none(),
            "one address per emit — the account, not the connection: {event}"
        );
        assert!(
            event.get("sender").is_none(),
            "a booth's own speech names no sender: {event}"
        );
        assert!(
            event
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.starts_with("ui:")),
            "a payload the venue can route names its recipient event: {event}"
        );
    }
    assert_eq!(
        done.get("name").and_then(Value::as_str),
        Some("ui:turn.done")
    );

    // The frames: the first batch sets the stage (question, region, bubble) and patches the
    // region; every batch is a list of Accrete operations the renderer can draw.
    let batches: Vec<Vec<Value>> = seen
        .all("ui:turn")
        .into_iter()
        .filter_map(|e| e.get("data").and_then(Value::as_array).cloned())
        .collect();
    // The last batch is the FIELD: the turn and the rows it wrote, as one snapshot.
    assert_eq!(
        batches[3][0]["slot"], "scene",
        "what the turn just did is drawn in the scene: {:?}",
        batches[3]
    );
    assert_eq!(batches[3][0]["action"], "set", "a whole payload, diffed by node id");
    assert_eq!(
        batches[3][0]["data"]["nodes"][0]["id"], "7:1",
        "the turn is a node, keyed by its id"
    );
    assert_eq!(
        batches.len(),
        4,
        "the stage on the OPEN, then one batch per chunk (ADR-0010: the person's message is          drawn when they send it, not when the first token arrives): {batches:?}"
    );
    let open = &batches[0];
    assert_eq!(open.len(), 1, "the open draws exactly the person's bubble");
    assert_eq!(
        open[0]["slot"], "messages",
        "it lands in the conversation the APPLICATION declares — not a slot the caller named"
    );
    assert_eq!(
        open[0]["data"]["id"], "7:1_0",
        "the bubble is keyed by the turn: the id every later frame can group by"
    );
    assert_eq!(
        open[0]["data"]["attrs"]["selector"], "user",
        "appearance is the layout's item template, chosen by selector — no class list here"
    );
    assert_eq!(
        open[0]["data"]["children"][0]["slot"]["value"]["default"],
        "hi",
        "a text node's value IS `slot.value.default`; the legacy channel fields and `bind` map are gone"
    );
    // The reply's bubble is created WITH the first chunk (an empty one would linger if the
    // turn failed), then patched BY ROW — so two turns in flight cannot interleave.
    assert_eq!(batches[1].len(), 2, "append the reply bubble, then its text");
    assert_eq!(batches[1][0]["data"]["id"], "7:1_1");
    assert_eq!(batches[1][0]["data"]["attrs"]["selector"], "assistant");
    assert_eq!(batches[1][1]["action"], "patch");
    assert_eq!(batches[1][1]["id"], "7:1_1");
    assert_eq!(batches[1][1]["value"], "hel");
    assert_eq!(batches[2].len(), 1, "later chunks only patch");
    assert_eq!(batches[2][0]["value"], "lo");

    // And the exchange landed: the stream was live enough to be a turn.
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    assert_eq!(
        view.increment
            .last()
            .map(|(_, row)| row.content.clone())
            .unwrap_or_default(),
        "hello"
    );
}

/// The shell that answers `ui:connect` declares the CONVERSATION: one `tiles` over `messages`
/// (the `tiles` is what the retired `rack` became) whose item templates are the two bubbles,
/// picked by the `selector` a row carries. Without
/// this the turn's frames name a slot nobody's layout has — and a slot name the layout never
/// wrote is an error, not a new slot (fluxen ADR 0024's rule, from the other side).
#[tokio::test]
async fn the_shell_declares_the_conversation() {
    let endpoint = sse_server(vec!["hi"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";

    Realm::emit(
        &engine.realm,
        None,
        "ui:connect",
        json!({
            "name": "ui:connect",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": { "device": device },
        }),
    )
    .await
    .unwrap();

    let mut layout = None;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        layout = seen.all("ui:layout").into_iter().next();
        if layout.is_some() {
            break;
        }
    }
    let root = layout.expect("the shell answered the connection");
    let frames = root["data"].as_array().expect("the answer is an action list");

    // Find the conversation TILES anywhere in the tree: the retired `rack` is a `tiles` over a
    // list slot now, and this test cares that it exists and is wired to the slot the turn
    // writes, not where in the column it sits.
    fn find(node: &Value) -> Option<&Value> {
        if node["type"] == "tiles" && node["slot"]["value"]["name"] == "messages" {
            return Some(node);
        }
        if let Some(list) = node["children"].as_array() {
            for child in list {
                if let Some(found) = find(child) {
                    return Some(found);
                }
            }
        }
        if let Some(data) = node.get("data") {
            return find(data);
        }
        None
    }
    let messages = frames
        .iter()
        .find_map(find)
        .expect("the layout declares tiles over `messages`");

    // The item templates are the tiles' CHILDREN — the field `item` is gone, and a template is
    // matched on the row's own `selector`.
    let items = messages["children"]
        .as_array()
        .expect("its item templates");
    assert_eq!(
        items[0]["attrs"]["selector"], "user",
        "the person's bubble is picked by selector, so the application sends rows and no class list"
    );
    assert!(
        items[1]["attrs"].get("selector").is_none(),
        "the fallback template takes everything else — the reply, and whatever earns a bubble later: {items:?}"
    );

    // The OUTER FRAME: a bar over a PAGER. The pages are dictionary rows, so the assertion
    // walks the whole answer rather than one node.
    let all = frames;
    let root = all
        .iter()
        .find(|f| f["action"] == "create" && f["slot"] == "")
        .expect("the frame itself");
    let column = &root["data"];
    assert_eq!(
        column["attrs"]["class"][1], "col",
        "the page is a column: bar above, pager below"
    );
    let bar = &column["children"][0];
    assert_eq!(bar["attrs"]["class"][0], "--head", "the navigation bar comes first");
    assert_eq!(
        bar["children"][1]["type"], "select",
        "the bar switches pages from the tab rows: {bar:?}"
    );
    let pager = &column["children"][1];
    assert_eq!(
        pager["type"], "tiles",
        "the pager is the `tiles` that replaced the `pages` node"
    );
    assert_eq!(
        pager["attrs"]["window"]["size"], 1,
        "one page on stage at a time — `window` replaced the `pages` node's `display`"
    );
    assert_eq!(
        pager["attrs"]["step"]["slot"], "page",
        "which page is on stage is a slot the bar writes and `step` reads: {pager:?}"
    );
    assert_eq!(
        pager["slot"]["value"]["name"], "pages",
        "both pages stay in the slot, staged or not: a turn streams into `messages` while a form is filled"
    );

    // The platform's region is a `panel` now (the `float` is retired): an overlay triggered by
    // its slot being non-empty, its body bound to that same slot.
    let auth = &column["children"][2];
    assert_eq!(auth["type"], "panel", "the auth region is a panel: {auth:?}");
    assert_eq!(auth["attrs"]["place"], "viewport");
    assert_eq!(
        auth["attrs"]["state"], "bound",
        "non-empty means on screen — no trigger of its own"
    );
    assert_eq!(auth["slot"]["value"]["name"], "auth");

    let page = |id: &str| -> Value {
        all.iter()
            .find(|f| f["slot"] == "pages" && f["data"]["id"] == id)
            .unwrap_or_else(|| panic!("the `{id}` page is in the answer: {all:?}"))
            .clone()
    };
    let home = page("home");
    let areas: Vec<Value> = home["data"]["children"].as_array().unwrap().clone();
    assert_eq!(areas.len(), 2, "the home page is two areas: scene and conversation");
    // The widths are the bundle's CSS and the classes are the ones those rules name: the graph
    // absorbs the compression, the stream keeps its 620px basis (examples/yaml/00.main.yaml).
    assert_eq!(home["data"]["attrs"]["class"][1], "stage-split");
    assert_eq!(home["data"]["attrs"]["horizontal"], true);
    assert_eq!(areas[0]["attrs"]["class"][0], "stage-graph");
    assert_eq!(areas[1]["attrs"]["class"][0], "stage-stream", "{:?}", areas[1]);
    let left: Vec<Value> = areas[0]["children"].as_array().unwrap().clone();
    assert_eq!(left[0]["type"], "forcegraph", "the scene is the field: {:?}", left[0]);
    assert_eq!(
        left[0]["slot"]["value"]["name"], "scene",
        "and what it draws is data the deployment pushes, not a picture baked into the layout"
    );
    assert_eq!(left[1]["type"], "tiles", "under it a menu, in tiles: {:?}", left[1]);
    assert_eq!(
        left[1]["slot"]["value"]["name"], "menu",
        "where a channel list would sit in a conventional application"
    );
    assert_eq!(
        areas[1]["children"][0]["type"], "tiles",
        "the right area is the conversation, drawn as tiles over its slot: {:?}",
        areas[1]
    );
    assert_eq!(
        areas[1]["children"][0]["slot"]["value"]["name"], "messages",
        "the right area is the conversation: {:?}",
        areas[1]
    );
    assert_eq!(
        page("manage")["data"]["id"], "manage",
        "management is its own page, not a panel over the conversation"
    );
}

/// A fresh deployment has no rows, and that is a NAMED error (ADR-0007 §5): the turn says which
/// document and which keys are missing, instead of falling back to an environment variable.
#[tokio::test]
async fn a_turn_without_a_settings_row_names_what_is_missing() {
    let (engine, seen) = boot_bare().await;
    let failure = run_turn(&engine, &seen, turn_args("hi")).await.unwrap_err();
    assert!(failure.contains("no settings row"), "{failure}");
    assert!(failure.contains("store_url"), "the refusal names the keys: {failure}");
    assert!(
        failure.contains("default_model"),
        "and the model the settings must point at: {failure}"
    );
}

// ── The task loop: a task opened in one turn is the next turn's starting point ────────────────
//
// k10r ADR-0021 · ADR-0004's task group, from this side of the seam. What is real: k10r's
// mem-server, both guests, the realm. What is stubbed: the model — an SSE server that opens a task
// once and then REFUSES to answer any later round unless the prompt it was handed already carries
// the work.
//
// The assertion is on the MODEL's view, not on a store read and not on a log line: a store that
// holds a task nobody is told about is the failure this feature exists to end, and only the body
// the model receives can tell "the task is stored" from "the task is KNOWN".

const TASK: &str = "ship-the-face-change";
const NEXT: &str = "read the diff before the split";

/// Does any SYSTEM message carry this text? The owed-work block rides a system message beside the
/// store's rendered memory, so that is where a client-side promise would have to show up.
fn saw_system(parsed: &Value, needle: &str) -> bool {
    parsed["messages"]
        .as_array()
        .map(|messages| {
            messages.iter().any(|message| {
                message["role"] == "system"
                    && message["content"]
                        .as_str()
                        .map(|content| content.contains(needle))
                        .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// The stub's way of failing a turn that forgot the work: an HTTP 500, which the provider reports
/// as the turn's error — so the reason lands in the failure text instead of in a log nobody reads.
fn refusal(why: &str) -> axum::response::Response {
    axum::response::Response::builder()
        .status(500)
        .body(axum::body::Body::from(why.to_string()))
        .unwrap()
}

/// The model, as a stub: round 0 opens a task and stops, round 1 ends that turn, and every later
/// round is a NEW turn that refuses to answer unless its prompt knows the work.
async fn sse_server_tasks() -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let rounds = Arc::new(std::sync::Mutex::new(0usize));
    let recorder = seen.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let seen = recorder.clone();
            let rounds = rounds.clone();
            async move {
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let index = {
                    let mut n = rounds.lock().unwrap();
                    let index = *n;
                    *n += 1;
                    index
                };
                seen.lock().unwrap().push(parsed.clone());

                let open = json!({"choices": [{"delta": {"tool_calls": [{
                    "id": "c0",
                    "type": "function",
                    "function": {
                        "name": "open_task",
                        "arguments": json!({ "name": TASK, "next": NEXT }).to_string(),
                    }
                }]}}]});
                let say = |text: &str| json!({"choices": [{"delta": {"content": text}}]});

                let payload = match index {
                    0 => open,
                    // The round after the tool call: the door's answer came back, so this turn may
                    // end.
                    1 => say("opened it"),
                    // Turn 2, first round: the task must already be in view.
                    2 => {
                        if !saw_system(&parsed, TASK) || !saw_system(&parsed, "open") {
                            return refusal("turn 2's prompt never carried the open task");
                        }
                        if !saw_system(&parsed, NEXT) {
                            return refusal("turn 2's prompt lost the next action");
                        }
                        say("still open")
                    }
                    // Turn 3, first round: the task moved to `doing` in between.
                    3 => {
                        if !saw_system(&parsed, "doing") {
                            return refusal("turn 3's prompt dropped the work in progress");
                        }
                        say("in flight")
                    }
                    _ => say(""),
                };

                let sse = format!("data: {payload}\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

/// Three turns in one session: the third one exists because the first prompt asked the store for
/// `state=open` only, so moving a task to `doing` dropped the work actually in flight out of view —
/// the one kind of work the agent then could not see.
#[tokio::test]
async fn a_task_opened_in_one_turn_is_the_next_turns_starting_point() {
    let (endpoint, bodies) = sse_server_tasks().await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    // Turn 1: the model opens a task through its own door.
    let first = run_turn(
        &engine,
        &seen,
        turn_args("remember this work: ship the face change"),
    )
    .await
    .unwrap();
    assert_eq!(first.join(""), "opened it");

    // The door really wrote it: a vertex in the fact graph plus its sheet.
    let url = format!("{store_url}/tasks/37?state=open");
    let open: Value = tokio::task::spawn_blocking(move || {
        ureq::get(&url)
            .call()
            .expect("the task door answers")
            .into_body().read_json::<Value>()
            .unwrap()
    })
    .await
    .unwrap();
    let tasks = open.as_array().expect("a list of tasks");
    assert_eq!(tasks.len(), 1, "one task was opened: {open}");
    assert_eq!(tasks[0]["name"], TASK);
    assert_eq!(tasks[0]["next"], NEXT);
    assert_eq!(tasks[0]["state"], "open");
    let id = tasks[0]["task_id"]
        .as_str()
        .expect("a task uuid")
        .to_string();

    // Turn 2: nothing was said about the task here, so the only way the stub can see it is k10r's
    // list reaching the prompt.
    let second = run_turn(&engine, &seen, turn_args("what am I working on?"))
        .await
        .unwrap();
    assert_eq!(second.join(""), "still open");

    // Turn 3: the task moves to `doing` between turns — what a model does when it starts the work —
    // and the prompt must still carry it.
    let move_url = format!("{store_url}/tasks/37/{id}/move");
    tokio::task::spawn_blocking(move || {
        ureq::post(&move_url)
            .send_json(json!({ "state": "doing" }))
            .expect("the move door answers");
    })
    .await
    .unwrap();
    let third = run_turn(&engine, &seen, turn_args("keep going"))
        .await
        .unwrap();
    assert_eq!(third.join(""), "in flight");

    // And the reason to read the bodies at all: four real inference requests, and the task was not
    // in the prompt that created it.
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(
        bodies.len(),
        4,
        "two rounds for turn 1, one each for turns 2 and 3"
    );
    assert!(
        !saw_system(&bodies[0], TASK),
        "turn 1 opened the task, so it could not have been in its own prompt"
    );
}


// ── The configuration door: a fresh deployment can be set up from OUTSIDE the process ─────────
//
// gravity ADR-0007 put the deployment facts in the type's own namespace as ROWS, which left a new
// question the code answered only for in-process tests: how does a real deployment write them? The
// answer this booth chose is the same one its turn chose — an EVENT, behind the auth declaration
// prism's gate reads — so this test drives it exactly as a venue would, and then proves a turn
// runs on rows nobody seeded in-process.

#[tokio::test]
async fn a_fresh_deployment_is_configured_through_its_own_door() {
    let endpoint = sse_server(vec!["hel", "lo"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot_bare().await;

    // Before anyone configures it: the turn refuses BY NAME, and the name says what to write.
    let failure = start_turn(&engine, turn_args("hi")).await.unwrap_err();
    assert!(
        failure.contains("no settings row"),
        "a fresh deployment says which row is missing: {failure}"
    );

    // The door writes the model recipe first, because `settings` names it by id.
    drive(
        &engine,
        "save",
        json!({
            "collection": "models",
            "id": 1,
            "doc": {
                "alias": "default",
                "endpoint": endpoint,
                "model": "test-model",
                "key_env": "GRAVITY_TEST_KEY",
                "weight": 1,
                "enabled": 1,
            },
        }),
    )
    .await
    .expect("the model row is written");

    drive(
        &engine,
        "save",
        json!({
            "collection": "settings",
            "id": 1,
            "doc": {
                "store_url": store_url,
                "memory_scope": 37,
                "memory_format": "plaintext",
                "default_model": 1,
            },
        }),
    )
    .await
    .expect("the settings row is written");

    // A BOOTH THAT REFUSES SAYS WHY, and refuses by name: a collection a deployment cannot
    // configure is not a store API, and a partial document is caught here rather than by a turn
    // that dies mid-flight.
    let wrong = drive(
        &engine,
        "save",
        json!({ "collection": "tasks", "id": 1, "doc": {} }),
    )
    .await
    .unwrap_err();
    assert!(wrong.contains("not a collection a deployment configures"), "{wrong}");

    let partial = drive(
        &engine,
        "save",
        json!({ "collection": "settings", "id": 2, "doc": { "store_url": "http://x" } }),
    )
    .await
    .unwrap_err();
    for key in ["memory_scope", "memory_format", "default_model"] {
        assert!(partial.contains(key), "the refusal names `{key}`: {partial}");
    }

    // And now the deployment works, on rows that only ever came through the door.
    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .expect("a configured deployment runs a turn");
    assert_eq!(deltas.join(""), "hello");

    // Both ends were SAID, not returned: the door has no answer a venue could read.
    settle(&seen).await;
    let events: Vec<String> = seen
        .events()
        .iter()
        .filter_map(|frame| frame.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert!(
        events.contains(&"ui:gravity-model.saved".to_string()),
        "the save is answered as an event: {events:?}"
    );
    assert!(
        events.contains(&"ui:gravity-model.error".to_string()),
        "and a refusal is too: {events:?}"
    );
    // The fact above is for programs. A person only ever sees the renderer's tree, and a non-list
    // payload lands in a slot nobody binds — so the same refusal also rides into the notice area as
    // a row.
    let said = seen
        .events()
        .iter()
        .rev()
        .find(|envelope| envelope["name"] == "ui:gravity-model.notice")
        .and_then(|envelope| envelope["data"].as_array().cloned())
        .expect("a refusal says a line on screen too");
    assert_eq!(said.len(), 1, "one line per refusal: {said:?}");
    assert_eq!(said[0]["action"], "append", "{said:?}");
    assert_eq!(said[0]["slot"], "notice", "{said:?}");
    assert!(
        said[0]["data"]["id"].as_str().is_some(),
        "a row without an id is a row the renderer refuses: {said:?}"
    );
    let line = said[0]["data"]["children"][0]["slot"]["value"]["default"]
        .as_str()
        .unwrap_or_default();
    assert!(
        line.contains("memory_scope"),
        "the line names what was wrong: {line}"
    );
}


// ── The screen: the forms that emit the save event ────────────────────────────────────────────
//
// ADR-0007 §4 says management is a VIEW, and the door above is only the performing half. This is
// the drawing half: `ui:gravity-model` answers with one batch of frames — a form per table, each
// submitting to `gravity-model.save` with the BARE event name (a page's uplink carries no marker;
// the venue adds `ui:` on the way in).

/// The frames the screen answered with. The collector stores the whole envelope a booth emits
/// (`{name, device?, data}`), so the frames ride under `data` and its shape is what tells a screen
/// batch apart from a turn's deltas.
fn screen_frames(seen: &Seen) -> Vec<Value> {
    seen.events()
        .iter()
        .filter_map(|envelope| {
            envelope
                .get("data")
                .filter(|data| data.is_array())
                .and_then(Value::as_array)
                .cloned()
        })
        .next_back()
        .unwrap_or_default()
}

/// The `tiles` bound to a source slot, wherever a tree hides it — the notice area is a sibling
/// of the forms, and a screen is a tree, so the test asks for the container by what it reads
/// rather than by path. (`tiles` is what the retired `rack` became; a node reads a slot through
/// its `slot.value` now, not through a `bind` map.)
fn tiles_reading(node: &Value, source: &str) -> Option<Value> {
    let reads = node
        .get("slot")
        .and_then(|v| v.get("value"))
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        == Some(source);
    if node.get("type").and_then(Value::as_str) == Some("tiles") && reads {
        return Some(node.clone());
    }
    for child in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        if let Some(found) = tiles_reading(child, source) {
            return Some(found);
        }
    }
    None
}

/// Every `bundle` under a tree, depth first: the screen nests its forms in a page, so the test
/// asks for the bundles rather than for a positional path into the layout. A `bundle` is what
/// the retired `form` node became — it packs its fields into one object and owns the exit.
fn bundles_in(node: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    if node.get("type").and_then(Value::as_str) == Some("bundle") {
        out.push(node.clone());
    }
    for child in node.get("children").and_then(Value::as_array).into_iter().flatten() {
        out.extend(bundles_in(child));
    }
    out
}

/// A bundle field's prefilled value: the field is an `input` named by its own `tag`, and what it
/// offers is its `slot.value.default` (the per-field `{data, payload}` wrapper is gone).
fn field_default(form: &Value, field: &str) -> Value {
    form["children"]
        .as_array()
        .and_then(|children| {
            children.iter().find(|child| {
                child["tag"].as_str() == Some(field)
            })
        })
        .map(|child| child["slot"]["value"]["default"].clone())
        .unwrap_or(Value::Null)
}

/// ONE CLICK, as the venue delivers it: the bundle's packed `{tag: value}` under `data`, and the
/// bundle's own `id` in the envelope — `<collection>:<row>` is the address of the row, never a
/// field. Returns nothing: a save's consequence is the rows, which the screen re-draws.
async fn click_save(engine: &Engine, seen: &Seen, address: &str, values: Value) {
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";
    Realm::emit(
        &engine.realm,
        None,
        "ui:gravity-model.save",
        json!({
            "name": "ui:gravity-model.save",
            "device": device,
            "id": address,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": values,
        }),
    )
    .await
    .unwrap();
    settle(seen).await;
}

#[tokio::test]
async fn the_screen_draws_the_forms_that_write_the_rows() {
    let endpoint = sse_server(vec!["hi"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot_bare().await;

    // AN UNCONFIGURED DEPLOYMENT STILL DRAWS: a screen that refuses to render is one nobody can use
    // to configure anything, so empty rows produce empty forms.
    drive(&engine, "screen", json!({}))
        .await
        .expect("a screen draws on a fresh deployment");
    settle(&seen).await;
    let frames = screen_frames(&seen);
    assert_eq!(
        frames.len(),
        5,
        "one tree, two pages keyed by id and two bar items — nothing per table: {frames:?}"
    );
    assert_eq!(frames[0]["action"], "create", "{}", frames[0]);
    // The pages carry `id`s, so asking twice REPLACES them (row identity) instead of stacking a
    // second set of forms — the reason the old screen had to rebuild the whole tree.
    let pages: Vec<&Value> = frames.iter().filter(|f| f["slot"] == "pages").collect();
    assert_eq!(pages.len(), 2, "home and management: {pages:?}");
    assert!(pages.iter().all(|p| p["data"]["id"].is_string()));
    // TWO save forms, and not the header's: the control that ASKS for the screen is a bundle too,
    // whose uplink is the request (`gravity-model`). The save bundles are the ones whose `dest`
    // names the save event. They live on the management PAGE now, so the search covers every
    // frame's tree.
    let forms: Vec<Value> = frames.iter().flat_map(|f| bundles_in(&f["data"]))
        .filter(|f| f["dest"]["value"]["name"] == "gravity-model.save")
        .collect();
    assert_eq!(forms.len(), 2, "one bundle per table: {forms:?}");
    let notice = tiles_reading(&frames[0]["data"], "notice")
        .expect("the screen draws a notice area: a refusal has to reach a person, not only a log");
    assert_eq!(
        notice["attrs"]["window"]["size"], 1,
        "one line on stage at a time — `window` replaced the rack's `view.layout`: {notice}"
    );
    assert_eq!(
        notice["attrs"]["step"]["timer"], 6000,
        "turned over on a clock — `step` replaced the rack's `view.play`/`every`: {notice}"
    );
    let (models, settings) = (&forms[0], &forms[1]);
    // THE ADDRESS IS THE BUNDLE'S `id` (`<collection>:<row>`), so the pair that used to ride two
    // `text` nodes bound as form fields now travels with the submission and cannot be retyped.
    assert_eq!(models["id"], "models:1", "{models:?}");
    assert_eq!(
        settings["id"], "settings:1",
        "settings is row 1 by construction: {settings:?}"
    );
    assert_eq!(
        settings["attrs"]["submit"],
        json!(["button"]),
        "a settings form sends on the button, not on Enter: {settings:?}"
    );
    // The row's fields are the inputs, each named by its own `tag` — the name the bundle packs.
    let tagged: Vec<&str> = models["children"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|child| child["tag"].as_str())
        .collect();
    assert_eq!(
        tagged,
        ["alias", "endpoint", "model", "key_env", "weight", "enabled"],
        "the model form offers its row's keys, in order: {models:?}"
    );
    for field in ["endpoint", "model", "key_env"] {
        assert_ne!(
            field_default(models, field),
            Value::Null,
            "the model form offers `{field}`"
        );
    }

    // A CLICK SENDS THE BUNDLE'S PACK, not the row shape: `{tag: value}` under `data`, with the
    // row's ADDRESS in the envelope's `id` (`models:1`). A number input sends a float and the
    // declared width is 8 bytes, so the door coerces in one place.
    click_save(
        &engine,
        &seen,
        "models:1",
        json!({
            "alias": "default",
            "endpoint": endpoint,
            "model": "test-model",
            "key_env": "GRAVITY_TEST_KEY",
            "weight": 1.0,
            "enabled": 1.0,
        }),
    )
    .await;
    click_save(
        &engine,
        &seen,
        "settings:1",
        json!({
            "store_url": store_url,
            "memory_scope": 37.0,
            "memory_format": "plaintext",
            "default_model": 1.0,
        }),
    )
    .await;
    let saved = seen.all("ui:gravity-model.saved");
    assert_eq!(
        saved.len(),
        2,
        "both clicks were written, not refused: {saved:?}"
    );

    // And the screen now shows what the rows hold: the same tree, the current values. Asking a
    // second time REPLACES the root, so this is also the regression guard against a screen that
    // stacked a second set of forms on every ask.
    drive(&engine, "screen", json!({}))
        .await
        .expect("a configured deployment re-draws");
    settle(&seen).await;
    let frames = screen_frames(&seen);
    assert_eq!(
        frames.iter().filter(|f| f["action"] == "create").count(),
        1,
        "one tree per answer — the rest are the pages and the bar's items: {frames:?}"
    );
    let redrawn: Vec<Value> = frames.iter().flat_map(|f| bundles_in(&f["data"]))
        .filter(|f| f["dest"]["value"]["name"] == "gravity-model.save")
        .collect();
    assert_eq!(redrawn.len(), 2, "the second ask did not stack a second pair: {redrawn:?}");
    let (models, settings) = (&redrawn[0], &redrawn[1]);
    assert_eq!(field_default(models, "endpoint"), Value::String(endpoint.clone()));
    assert_eq!(field_default(models, "model"), "test-model");
    assert_eq!(field_default(settings, "store_url"), Value::String(store_url.clone()));
    assert_eq!(field_default(settings, "memory_scope"), 37.0);

    // The turn runs on what the screen wrote — one deployment, configured by clicking.
    let deltas = run_turn(&engine, &seen, turn_args("hi"))
        .await
        .expect("a click-configured deployment runs a turn");
    assert_eq!(deltas.join(""), "hi");
}

/// A round that asks for a `human`-nature tool is a COLD call: it may not come
/// back for minutes, so the transcript stops carrying payloads it has already
/// consumed. Everything FINISHED collapses into the net-effect line the history
/// uses; the round about to run stays raw, because its results are what the next
/// inference reasons over. This is PLAN Phase 2.5's cold half as the runtime can
/// hold it today — `nature` had no reader at all before this.
#[tokio::test]
async fn a_cold_call_compacts_the_rounds_it_already_used() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let hits_for_route = hits.clone();
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let mut sse = String::new();
                match n {
                    0 => sse.push_str(
                        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"resolve_skills","arguments":"{\"query\":\"pdf\"}"}}]}}]}"#,
                    ),
                    1 => sse.push_str(
                        r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c2","type":"function","function":{"name":"open_task","arguments":"{\"name\":\"cold-alpha\"}"}}]}}]}"#,
                    ),
                    _ => sse.push_str(r#"data: {"choices":[{"delta":{"content":"done"}}]}"#),
                }
                sse.push_str("\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("look it up, then log it"))
        .await
        .unwrap();
    assert_eq!(deltas.join(""), "done");

    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3, "three inference rounds");

    // The round AFTER the fast call knows nothing of a cold call yet: the raw
    // pairing is intact.
    let second: Value = serde_json::from_str(&bodies[1]).unwrap();
    let before = second["messages"].as_array().unwrap();
    assert!(
        before.iter().any(|m| m.get("tool_call_id").and_then(Value::as_str) == Some("c1")),
        "no compaction before a cold call is dispatched: {before:#?}"
    );

    // The round after the COLD call: the finished fast round is a line, not a
    // payload pair.
    let third: Value = serde_json::from_str(&bodies[2]).unwrap();
    let after = third["messages"].as_array().unwrap();
    assert!(
        !after
            .iter()
            .any(|m| m.get("tool_call_id").and_then(Value::as_str) == Some("c1")),
        "the finished round's tool message is gone: {after:#?}"
    );
    assert!(
        after.iter().any(|m| {
            m.get("role").and_then(Value::as_str) == Some("system")
                && m.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.starts_with("[tool] resolve_skills "))
        }),
        "the finished round is a net-effect line: {after:#?}"
    );
    // The round dispatched right now stays raw.
    assert!(
        after
            .iter()
            .any(|m| m.get("tool_call_id").and_then(Value::as_str) == Some("c2")),
        "the cold round's own result is not compacted: {after:#?}"
    );

    // And the history still holds one row per successful call, compaction or not.
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface.fetch_session(7, gravity_core::surface::default_member(), None).await.unwrap();
    let rows: Vec<(Option<String>, String)> = view
        .increment
        .iter()
        .map(|(_, m)| (m.role.clone(), m.content.clone()))
        .collect();
    assert_eq!(rows.len(), 4, "question + two calls + answer: {rows:#?}");
    assert!(rows[1].1.starts_with("[tool] resolve_skills "));
    assert!(rows[2].1.starts_with("[tool] open_task "));
}

/// A turn that only calls `fast` tools is never compacted: their results are what
/// the next inference reasons over, and PLAN Phase 2.5 says "zero flushes" unless
/// the declaration says the call is cold.
#[tokio::test]
async fn a_fast_only_turn_keeps_its_raw_results() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let hits_for_route = hits.clone();
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let n = hits_for_route.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let mut sse = String::new();
                if n < 2 {
                    let id = if n == 0 { "c1" } else { "c2" };
                    sse.push_str(&format!(
                        r#"data: {{"choices":[{{"delta":{{"tool_calls":[{{"index":0,"id":"{id}","type":"function","function":{{"name":"resolve_skills","arguments":"{{\"query\":\"x\"}}"}}}}]}}}}]}}"#
                    ));
                } else {
                    sse.push_str(r#"data: {"choices":[{"delta":{"content":"done"}}]}"#);
                }
                sse.push_str("\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{addr}");
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args("look it up twice")).await.unwrap();
    assert_eq!(deltas.join(""), "done");

    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3, "three inference rounds");
    let third: Value = serde_json::from_str(&bodies[2]).unwrap();
    let after = third["messages"].as_array().unwrap();
    assert!(
        after
            .iter()
            .any(|m| m.get("tool_call_id").and_then(Value::as_str) == Some("c1")),
        "a fast-only turn is never flushed: {after:#?}"
    );
}

/// HOSTED, the shell is ONE REGION of the venue's frame (prism ADR-0019): the same tree, a different
/// address. A `create` here would replace the root and erase the navigation and every other island
/// in the page, so the address is the whole difference — and this is where it is locked.
#[tokio::test]
async fn a_hosted_shell_sets_its_region_instead_of_replacing_the_page() {
    let endpoint = sse_server(vec!["hi"]).await;
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &endpoint).await;
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";

    Realm::emit(
        &engine.realm,
        None,
        "ui:connect",
        json!({
            "name": "ui:connect",
            "device": device,
            // The venue says a frame exists. The booth does not check the page (it has no page) and
            // does not guess: the flag is the one fact it needs.
            "shell": true,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": { "device": device, "islands": ["gravity_turn"] },
        }),
    )
    .await
    .unwrap();

    let mut layout = None;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        layout = seen.all("ui:layout").into_iter().next();
        if layout.is_some() {
            break;
        }
    }
    let root = layout.expect("the shell answered the connection");
    let frames = root["data"].as_array().expect("the answer is an action list");
    let head = &frames[0];
    assert_eq!(head["action"], "set", "hosted: a region, not the root — {head}");
    assert_eq!(
        head["slot"], "",
        "the booth addresses \"my surface\" and the VENUE names it (prism ADR-0019): an application \
         that spelled the prefix itself would be spelling a name it was never told: {head}"
    );
    assert_eq!(head["data"]["type"], "frame", "the tree travels unchanged");
}

/// A CONTEXT'S TURN CARRIES NO TRANSCRIPT (ADR-0015 §3): the rows exist for the people watching,
/// and the model gets the current message plus its procedures and memory. A person's turn is the
/// other way round — for them the history IS the conversation.
#[tokio::test]
async fn a_context_turn_is_not_given_the_history_a_person_turn_is() {
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &format!("http://{addr}")).await;

    // A PERSON FIRST: their turn is a conversation, and its rows are history from then on.
    run_turn(&engine, &seen, turn_args("first words")).await.unwrap();
    let first = bodies.lock().unwrap().last().cloned().expect("a request");
    assert!(first.contains("first words"), "the user says it: {first}");

    // A CONTEXT: an agent the store has never met, registered by the name it brings. It writes in
    // the same channel — and is NOT handed the conversation it did not have.
    let mut context_args = turn_args("now");
    context_args["member_id"] = json!(CONTEXT_MEMBER);
    context_args["member_name"] = json!("drift check");
    run_turn(&engine, &seen, context_args).await.unwrap();
    let context_prompt = bodies.lock().unwrap().last().cloned().expect("a request");
    assert!(
        context_prompt.contains("now"),
        "the current message is always there: {context_prompt}"
    );
    assert!(
        !context_prompt.contains("first words"),
        "a context is not fed the transcript: {context_prompt}"
    );

    // A PERSON, in the same channel: the history rides.
    run_turn(&engine, &seen, turn_args("and now me")).await.unwrap();
    let person_prompt = bodies.lock().unwrap().last().cloned().expect("a request");
    assert!(
        person_prompt.contains("first words"),
        "a person's turn is the conversation: {person_prompt}"
    );
}

/// A PERSON'S LINE IS THE SOLO ONE. With no `channel_id` in the args the engine looks the
/// conversation up, and the lookup used to be "the first channel this member is in" — true while a
/// member had one channel, wrong the moment an agent can add a person to the channel it works in.
/// The store now says which channel is somebody's own, and that is the one a person's turn lands in.
#[tokio::test]
async fn a_persons_turn_lands_in_their_own_line_not_the_first_channel_they_are_in() {
    let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let bodies_for_route = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |request: axum::extract::Request| {
            let bodies = bodies_for_route.clone();
            async move {
                let bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                bodies
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&bytes).to_string());
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &format!("http://{addr}")).await;

    // The MACHINE's channel first (lower id), the person's own line second — the order that made
    // "first" answer with somebody else's channel. Both hold the person, as a supervisor is held.
    let app_id = "4f1b6c1e-0d3a-5f2b-9c47-6a1d0e5b8c22";
    for (channel, scene, solo) in [(2u64, "context", 0u8), (3, "conversation", 1)] {
        let open_url = format!("{store_url}/channels/{channel}");
        let join_url = format!("{store_url}/channels/{channel}/members");
        tokio::task::spawn_blocking(move || {
            ureq::post(&open_url)
                .send_json(json!({
                    "app_id": app_id, "scene": scene, "created_ms": 5u64, "solo": solo
                }))
                .unwrap();
            ureq::post(&join_url)
                .send_json(json!({
                    "member_id": TEST_MEMBER, "display_name": "Alice", "role": 0u8,
                    "since_ms": 1u64
                }))
                .unwrap();
        })
        .await
        .unwrap();
    }

    // No `channel_id`: this is the path where the engine asks the store instead of guessing.
    let mut args = turn_args("my own words");
    args.as_object_mut().unwrap().remove("channel_id");
    run_turn(&engine, &seen, args).await.unwrap();

    let rows: Vec<Value> = tokio::task::spawn_blocking(move || {
        let resp = ureq::get(&format!("{store_url}/channels/3/messages"))
            .call()
            .unwrap();
        serde_json::from_reader::<_, Vec<Value>>(resp.into_body().into_reader()).unwrap()
    })
    .await
    .unwrap();
    // Two rows: the question and the answer, both in the person's own line.
    assert_eq!(rows.len(), 2, "the turn wrote into the person's own line: {rows:?}");
    assert_eq!(rows[0]["content"], "my own words");
    assert_eq!(rows[1]["role"], "assistant");
}

/// THE CHANNEL FOLLOWS THE SPEAKER, NOT THE PERSON WHO LOGGED IN. A context run from a page's
/// session arrives stamped as the operator and declares a different identity; resolving the
/// channel from the stamp put the context's rows in the operator's own line — two narrators on
/// one transcript (ADR-0015 §7). Who speaks is decided first, and the channel is resolved from
/// THAT.
#[tokio::test]
async fn a_context_speaks_in_its_own_line_not_in_the_operators() {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(|| async {
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            axum::response::Response::builder()
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from(sse))
                .unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &format!("http://{addr}")).await;

    // The operator's own line, already holding one row: whatever else happens, a context's turn
    // must not add to it.
    let operator_line = 5u64;
    let app_id = "4f1b6c1e-0d3a-5f2b-9c47-6a1d0e5b8c22";
    let store = store_url.clone();
    tokio::task::spawn_blocking(move || {
        ureq::post(&format!("{store}/channels/{operator_line}"))
            .send_json(json!({
                "app_id": app_id, "scene": "conversation", "created_ms": 5u64, "solo": 1u8
            }))
            .unwrap();
        ureq::post(&format!("{store}/channels/{operator_line}/members"))
            .send_json(json!({
                "member_id": TEST_MEMBER, "display_name": "Alice", "role": 0u8, "since_ms": 1u64
            }))
            .unwrap();
        ureq::post(&format!("{store}/channels/{operator_line}/messages"))
            .send_json(json!({
                "ts_ms": 1_000u64, "sub": 0u16, "role": 0u8, "kind": 0u8,
                "content": "my own words", "sender": TEST_MEMBER
            }))
            .unwrap();
    })
    .await
    .unwrap();

    // A page-shaped envelope: the venue stamps the operator, the args declare a context.
    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";
    let mut args = turn_args("work to do");
    args.as_object_mut().unwrap().remove("channel_id");
    args["member_id"] = json!(CONTEXT_MEMBER);
    args["member_name"] = json!("drift check");
    Realm::emit(
        &engine.realm,
        None,
        "ui:turn.submit",
        json!({
            "name": "ui:turn.submit",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER },
            "data": args,
        }),
    )
    .await
    .unwrap();
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        if !seen.all("ui:turn.delta").is_empty() && !seen.all("ui:turn.end").is_empty() {
            break;
        }
    }

    let store = store_url.clone();
    let (own_rows, own_line, operators_rows) = tokio::task::spawn_blocking(move || {
        let read = |path: String| -> Vec<Value> {
            let resp = ureq::get(&format!("{store}{path}")).call().unwrap();
            serde_json::from_reader(resp.into_body().into_reader()).unwrap()
        };
        let directory: Vec<Value> = read("/members?name=drift%20check".into());
        let agent = directory[0]["member_id"].as_str().unwrap().to_string();
        let lines: Vec<Value> = read(format!("/members/{agent}/channels"));
        let line = lines[0]["channel_id"].as_u64().unwrap();
        (
            read(format!("/channels/{line}/messages")),
            line,
            read(format!("/channels/{operator_line}/messages")),
        )
    })
    .await
    .unwrap();

    assert_ne!(own_line, operator_line, "a context has a line of its own");
    assert_eq!(
        operators_rows.len(),
        1,
        "the operator's line did not grow: {operators_rows:?}"
    );
    assert_eq!(
        own_rows[0]["sender"], "6f1d3d0e-0000-4000-8000-0000000000cc",
        "the rows belong to the context: {own_rows:?}"
    );
}

/// A PERSON'S ROW IS BORN NAMED, when the venue says what the account is called. The name is the
/// venue's (it holds the account registry) and it arrives on the envelope; the booth passes it into
/// the member row it creates and stores nothing of its own. Without this a transcript of a person's
/// first line is a wall of `member-<uuid>`.
#[tokio::test]
async fn a_persons_row_is_named_by_the_venue_not_by_the_booth() {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(|| async {
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            axum::response::Response::builder()
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from(sse))
                .unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &format!("http://{addr}")).await;

    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5b";
    let mut args = turn_args("what is this");
    args.as_object_mut().unwrap().remove("channel_id");
    Realm::emit(
        &engine.realm,
        None,
        "ui:turn.submit",
        json!({
            "name": "ui:turn.submit",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER, "display_name": "Alice" },
            "data": args,
        }),
    )
    .await
    .unwrap();
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        if !seen.all("ui:turn.delta").is_empty() && !seen.all("ui:turn.end").is_empty() {
            break;
        }
    }

    let store = store_url.clone();
    let (member, rows) = tokio::task::spawn_blocking(move || {
        let read = |path: String| -> Value {
            let resp = ureq::get(&format!("{store}{path}")).call().unwrap();
            serde_json::from_reader(resp.into_body().into_reader()).unwrap()
        };
        let member = read(format!("/members/{TEST_MEMBER}"));
        let lines = read(format!("/members/{TEST_MEMBER}/channels?solo=1"));
        let line = lines[0]["channel_id"].as_u64().unwrap();
        (member, read(format!("/channels/{line}/messages")))
    })
    .await
    .unwrap();

    assert_eq!(member["display_name"], "Alice", "the venue's name: {member}");
    assert_eq!(rows[0]["sender_name"], "Alice", "{rows:?}");
}

/// A RENAME LANDS ON THE NEXT TURN, and it does not create a second membership. The venue states the
/// account's name every time it stamps a page, so the booth re-states the speaker on every turn; what
/// the store does with that is take the newer name and keep the FIRST `since` (k10r ADR-0009 §1).
#[tokio::test]
async fn a_rename_reaches_the_row_without_touching_since() {
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(|| async {
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            axum::response::Response::builder()
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from(sse))
                .unwrap()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let store_url = mem_server().await;
    let (engine, seen) = boot(&store_url, &format!("http://{addr}")).await;

    let device = "0f9a7c1e-2b3d-4e5f-8a9b-0c1d2e3f4a5c";
    let say = |name: &'static str| {
        let mut args = turn_args("hello");
        args.as_object_mut().unwrap().remove("channel_id");
        json!({
            "name": "ui:turn.submit",
            "device": device,
            "sender": { "device": device, "user": TEST_MEMBER, "display_name": name },
            "data": args,
        })
    };
    async fn get(url: String) -> Value {
        tokio::task::spawn_blocking(move || {
            let resp = ureq::get(&url).call().unwrap();
            serde_json::from_reader(resp.into_body().into_reader()).unwrap()
        })
        .await
        .unwrap()
    }
    let mut since = 0u64;
    for (round, name) in ["Alice", "Alicia"].into_iter().enumerate() {
        let before = seen.len();
        Realm::emit(&engine.realm, None, "ui:turn.submit", say(name))
            .await
            .unwrap();
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if seen.len() > before && !seen.all("ui:turn.end").is_empty() {
                break;
            }
        }
        // Give the exchange write (the turn's own k10r calls) the moment it needs before reading.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let lines = get(format!("{store_url}/members/{TEST_MEMBER}/channels")).await;
        assert_eq!(
            lines.as_array().unwrap().len(),
            1,
            "round {round}: one line, one membership: {lines}"
        );
        let now = lines[0]["since_ms"].as_u64().unwrap();
        if round == 0 {
            assert!(now > 0, "the first turn set it: {lines}");
            since = now;
        } else {
            assert_eq!(now, since, "a re-statement does not move `since`");
        }
    }

    let url = store_url.clone();
    let member = tokio::task::spawn_blocking(move || -> Value {
        let resp = ureq::get(&format!("{url}/members/{TEST_MEMBER}"))
            .call()
            .unwrap();
        serde_json::from_reader(resp.into_body().into_reader()).unwrap()
    })
    .await
    .unwrap();

    assert_eq!(
        member["display_name"], "Alicia",
        "the venue's latest statement about the name is the one stored: {member}"
    );

}

/// The keyword embedder: `alpha` / `beta` land on their own node, anything
/// else on nothing. A stand-in for the model, so the utterance-keyed
/// background (k10r ADR-0031 §6) can land in a test.
struct KeywordEmbedder;

impl mem_core::Embedder for KeywordEmbedder {
    fn dims(&self) -> usize {
        3
    }

    fn embed(&self, text: &str) -> Result<Vec<f32>, mem_core::EmbedError> {
        let lowered = text.to_ascii_lowercase();
        Ok(if lowered.contains("alpha") {
            vec![1.0, 0.0, 0.0]
        } else if lowered.contains("beta") {
            vec![0.0, 1.0, 0.0]
        } else {
            vec![0.0, 0.0, 1.0]
        })
    }
}

/// `mem_server` with an embedder attached, so the session read's `?q=` recall
/// can land.
async fn mem_server_with_embedder() -> String {
    let dir = tempfile::TempDir::new().unwrap();
    let engine: Option<Arc<dyn mem_core::Embedder>> = Some(Arc::new(KeywordEmbedder));
    let app = mem_server::open_with(dir.path().to_path_buf(), engine).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    std::mem::forget(dir);
    format!("http://{addr}")
}

/// An SSE stub that records every request body and answers one fixed reply.
async fn sse_server_recording(reply: &'static str) -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
    let bodies: Arc<std::sync::Mutex<Vec<Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorder = bodies.clone();
    let app = axum::Router::new().route(
        "/chat/completions",
        axum::routing::post(move |body: axum::body::Bytes| {
            let bodies = recorder.clone();
            async move {
                let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                bodies.lock().unwrap().push(parsed);
                let payload = json!({ "choices": [{ "delta": { "content": reply } }] });
                let sse = format!("data: {payload}\n\ndata: [DONE]\n\n");
                axum::response::Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), bodies)
}

/// k10r ADR-0031 §6 (PLAN 6c): the user's utterance rides the session read as
/// `?q=`, the recalled block goes into the prompt BEFORE the user's message,
/// and it is written as the turn's FIRST row (role system, kind BACKGROUND) —
/// so the next read reproduces it byte-for-byte.
#[tokio::test]
async fn the_utterance_keyed_background_is_injected_and_written_as_the_turns_first_row() {
    let store_url = mem_server_with_embedder().await;
    let ingest_url = format!("{store_url}/memories/37");
    tokio::task::spawn_blocking(move || {
        ureq::post(&ingest_url)
            .send_json(json!([["alpha", "thing", {}, "IS", {}, "beta", "thing", {}]]))
            .expect("the fact lands");
    })
    .await
    .unwrap();
    let (endpoint, bodies) = sse_server_recording("noted").await;
    let (engine, seen) = boot(&store_url, &endpoint).await;

    let deltas = run_turn(&engine, &seen, turn_args_in(7, "what about alpha?"))
        .await
        .unwrap();
    assert_eq!(deltas.join(""), "noted");

    // The prompt: the background block is a system message right BEFORE the
    // user's message, and it is k10r's rendering of the landed community.
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "one inference round");
    let messages = bodies[0]["messages"].as_array().expect("messages");
    let n = messages.len();
    assert_eq!(messages[n - 1]["role"], "user");
    assert_eq!(messages[n - 1]["content"], "what about alpha?");
    assert_eq!(messages[n - 2]["role"], "system");
    let block = messages[n - 2]["content"]
        .as_str()
        .expect("the background block text")
        .to_string();
    assert!(
        block.contains("alpha") && block.contains("-[IS]->"),
        "the landed community rendered by k10r: {block}"
    );

    // The log: the block is the turn's FIRST row, and the next read's
    // projection reproduces it byte-for-byte ahead of the user's row.
    let surface = gravity_core::surface::HttpSurface::new(&store_url);
    let view = surface
        .fetch_session(7, gravity_core::surface::default_member(), None)
        .await
        .unwrap();
    assert_eq!(view.increment.len(), 3, "prelude + question + answer");
    assert_eq!(view.increment[0].1.role.as_deref(), Some("system"));
    assert_eq!(
        view.increment[0].1.kind,
        mem_core::channel::kind::BACKGROUND,
        "the prelude keeps its kind"
    );
    assert_eq!(
        view.increment[0].1.content, block,
        "byte-for-byte on the next read"
    );
    assert_eq!(view.increment[1].1.role.as_deref(), Some("user"));
    assert_eq!(view.increment[1].1.content, "what about alpha?");
}
