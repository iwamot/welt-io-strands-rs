//! A Strands Harness agent that Welt can drive.
//!
//! `create_harness` builds a plain `strands::Agent`, so the same
//! `start_reply` and `renderable_events` wiring as any other agent applies:
//! this file receives Welt's payload, feeds it to the agent, and streams back
//! the renderable subset of its stream as SSE, which Welt
//! (<https://github.com/iwamot/welt>) renders into Slack.
//!
//! The server is `AgentCore` Runtime's HTTP contract: `POST /invocations`
//! answering with SSE, and `GET /ping`, on port 8080.

use std::convert::Infallible;
use std::error::Error;
use std::pin::pin;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Json;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use futures::{Stream, StreamExt as _, stream};
use jiff::Timestamp;
use serde_json::{Value, json};
use strands::{Agent, BedrockModel, tool};
use strands_harness::{BuiltinToolName, HarnessAgentOptions, create_harness};
use tokio::sync::mpsc;
use welt_io_strands::{RenderableEvent, WeltPayload, renderable_events, start_reply};

type BoxError = Box<dyn Error + Send + Sync>;

/// An environment variable, with an empty value read as unset, like Welt's
/// own variables.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

// BedrockModel speaks Converse to bedrock-runtime, so MODEL_ID takes any
// Converse model there. BEDROCK_REGION sends the model calls to a region of
// their own; unset, they go where the AWS SDK resolves one.
fn model() -> BedrockModel {
    BedrockModel::builder()
        .model_id(
            env("MODEL_ID").unwrap_or_else(|| "global.anthropic.claude-sonnet-4-6".to_owned()),
        )
        .maybe_region(env("BEDROCK_REGION"))
        .build()
}

/// Get the current UTC date and time in ISO 8601 format.
#[tool]
async fn current_time() -> String {
    Timestamp::now().to_string()
}

/// Build a fresh agent for a turn, which uses the conversation history
/// supplied by Welt.
async fn new_agent() -> strands::Result<Agent> {
    create_harness(
        HarnessAgentOptions::builder()
            .model(model())
            .tools([CurrentTime])
            .builtin_tools([
                BuiltinToolName::Shell,
                BuiltinToolName::Read,
                BuiltinToolName::Write,
                BuiltinToolName::Edit,
                BuiltinToolName::WebFetch,
            ])
            .session(false)
            .memory(false)
            .skills(false)
            .background_tasks(false)
            .interventions("ask")
            .caching(false)
            .printer(false)
            .build(),
    )
    .await
}

/// The interrupted agents, each under the ids of the interrupts it raised.
///
/// Approval answers must resume the agent that raised the interrupt. The
/// list lasts for this process; a recycled Runtime session loses pending
/// approvals.
#[derive(Default)]
struct Interrupted(Mutex<Vec<(Vec<String>, Agent)>>);

impl Interrupted {
    fn hold(&self, agent: Agent, interrupt_ids: Vec<String>) {
        self.0
            .lock()
            .expect("no holder panics")
            .push((interrupt_ids, agent));
    }

    /// Take the held agent named by these interrupt answers.
    fn resumed<'a>(
        &self,
        answered_ids: impl IntoIterator<Item = &'a String>,
    ) -> Result<Agent, BoxError> {
        let mut held = self.0.lock().expect("no holder panics");
        for answered_id in answered_ids {
            if let Some(index) = held.iter().position(|(ids, _)| ids.contains(answered_id)) {
                return Ok(held.swap_remove(index).1);
            }
        }
        Err("No interrupted agent to resume in this session.".into())
    }
}

/// Stream the reply to one payload, each wire event onto `events`.
async fn reply(
    interrupted: &Interrupted,
    body: &[u8],
    events: &mpsc::Sender<Value>,
) -> Result<(), BoxError> {
    let payload: WeltPayload = serde_json::from_slice(body)?;
    let mut agent = match &payload {
        WeltPayload::Messages(_) => new_agent().await?,
        WeltPayload::InterruptResponses(answers) => interrupted.resumed(answers.keys())?,
    };
    let mut interrupt_ids = Vec::new();
    {
        let mut rendered = pin!(renderable_events(
            start_reply(&mut agent, &payload)?,
            [] as [&str; 0]
        ));
        while let Some(event) = rendered.next().await {
            let event = event?;
            if let RenderableEvent::Interrupt { id, .. } = &event {
                interrupt_ids.push(id.clone());
            }
            events.send(serde_json::to_value(&event)?).await?;
        }
    }
    if !interrupt_ids.is_empty() {
        interrupted.hold(agent, interrupt_ids);
    }
    Ok(())
}

async fn invocations(
    State(interrupted): State<Arc<Interrupted>>,
    body: Bytes,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // The agent's stream borrows the agent, so the run goes on a task of its
    // own that owns both, and hands each event over as it comes.
    let (sender, receiver) = mpsc::channel(64);
    tokio::spawn(async move {
        if let Err(error) = reply(&interrupted, &body, &sender).await {
            tracing::error!("the reply failed: {error}");
            // Welt renders this as the reply's failure notice. A send that
            // fails means the request is gone, and so is anyone to tell.
            let _ = sender.send(json!({"error": error.to_string()})).await;
        }
    });
    Sse::new(stream::unfold(receiver, |mut receiver| async move {
        let event = receiver.recv().await?;
        Some((Ok(Event::default().data(event.to_string())), receiver))
    }))
}

async fn ping() -> Json<Value> {
    Json(json!({"status": "Healthy", "time_of_last_update": Timestamp::now().as_second()}))
}

#[tokio::main]
async fn main() -> Result<(), BoxError> {
    tracing_subscriber::fmt::init();
    // AgentCore Runtime's writable directory also holds the files the tools
    // create.
    std::env::set_current_dir(std::env::temp_dir())?;
    let app = Router::new()
        .route("/invocations", post(invocations))
        .route("/ping", get(ping))
        .with_state(Arc::new(Interrupted::default()));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
    tracing::info!("serving on 0.0.0.0:8080");
    axum::serve(listener, app).await?;
    Ok(())
}
