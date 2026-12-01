//! The agent's stream, reduced to the events Welt renders.

use std::collections::{HashMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::{Stream, StreamExt as _, stream};
use serde::{Serialize, Serializer};
use serde_json::Value;
use strands::hooks::{
    BeforeToolCallEventData, ModelMessageEventData, ModelStreamUpdateEventData, ToolResultEventData,
};
use strands::{
    AgentResult, AgentStreamEvent, ContentBlock, ContentBlockStart, DocumentBlock, DocumentSource,
    ImageBlock, ImageSource, ModelStreamEvent, ToolResultContent, ToolResultStatus, VideoBlock,
    VideoSource,
};

/// An event of the wire's renderable subset.
///
/// Serializes as the wire event: `{"data": "..."}`, `{"current_tool_use":
/// {...}}` and so on.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum RenderableEvent {
    /// One text chunk of the reply.
    Data(String),
    /// A tool call started.
    CurrentToolUse {
        /// The id of the tool use.
        tool_use_id: String,
        /// The tool's name.
        name: String,
    },
    /// A tool call finished. The tool's output stays off the wire.
    ToolResult {
        /// The id of the tool use.
        tool_use_id: String,
        /// Whether the tool succeeded.
        status: ToolResultStatus,
    },
    /// A file Welt uploads to the thread.
    File {
        /// The upload filename, extension included.
        name: String,
        /// The file's bytes, base64-encoded on the wire.
        #[serde(serialize_with = "base64_bytes")]
        bytes: Vec<u8>,
    },
    /// The run paused for a human answer.
    Interrupt {
        /// The interrupt's id, which the answer comes back under.
        id: String,
        /// The interrupt's name.
        name: String,
        /// The reason, passed through unmodified: interpreting it is
        /// Welt's job.
        reason: Option<Value>,
    },
}

fn base64_bytes<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&STANDARD.encode(bytes))
}

/// Reduces agent stream events to the subset Welt renders, one at a time.
///
/// Text chunks become `data`, tool calls `current_tool_use` and
/// `tool_result`, files `file`, and a run that stops for a human one
/// `interrupt` per pending interrupt. Everything else is dropped, and so is
/// an event with nothing to render: a text chunk the model left empty, a
/// block whose file lives elsewhere (in S3, behind a URL, or as text of its
/// own) rather than in bytes the block carries, and a file whose bytes are
/// empty, which Slack refuses, failing the whole reply with it. The empty
/// file leaves a warning behind in `tracing`, naming what returned it.
///
/// Which of the agent's files belong in the reply is the agent's call, so
/// a tool's files become `file` events only when the tool is named in
/// `files_from`. Files the model itself returns are its reply, and always
/// go.
#[derive(Clone, Debug, Default)]
pub struct Renderer {
    files_from: HashSet<String>,
    // Tool names by tool use id, learned as the stream announces each call:
    // the agent's messages gain the request only once the tool has
    // succeeded, which is too late to name the tool behind the result. A
    // resumed run re-executes its interrupted tool, so the announcement
    // comes again with it.
    tool_names: HashMap<String, String>,
}

impl Renderer {
    /// A renderer that puts the files of the named tools in the reply.
    pub fn new<I, S>(files_from: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            files_from: files_from.into_iter().map(Into::into).collect(),
            tool_names: HashMap::new(),
        }
    }

    /// The wire events one stream event renders as, in order.
    pub fn render(&mut self, event: &AgentStreamEvent) -> Vec<RenderableEvent> {
        match event {
            AgentStreamEvent::BeforeToolCall(BeforeToolCallEventData { tool_use, .. }) => {
                self.tool_names
                    .insert(tool_use.tool_use_id.clone(), tool_use.name.clone());
                Vec::new()
            }
            AgentStreamEvent::ModelStreamUpdate(update) => {
                model_stream_event(update).into_iter().collect()
            }
            AgentStreamEvent::ToolResult(ToolResultEventData { result, .. }) => {
                let mut events = vec![RenderableEvent::ToolResult {
                    tool_use_id: result.tool_use_id.clone(),
                    status: result.status,
                }];
                if let Some(name) = self.tool_names.get(&result.tool_use_id)
                    && self.files_from.contains(name)
                {
                    events.extend(
                        result
                            .content
                            .iter()
                            .filter_map(|content| tool_result_file(content, name)),
                    );
                }
                events
            }
            AgentStreamEvent::ModelMessage(ModelMessageEventData { message, .. }) => message
                .content
                .iter()
                .filter_map(|block| model_file(block, "the model"))
                .collect(),
            AgentStreamEvent::AgentResult(result) => interrupt_events(result),
            _ => Vec::new(),
        }
    }
}

