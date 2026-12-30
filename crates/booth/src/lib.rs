//! gravity-booth — the aura booth binding (PLAN Phase 4, re-landed on
//! induction): the turn execution as a Rust guest process speaking the induction
//! pipe protocol (`~/world/induction`).
//!
//! ONE guest: `gravity-turn`, the turn booth whose handler (`turn`) the venue
//! reaches by subscription (`ui:turn.submit`). It fetches the session projection
//! from mem-server (HTTP — the booth's own code decides its access method,
//! ADR-0031), opens the LLM stream ITSELF (`gravity_core::llm::live`), emits every
//! chunk on the venue wire as it arrives, writes its rows to the store as it runs,
//! and closes the turn. There is no provider booth: a stream is a value on a
//! thread, so two streams — the answer and a compression branch, or two devices'
//! turns — are two threads, not two processes to key and evict.
//!
//! Nothing pulls the turn: a turn is one handler call, and its state lives on one
//! call stack. Rounds OVERLAP IN THIS ONE PROCESS — the type declares `unbounded`
//! (aura ADR-0046) and the guest runs each request on its own thread, so a
//! device's next message is served while the previous turn is still streaming —
//! and several turns in one process is induction's business (request/reply ids).
//!
//! Custody: the LLM key is read from the env var named in the args; the store URL
//! rides the args the same way (a deployment fact the caller supplies per call —
//! the booth holds no connection state).

/// The fixed tool list (ADR-0004) — the affordances the turn offers, their
/// schemas, and the door each one reaches.
pub mod job;
pub mod plan;
pub mod tasks;
pub mod tools;

/// The content encoding on the way out (ADR-0013): JSON or CBOR, DECLARED by this booth
/// ([`wire::DECLARED`]) when it registers. Not a process switch and not a per-request
/// negotiation: the venue transcodes for each client, so codec is per LEG.
pub mod wire;

/// WHAT THIS BOOTH SPEAKS, for the venue that has to read it (ADR-0013 §2).
///
/// A venue has to know what a leg produces to translate between legs, and the declaration is
/// a fact of the REGISTRATION — `.encoded(…)` in [`register`], built from [`wire::DECLARED`]
/// — which aura does not expose back to a caller. So the constant is published here instead:
/// one source, three readers (spawn spec, guest env, venue).
pub fn content_codec() -> wire::Codec {
    wire::DECLARED
}

/// The turn booth's type name.
pub const TURN_TYPE: &str = "gravity_turn";

/// The event a page's cancel control sends (ADR-0008 as revised).
///
/// It is NOT a booth route any more: the venue holds authority over the connection, so it
/// serves this by setting the realm's stop bit on the sender's own instance (aura ADR-0047).
/// The name survives because it is what a page and its renderer already send — what changed is
/// who serves it and how.
pub const CANCEL_EVENT: &str = "ui:turn.cancel";

/// The instance a stop request addresses: the sender's own turn instance (the device is the
/// key — one device, one turn at a time).
pub fn turn_instance(device: &str) -> aura_booth::InstanceId {
    aura_booth::InstanceId {
        booth_type: TURN_TYPE.to_string(),
        key: aura_booth::InstanceKey::Named(device.to_string()),
    }
}

/// The turn booth's default spawn spec.
const TURN_SPEC: &str = "gravity-turn";

/// The turn booth spawn spec (`GRAVITY_TURN_BIN` override, same rule).
pub fn turn_spec() -> String {
    std::env::var("GRAVITY_TURN_BIN").unwrap_or_else(|_| TURN_SPEC.into())
}

/// Register the turn booth on an engine. The spawn spec names the guest binary
/// (a deployment installs it on PATH or beside the engine's cwd — the spec is
/// argv, resolved by the carrier's spawn; `GRAVITY_TURN_BIN` overrides for
/// non-PATH installs and tests).
///
/// THE CODEC DECLARATION LIVES HERE (ADR-0013 §2), once: `.encoded(…)` is built from
/// [`wire::DECLARED`], the same constant the venue reads through [`content_codec`]. The
/// declaration travels three ways and never forks — the spawn spec (`Body::Script::encoding`),
/// the carrier's `INDUCTION_ENCODING` for the guest, and [`content_codec`] for prism — so a
/// deployment cannot end up with a booth that says one thing and emits another.
pub async fn register(engine: &aura_engine::Engine) -> anyhow::Result<()> {
    let declared = match wire::DECLARED {
        wire::Codec::Json => aura_booth::Encoding::Json,
        wire::Codec::Acc => aura_booth::Encoding::Acc,
    };
    engine
        .register(
            aura_booth::BoothType::script(TURN_TYPE, "induction", turn_spec())
                .encoded(declared)
                // The venue's own word for "run a turn", declared here rather than special-cased
                // in the host: the entry is `turn` (the guest's handler), the key is the envelope's
                // address, so one device has one turn instance.
                // The instance key is the ASKING DEVICE (prism ADR-0018: the transport
                // knows devices and users; a channel is an application's business). One
                // device, one turn at a time.
                .on_as("ui:turn.submit", "device", "turn")
                // THE DECLARATION CARRIES ITS OWN GATE: this event is served only to a sender
                // with a bound user, and the flag rides the `on_as` that already names the event,
                // the key and the entry (prism ADR-0017 §2). Written once, here — the guest names
                // only the entry, so a table in the guest keyed by event would repeat this name.
                .gated()
                // WHERE A DEPLOYMENT IS CONFIGURED: the facts are rows in this type's ns, so the
                // door that writes them is an event too (auth: `ui:gravity-model.save`). A venue
                // never learns the word — this is the application's own vocabulary, as much as
                // `ui:turn.submit` is.
                // Rounds OVERLAP, in ONE process (ADR-0046): a turn runs as long as
                // the model takes, and a device's next message is served while it
                // does. The turn holds no state outside a call's own stack and its
                // own streams, and induction pairs every reply with its request id,
                // so the instance is `unbounded` — no queue, no second process.
                .unbounded()
                .on_as("ui:gravity-model.save", "device", "save")
                .gated()
                // And the SCREEN (ADR-0007 §4: management is a view). It draws forms whose buttons
                // emit the save event above, so the vocabulary is discoverable from the venue
                // itself and an AI drives exactly what a person clicks.
                // A PAGE'S ANSWER to a waiting run's form. Addressed by the answering
                // device (one page, one answer stream) and gated like the turn: an
                // anonymous page has no run to advance.
                .on_as("ui:run.answer", "device", "answer")
                .gated()
                .on_as("ui:gravity-model", "device", "screen")
                .gated()
                // The shell a renderer connects to: the layout is the application's answer, and
                // this booth is the application in this stack.
                .on_as("ui:connect", "device", "shell")
                // ADR-0065 §1: the events this booth publishes. The fixed vocabulary is
                // named; the data protocol's delta event is CHOSEN BY THE CALLER
                // (`turn.rs`'s `Out::Data(event)` — "gravity owns no event names"), so the
                // declaration carries the pattern `**` for it.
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
        .await?;
    Ok(())
}
