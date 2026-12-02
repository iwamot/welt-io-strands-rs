//! A small `AgentCore` agent that Welt can drive.
//!
//! Receives Welt's payload, feeds it to a Strands agent, and streams back the
//! renderable subset of its stream as SSE, which Welt
//! (<https://github.com/iwamot/welt>) renders into Slack. `start_reply` reads
//! which envelope Welt sent (a conversation turn, or the answers that resume
//! an interrupted run) and drives the agent this file hands it.
//!
//! Which agent that is, this file decides — including keeping an interrupted
//! run in S3 until its buttons are answered, below, so that the answers can
//! resume it wherever they arrive.
//!
//! The server is `AgentCore` Runtime's HTTP contract: `POST /invocations`
//! answering with SSE, and `GET /ping`, on port 8080.

use std::convert::Infallible;
use std::error::Error;
use std::pin::pin;
use std::sync::Arc;

use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::primitives::ByteStream;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::response::Json;
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use futures::future::try_join_all;
use futures::{Stream, StreamExt as _, stream};
use jiff::Timestamp;
use serde_json::{Map, Value, json};
use strands::{
    Agent, BedrockModel, DocumentBlock, DocumentFormat, DocumentSource, InterruptParams, Snapshot,
    TakeSnapshotOptions, TextBlock, ToolAgent, ToolContext, ToolError, ToolResultContent, tool,
    tool_list,
};
use tokio::sync::mpsc;
use welt_io_strands::{
    DecisionSpec, InputSpec, OptionSpec, ReasonSpec, RenderableEvent, Style, WeltPayload,
    interrupt_reason, renderable_events, start_reply,
};

type BoxError = Box<dyn Error + Send + Sync>;

/// An environment variable, with an empty value read as unset, like Welt's
/// own variables.
fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

// The model is the one place that decides which Bedrock endpoint, API, and
// region the agent talks to; nothing else in this file depends on that
// choice. BedrockModel speaks Converse to bedrock-runtime, so MODEL_ID takes
// any Converse model there. BEDROCK_REGION sends the model calls to a region
// of their own; unset, they go where the AWS SDK resolves one.
fn model() -> BedrockModel {
    BedrockModel::builder()
        .model_id(
            env("MODEL_ID").unwrap_or_else(|| "global.anthropic.claude-sonnet-4-6".to_owned()),
        )
        .maybe_region(env("BEDROCK_REGION"))
        .build()
}

/// Get the current date and time.
#[tool]
async fn current_time() -> String {
    Timestamp::now().to_string()
}

/// Name a document apart from every other document of the run.
///
/// Converse rejects a request whose messages carry two documents under one
/// name, and the tool that returns a document is the only one placed to keep
/// it apart — it cannot know what the rest of the run named theirs, so it
/// pays the going price of a random tail. The name is the model's handle on
/// the document, and the filename Welt uploads it under.
fn document_name(stem: &str) -> String {
    let tail = uuid::Uuid::new_v4().simple().to_string();
    format!("{stem}-{}", &tail[..8])
}

/// Create a small sample CSV file.
#[tool]
async fn create_sample_file() -> Vec<ToolResultContent> {
    // The document block reaches the model, and the Slack thread because the
    // server takes files from this tool.
    let name = document_name("sample");
    vec![
        ToolResultContent::Text(TextBlock::new(format!("Created {name}.csv."))),
        ToolResultContent::Document(DocumentBlock::new(
            name,
            DocumentFormat::Csv,
            DocumentSource::Bytes(b"fruit,count\napple,3\nbanana,5\n".to_vec()),
        )),
    ]
}