fn model_stream_event(update: &ModelStreamUpdateEventData) -> Option<RenderableEvent> {
    if let Some(text) = update.text_delta() {
        // A delta the model left empty carries nothing to render.
        return (!text.is_empty()).then(|| RenderableEvent::Data(text.to_owned()));
    }
    // A content block announces itself only when it is a tool use starting.
    if let ModelStreamEvent::ContentBlockStart(start) = &update.event
        && let Some(ContentBlockStart::ToolUse(tool_use)) = &start.start
    {
        return Some(RenderableEvent::CurrentToolUse {
            tool_use_id: tool_use.tool_use_id.clone(),
            name: tool_use.name.clone(),
        });
    }
    None
}

fn model_file(block: &ContentBlock, origin: &str) -> Option<RenderableEvent> {
    match block {
        ContentBlock::Image(image) => image_file(image, origin),
        ContentBlock::Document(document) => document_file(document, origin),
        ContentBlock::Video(video) => video_file(video, origin),
        _ => None,
    }
}

fn tool_result_file(content: &ToolResultContent, origin: &str) -> Option<RenderableEvent> {
    match content {
        ToolResultContent::Image(image) => image_file(image, origin),
        ToolResultContent::Document(document) => document_file(document, origin),
        ToolResultContent::Video(video) => video_file(video, origin),
        _ => None,
    }
}

fn image_file(image: &ImageBlock, origin: &str) -> Option<RenderableEvent> {
    let ImageSource::Bytes(bytes) = &image.source else {
        return None;
    };
    file_event(format!("image.{}", token(image.format)), bytes, origin)
}

fn document_file(document: &DocumentBlock, origin: &str) -> Option<RenderableEvent> {
    let DocumentSource::Bytes(bytes) = &document.source else {
        return None;
    };
    // The document's own name, which is what the model was handed it under;
    // a tool that left it empty gets the kind instead, since Welt drops a
    // nameless file.
    let base = if document.name.is_empty() {
        "document"
    } else {
        &document.name
    };
    file_event(format!("{base}.{}", token(document.format)), bytes, origin)
}

fn video_file(video: &VideoBlock, origin: &str) -> Option<RenderableEvent> {
    let VideoSource::Bytes(bytes) = &video.source else {
        return None;
    };
    file_event(format!("video.{}", token(video.format)), bytes, origin)
}

/// The SDK's own token for a format, which is the file's extension.
fn token(format: impl Serialize) -> String {
    match serde_json::to_value(format) {
        Ok(Value::String(token)) => token,
        // The SDK's formats are unit variants, serialized as their tokens.
        _ => unreachable!("a format serializes as a string"),
    }
}

fn file_event(name: String, bytes: &[u8], origin: &str) -> Option<RenderableEvent> {
    if bytes.is_empty() {
        // Slack refuses a zero-byte upload, and the whole reply fails with
        // it, so an empty file does not go on the wire.
        tracing::warn!("Skipped an empty file from {origin}: {name}");
        return None;
    }
    Some(RenderableEvent::File {
        name,
        bytes: bytes.to_vec(),
    })
}

fn interrupt_events(result: &AgentResult) -> Vec<RenderableEvent> {
    result
        .interrupts()
        .iter()
        .map(|interrupt| RenderableEvent::Interrupt {
            id: interrupt.id.clone(),
            name: interrupt.name.clone(),
            reason: interrupt.reason.clone(),
        })
        .collect()
}

/// Reduce an agent stream to the subset Welt renders.
///
/// Each event goes through a [`Renderer`] taking files from the tools named
/// in `files_from`; an error from the stream passes through as it is.
pub fn renderable_events<S, E, I, N>(
    events: S,
    files_from: I,
) -> impl Stream<Item = Result<RenderableEvent, E>>
where
    S: Stream<Item = Result<AgentStreamEvent, E>>,
    I: IntoIterator<Item = N>,
    N: Into<String>,
{
    let mut renderer = Renderer::new(files_from);
    events.flat_map(move |item| {
        stream::iter(match item {
            Ok(event) => renderer.render(&event).into_iter().map(Ok).collect(),
            Err(error) => vec![Err(error)],
        })
    })
}
