# welt-io-strands (Rust)

> **No longer maintained.** From v0.13.0, Welt speaks [AG-UI](https://docs.ag-ui.com) instead of this wire contract, so an agent whose framework has an AG-UI integration needs no adapter; [welt-samples](https://github.com/iwamot/welt-samples) has sample agents. This adapter works with Welt up to v0.12.

The [Strands Agents](https://github.com/strands-agents/harness-sdk) (Rust) adapter for [Welt](https://github.com/iwamot/welt)'s wire contract.

## Install

```sh
cargo add welt-io-strands
```

The messages this crate builds and the stream events it reads are the `strands` crate's own types, so your agent depends on `strands` too.

## Usage

`start_reply` and `renderable_events` are the wiring between Welt's payload and a Strands agent, so a deployable is your agent plus a short handler that serves AgentCore Runtime's HTTP contract: `POST /invocations` answering with server-sent events, and `GET /ping`, on port 8080.

```rust
use futures::StreamExt as _;
use welt_io_strands::{WeltPayload, renderable_events, start_reply};

async fn reply(body: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let payload: WeltPayload = serde_json::from_slice(body)?;
    let mut agent = strands::Agent::builder().printer(false).build()?;
    let mut events = std::pin::pin!(renderable_events(
        start_reply(&mut agent, &payload)?,
        ["create_sample_file"],
    ));
    while let Some(event) = events.next().await {
        // Each event is one SSE line: `data: <the event as JSON>`.
        println!("data: {}", serde_json::to_string(&event?)?);
    }
    Ok(())
}
```

The agent's stream borrows the agent, so a server that answers while the run goes on runs it on a task of its own and hands each event over as it comes. When something fails, the server sends `{"error": "<message>"}` as the last event, which Welt shows as the reply's failure notice.

The agent is yours to choose, one payload at a time. An agent with approval tools keeps the interrupted runs it needs to resume; [`examples/agent`](examples/agent) keeps each one in an S3 bucket as a Strands snapshot, written when its interrupts stream out and removed when their answers arrive, so that the answers can resume it in whichever process receives them.

See [`examples/agent`](examples/agent) for the full version — the smallest complete agent built on this crate, with an HTTP server (text streaming, tool use, file output, file input, and human-approval tools).

[`examples/harness`](examples/harness) builds an agent with Strands Harness, including shell, file, and web-fetch tools with human approval.

## Supported Versions

### Welt

While both are 0.x, a welt-io-strands 0.Y release supports Welt v0.Y. From 1.0 on, a release supports any Welt release that shares its major version, and the minor versions move independently. Support is best effort either way, and other combinations come with no guarantee.

### Strands Agents and Rust

`Cargo.toml` states the oldest `strands` release this crate builds against, and its `rust-version` the oldest Rust. Neither has a ceiling. The floor is where the suite was last seen to pass, so a later release may raise it.

Something misbehaving inside that range is worth an [issue](https://github.com/iwamot/welt-io-strands-rs/issues).

## API

The wire between Welt and the agent is JSON, specified by [Welt's wire contract](https://github.com/iwamot/welt/blob/v0.12.0/docs/wire.md). Strands speaks nearly the same shapes, but not exactly, in either direction. `start_reply` wires the inbound side into a stream, `renderable_events` reduces the stream to what Welt renders, and `interrupt_reason` serves the tools themselves. Reach for the pieces directly when your handler needs a shape of its own.

### Reply

#### `start_reply(agent, payload)`

Starts the stream that replies to Welt's payload. It decodes whichever envelope Welt sent — Converse-shaped `messages` for a conversation turn, `interrupt_responses` for the answers that resume an interrupted run — and streams the agent it was given on the result. What comes back is the agent's raw stream, for `renderable_events` to reduce.

Which agent that is stays with the caller. A conversation turn runs on a fresh agent, because the Slack thread is the source of truth for conversation history and the messages Welt sends carry it whole (an agent that keeps its own history instead sets `AGENT_MANAGES_HISTORY` on the Welt side); a resume runs on the agent that raised the interrupt, which the caller kept — under the interrupt ids Welt sends back, or however else suits the agent. Nothing is held here, so nothing here decides how long an unanswered approval stays answerable.

### Inbound

#### `WeltPayload`

Welt's payload, deserialized with serde. Deserializing is what tells the two envelopes apart: the payload is an object with exactly one key, `messages` or `interrupt_responses`, and anything else is an error.

Welt builds the payload and checks its own output against the wire contract before releasing it, so what arrives is taken as correct. The one thing deserializing refuses on purpose is a content block of a kind Welt never sends. A `messages` turn carries only `text`, `image`, `document`, and `video` blocks; a `toolUse` or `toolResult` block is not a malformed one of those but a forged conversation turn, and rebuilt into history it would let a caller that is not Welt put words the model treats as its own past tool calls and their results into the run.

#### `decode_messages(messages)`

Turns Welt's Converse-shaped messages into the `Message`s Strands takes. The block shapes already match; what changes is the encoding: the image, document and video bytes decode from base64 to the raw bytes the SDK holds, and the wire's `three_gp` video token becomes the SDK's `3gp`. Bytes that are not standard base64 return a `DecodeError`.

#### `decode_interrupt_responses(responses)`

Turns Welt's resume payload — interrupt ids mapped to the answer a human chose and the widget it came from — into the `InterruptResponse`s Strands resumes from. The answer travels on as the value it was given; the widget it came from is Welt's vocabulary, and a tool that reads its own option values already knows which of them it declared.

### Outbound

#### `renderable_events(events, files_from)`

Reduces the agent's stream to the events Welt renders, each a `RenderableEvent` that serializes as the wire event. An error from the stream passes through in its place. `Renderer` does the same one event at a time, for a handler that drives the stream itself.

| Strands emits | On the wire | In the Slack thread |
|---|---|---|
| Text deltas | `data` | The streamed reply |
| Tool-use starts and tool results | `current_tool_use` / `tool_result` | "Using tool" indicators (tool output stays off the wire) |
| Image, document and video blocks the assistant message carries, or a tool named in `files_from` returns | `file` | An uploaded file ([size limits](https://github.com/iwamot/welt/blob/v0.12.0/docs/wire.md#limits)) |
| Interrupts pending in the final result | `interrupt` | Buttons and/or a text field |

A run that stops for human input ends its stream with one `interrupt` event per pending interrupt — its id, name, and reason, the reason passed through unmodified since interpreting it is the renderer's job. To ask for human input from a tool, call `ToolContext::interrupt` with a reason built by `interrupt_reason` below; on resume, the same call returns the human's answer.

**Code before `interrupt` runs again on resume.** Strands re-executes the interrupted tool from its start, so whatever precedes an interrupt and must not run twice — side effects, or work that must match what the human approved — has to be skipped on the second pass. Memoizing on `context.tool_use().tool_use_id`, the same id on both passes, in the agent's app state is enough: the state is held and restored with the interrupt it pairs with. The [example agent](examples/agent)'s `sample_draft_report` shows the pattern.

A tool hands files to the model for either of two reasons — to have it read them, or to give them to the human — and only the agent knows which is which, so name the tools whose files belong in the thread in `files_from`. A tool left out keeps its files to the model. A tool named there needs no helper: return an image, document, or video `ToolResultContent` and it becomes a `file` event.

Uploaded names come from the block — a document's own `name` plus its format, the block's kind for the rest (`image.png`). That name is the model's handle on the document as much as a filename, and Converse rejects a request whose messages carry two documents under one name, so a tool that returns documents has to keep their names apart across the run: the example appends a short random tail to each.

Each event carries only what Welt reads, so tool arguments and tool output stay off the wire. An event with nothing to render is not sent at all: a text chunk the model left empty, a block whose file lives elsewhere (in S3, behind a URL, or as text of its own) rather than in bytes the block carries, and a file whose bytes are empty, which Slack refuses and fails the whole reply with. The empty file leaves a `tracing` warning behind, naming what returned it.

#### `interrupt_reason(spec)`

Builds the structured reason Welt renders as a message with the specified widgets — the approve and reject buttons Welt words and values itself (`approve`, `reject`), choice buttons of your own (`options`), a free-text field (`input`), or any combination. `approve` and `reject` answer with `true` and `false`; `DecisionSpec::default()` takes Welt's wording, and a `label` or `style` overrides it. An option's `value` is any JSON value, and the pressed button answers with it as it was declared. With no widget at all the message renders as itself and Welt's default buttons answer it.

```rust
use strands::{InterruptParams, ToolContext, ToolError, tool};
use welt_io_strands::{DecisionSpec, InputSpec, ReasonSpec, interrupt_reason};

/// Deploy to production.
#[tool]
async fn deploy(#[tool(context)] context: &ToolContext) -> Result<String, ToolError> {
    let reason = interrupt_reason(&ReasonSpec {
        message: "Deploy to prod?".into(),
        approve: Some(DecisionSpec { label: Some("Deploy".into()), style: None }),
        reject: Some(DecisionSpec { label: Some("Cancel".into()), style: None }),
        input: Some(InputSpec { label: Some("Or type your answer".into()), multiline: None }),
        ..ReasonSpec::default()
    })?;
    let answer = context.interrupt(InterruptParams::new("myapp-deploy-approval").with_reason(reason))?;
    Ok(format!("The answer was {answer}"))
}
```

The types keep the shape Welt reads, so a misspelled key does not compile. What `interrupt_reason` checks is what a type cannot say: that the message, a list of options, and any label are not empty — an empty one returns a `ReasonError`. It does not check sizes: how many buttons one Slack block holds, and how long a button value may be, are Welt's to enforce.

[Welt's Interrupts doc](https://github.com/iwamot/welt/blob/v0.12.0/docs/interrupts.md) covers the Slack side: how each reason renders, who can answer, multiple questions, and expiry. On the Strands side, **prefix your interrupt names** (`myapp-deploy-approval`): an interrupt id is the name joined to the scope it was raised in, and a prefix keeps names apart whichever scope they land in, as the agent grows.

## License

MIT