/// The answer as the model should read it: text as itself, anything else
/// as JSON.
fn answer_text(answer: &Value) -> String {
    match answer {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Pretend to run a dangerous or irreversible action the user asked for.
#[tool]
async fn sample_dangerous_action(
    #[tool(context)] context: &ToolContext,
    /// The action to pretend to run.
    action: String,
) -> Result<String, ToolError> {
    // A sample of the approval round trip: the interrupt below pauses the
    // run until someone answers in the Slack thread — with the buttons, or by
    // typing an answer into the text field. Nothing is actually executed.
    let reason = interrupt_reason(&ReasonSpec {
        message: format!("May I run this dangerous action? — {action}"),
        approve: Some(DecisionSpec::default()),
        reject: Some(DecisionSpec {
            label: Some("Cancel".to_owned()),
            style: None,
        }),
        input: Some(InputSpec {
            label: Some("Or type your answer".to_owned()),
            multiline: None,
        }),
        options: None,
    })?;
    let answer = context
        .interrupt(InterruptParams::new("example-dangerous-action-approval").with_reason(reason))?;
    Ok(match answer {
        Value::Bool(true) => {
            format!("Ran: {action}. Completed successfully (simulated by this demo tool).")
        }
        Value::Bool(false) => "The action was cancelled by the user.".to_owned(),
        other => format!(
            "The action was not run. The user answered: {}",
            answer_text(&other)
        ),
    })
}

// Draft bodies by tool use id, kept in the agent's state and dropped as soon
// as their tool call is answered.
const DRAFTS: &str = "drafts";

/// Draft the report body once per tool call.
///
/// Memoized rather than plain: Strands re-executes an interrupted tool from
/// its start on resume, and drafting is the kind of work that must not run
/// twice — a redraft (timestamped here to make that visible) would silently
/// publish something other than what the human approved. The tool use id is
/// the same on both passes, and the drafts live in the agent's state, which
/// is held and restored with the interrupt state it pairs with.
fn drafted_report(agent: &ToolAgent, tool_use_id: &str, topic: &str) -> Result<String, ToolError> {
    let mut drafts: Map<String, Value> = agent.app_state().get(DRAFTS)?.unwrap_or_default();
    if let Some(Value::String(drafted)) = drafts.get(tool_use_id) {
        return Ok(drafted.clone());
    }
    let draft = format!(
        "# {topic}\n\nEverything about {topic} is going well.\n\n_Drafted at {}._\n",
        Timestamp::now()
    );
    drafts.insert(tool_use_id.to_owned(), Value::String(draft.clone()));
    agent.app_state().set(DRAFTS, drafts)?;
    Ok(draft)
}

/// Draft a small report on a topic and ask whether to publish it.
#[tool]
async fn sample_draft_report(
    #[tool(context)] context: &ToolContext,
    /// The report topic.
    topic: String,
) -> Result<Vec<ToolResultContent>, ToolError> {
    // A sample of work before an interrupt: the draft is written first, then
    // the run pauses to show it for the publish decision. Approval returns
    // the approved draft as a markdown file.
    let tool_use_id = context.tool_use().tool_use_id.clone();
    let agent = context.agent();
    let draft = drafted_report(agent, &tool_use_id, &topic)?;
    let reason = interrupt_reason(&ReasonSpec {
        message: format!("May I publish this draft?\n\n```\n{draft}```"),
        options: Some(vec![
            OptionSpec {
                value: json!("Publish"),
                label: None,
                style: Some(Style::Primary),
            },
            OptionSpec {
                value: json!("Discard"),
                label: None,
                style: None,
            },
        ]),
        input: Some(InputSpec {
            label: Some("Or type your answer".to_owned()),
            multiline: None,
        }),
        approve: None,
        reject: None,
    })?;
    let answer = context
        .interrupt(InterruptParams::new("example-draft-report-approval").with_reason(reason))?;
    let mut drafts: Map<String, Value> = agent.app_state().get(DRAFTS)?.unwrap_or_default();
    drafts.remove(&tool_use_id);
    agent.app_state().set(DRAFTS, drafts)?;
    let text = |text: String| ToolResultContent::Text(TextBlock::new(text));
    Ok(match answer.as_str() {
        Some("Publish") => {
            let name = document_name("report");
            vec![
                text(format!(
                    "The user answered the publish question in the thread by pressing Publish, \
                     so this draft is already published there as {name}.md. The publish flow is \
                     complete; nothing is left to approve."
                )),
                ToolResultContent::Document(DocumentBlock::new(
                    name,
                    DocumentFormat::Md,
                    DocumentSource::Bytes(draft.into_bytes()),
                )),
            ]
        }
        Some("Discard") => vec![text(
            "The user discarded the draft; nothing was published.".to_owned(),
        )],
        _ => vec![text(format!(
            "The draft was not published. The user answered: {}",
            answer_text(&answer)
        ))],
    })
}

// The tools whose files belong in the Slack thread. A tool left out keeps its
// files to the model — this agent has none, but an agent that reads
// documents for the model would.
const FILES_FROM: [&str; 2] = ["create_sample_file", "sample_draft_report"];

// What the model is told about the thread it replies in. Welt puts each
// person's name in front of their message, and a model told nothing about
// it may start its own reply with a name too. A request from outside Slack
// comes with no name and is not posted, so the model is told how to
// recognize one and whom its reply is for.
const SYSTEM_PROMPT: &str = "You are a team assistant taking part in Slack conversations. Several \
people may write in a thread, and the whole thread is the conversation.

Each message from a person in the thread starts with the writer's name, like \"@name: \", so that \
you can tell who said what and whom you are answering. A mention inside a message names someone \
the same way, as \"@name\". Your own turns carry no name. Whatever you write is posted under your \
name, so your replies need no \"@name: \" prefix of their own.

Some requests come from outside Slack instead: a scheduled job, an alert, or another system sends \
you one. Such a request arrives as the last message, shaped like a person's message but with no \
name, because it came from outside Slack. Just before it is its opening post: the sender's title \
in bold, or the request text itself when there is no title. That post appears as your own turn \
because it was posted under your name, but you did not write it. Usually that post starts a new \
thread, but it can also come partway through an existing one.

The sender is a system and never sees what you write, so there is no way to ask it anything; carry \
the request out as far as you can with what you have. The request message itself is never posted \
to Slack: people in the channel see only the opening post, and when you are called again later in \
this thread, the request message will be gone, while the opening post stays as your own turn. \
Whatever the request asks for, what you write goes to the thread: write it for the people who read \
it, and include what they need to understand your reply without the request message. If people \
reply in the thread afterwards, answer them as you would anyone else.

Your replies are shown in Slack as Markdown, so the headings, lists, tables, and code blocks you \
write render as formatting.";

fn new_agent() -> strands::Result<Agent> {
    Agent::builder()
        .model(model())
        .system_prompt(SYSTEM_PROMPT)
        .tools(tool_list![
            CurrentTime,
            CreateSampleFile,
            SampleDangerousAction,
            SampleDraftReport
        ])
        .printer(false)
        .build()
}

/// Where the interrupted runs are held: S3, under the ids of the interrupts
/// they raised — Welt sends those ids back when the buttons are answered,
/// and the request that carries them may reach another process or machine
/// than the one that stopped.
struct Sessions {
    s3: aws_sdk_s3::Client,
    bucket: String,
}

fn held_key(interrupt_id: &str) -> String {
    format!("interrupted/{interrupt_id}.json")
}

impl Sessions {
    /// Keep a stopped run until its interrupts are answered.
    ///
    /// The snapshot carries the run's messages, its state and where it
    /// stopped; the tools and the model are this file's, and are built again
    /// on resume. Every id of the stop gets the same snapshot, since the
    /// answers name any of them.
    async fn hold(&self, agent: &Agent, interrupt_ids: &[String]) -> Result<(), BoxError> {
        let snapshot = agent.take_snapshot(TakeSnapshotOptions {
            app_data: Some(Map::from_iter([(
                "interruptIds".to_owned(),
                json!(interrupt_ids),
            )])),
            ..TakeSnapshotOptions::session()
        })?;
        let body = serde_json::to_vec(&snapshot)?;
        try_join_all(interrupt_ids.iter().map(|id| {
            self.s3
                .put_object()
                .bucket(&self.bucket)
                .key(held_key(id))
                .body(ByteStream::from(body.clone()))
                .send()
        }))
        .await?;
        Ok(())
    }

    /// Read the snapshot held under an interrupt id, if one is held.
    async fn held(&self, interrupt_id: &str) -> Result<Option<Snapshot>, BoxError> {
        let held = self
            .s3
            .get_object()
            .bucket(&self.bucket)
            .key(held_key(interrupt_id))
            .send()
            .await;
        let object = match held {
            Ok(object) => object,
            Err(error)
                if error
                    .as_service_error()
                    .is_some_and(GetObjectError::is_no_such_key) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let body = object.body.collect().await?.into_bytes();
        Ok(Some(serde_json::from_slice(&body)?))
    }

    /// Take the held run the answered interrupts belong to.
    ///
    /// A stop's questions are answered together, so every id in one payload
    /// names the same run, and the whole stop is dropped here. An answered
    /// id no longer held means the run was answered already or cleared, and
    /// there is nothing to resume.
    async fn resumed<'a>(
        &self,
        answered_ids: impl IntoIterator<Item = &'a String>,
    ) -> Result<Agent, BoxError> {
        for answered_id in answered_ids {
            let Some(snapshot) = self.held(answered_id).await? else {
                continue;
            };
            let mut agent = new_agent()?;
            agent.load_snapshot(&snapshot)?;
            let stopped_ids: Vec<String> =
                serde_json::from_value(snapshot.app_data["interruptIds"].clone())?;
            try_join_all(stopped_ids.iter().map(|id| {
                self.s3
                    .delete_object()
                    .bucket(&self.bucket)
                    .key(held_key(id))
                    .send()
            }))
            .await?;
            return Ok(agent);
        }
        Err("No interrupted agent to resume in this session.".into())
    }
}

/// Stream the reply to one payload, each wire event onto `events`.
async fn reply(
    sessions: &Sessions,
    body: &[u8],
    events: &mpsc::Sender<Value>,
) -> Result<(), BoxError> {
    let payload: WeltPayload = serde_json::from_slice(body)?;
    let mut agent = match &payload {
        WeltPayload::Messages(_) => new_agent()?,
        WeltPayload::InterruptResponses(answers) => {
            sessions.resumed(answers.keys().collect::<Vec<_>>()).await?
        }
    };
    let mut interrupt_ids = Vec::new();
    {
        let mut rendered = pin!(renderable_events(
            start_reply(&mut agent, &payload)?,
            FILES_FROM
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
        sessions.hold(&agent, &interrupt_ids).await?;
    }
    Ok(())
}

async fn invocations(
    State(sessions): State<Arc<Sessions>>,
    body: Bytes,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // The agent's stream borrows the agent, so the run goes on a task of its
    // own that owns both, and hands each event over as it comes.
    let (sender, receiver) = mpsc::channel(64);
    tokio::spawn(async move {
        if let Err(error) = reply(&sessions, &body, &sender).await {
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
    let bucket = env("SESSION_BUCKET")
        .ok_or("SESSION_BUCKET must name the bucket that holds interrupted runs.")?;
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let sessions = Arc::new(Sessions {
        s3: aws_sdk_s3::Client::new(&config),
        bucket,
    });
    let app = Router::new()
        .route("/invocations", post(invocations))
        .route("/ping", get(ping))
        .with_state(sessions);
    // Lambda Web Functions name the address to serve on, as host:port;
    // AgentCore Runtime, and a local run, take port 8080.
    let address = env("AWS_LAMBDA_HTTP_ENDPOINT").unwrap_or_else(|| "0.0.0.0:8080".to_owned());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    tracing::info!("serving on {address}");
    axum::serve(listener, app).await?;
    Ok(())
}
