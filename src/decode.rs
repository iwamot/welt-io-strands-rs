//! Welt's request payload, decoded into what a Strands agent takes.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;
use strands::{
    Agent, AgentStream, ContentBlock, DocumentBlock, DocumentFormat, DocumentSource, ImageBlock,
    ImageFormat, ImageSource, InterruptResponse, Message, Role, VideoBlock, VideoFormat,
    VideoSource,
};

/// Welt's invocation payload, which carries one of two envelopes.
///
/// Deserializing it is what tells the two apart: the payload is an object
/// with exactly one key, `messages` or `interrupt_responses`, and anything
/// else is refused.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeltPayload {
    /// A conversation turn: the Slack thread so far, as Converse-shaped
    /// messages.
    Messages(Vec<WireMessage>),
    /// The answers that resume an interrupted run, by interrupt id.
    InterruptResponses(BTreeMap<String, InterruptAnswer>),
}

/// One Converse-shaped message of Welt's payload.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireMessage {
    /// Who wrote the message.
    pub role: WireRole,
    /// The message's content blocks.
    pub content: Vec<WireBlock>,
}

/// Who wrote a message of Welt's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireRole {
    /// A person in the Slack thread.
    User,
    /// The agent's own earlier reply.
    Assistant,
}

/// One content block of Welt's payload.
///
/// These are the block kinds Welt sends, and deserializing refuses any
/// other. A `toolUse` or `toolResult` in particular is not a shape error
/// but a forged conversation turn: rebuilt as history, it would let whoever
/// reached the runtime put words the model treats as its own past actions
/// into the run.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireBlock {
    /// Text.
    Text(String),
    /// An image.
    Image(WireImage),
    /// A document.
    Document(WireDocument),
    /// A video.
    Video(WireVideo),
}

/// An image block of Welt's payload.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireImage {
    /// The image format.
    pub format: WireImageFormat,
    /// The image bytes.
    pub source: WireSource,
}

/// A document block of Welt's payload.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireDocument {
    /// The document's name.
    pub name: String,
    /// The document format.
    pub format: WireDocumentFormat,
    /// The document bytes.
    pub source: WireSource,
}

/// A video block of Welt's payload.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireVideo {
    /// The video format.
    pub format: WireVideoFormat,
    /// The video bytes.
    pub source: WireSource,
}

/// The bytes of a file block, base64-encoded as JSON carries them.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireSource {
    /// The file's bytes, in standard base64.
    pub bytes: String,
}

// The wire's format tokens are Converse's, a different vocabulary from the
// SDK's rather than a subset of it: the SDK is wider (`jpg`, `json` and
// `xml` are its own) and spells 3GP `3gp` where Converse spells it
// `three_gp`.

/// An image format token of Welt's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs, reason = "each variant is the format it names")]
pub enum WireImageFormat {
    Gif,
    Jpeg,
    Png,
    Webp,
}

/// A document format token of Welt's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs, reason = "each variant is the format it names")]
pub enum WireDocumentFormat {
    Csv,
    Doc,
    Docx,
    Html,
    Md,
    Pdf,
    Txt,
    Xls,
    Xlsx,
}

/// A video format token of Welt's payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs, reason = "each variant is the format it names")]
pub enum WireVideoFormat {
    Flv,
    Mkv,
    Mov,
    Mp4,
    Mpeg,
    Mpg,
    ThreeGp,
    Webm,
    Wmv,
}

/// One answer of Welt's resume payload: what it was, and where from.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptAnswer {
    /// The answer, as the widget gave it.
    pub value: Value,
    /// The widget the answer came from.
    pub source: AnswerSource,
}

/// The widget an interrupt answer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnswerSource {
    /// A button: one of the reason's options, or approve or reject.
    Option,
    /// The free-text field.
    Input,
}

/// A file block whose bytes are not valid base64.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError(String);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

/// Decode Welt's Converse-shaped messages into the messages Strands takes.
///
/// The block shapes match Strands' own, but the image, document and video
/// bytes arrive base64-encoded — JSON cannot carry raw bytes — and the
/// wire's `three_gp` video token is `3gp` in the SDK. Each message is
/// rebuilt with raw bytes and SDK format tokens.
///
/// # Errors
///
/// A [`DecodeError`] if a file block's bytes are not valid standard base64.
pub fn decode_messages(messages: &[WireMessage]) -> Result<Vec<Message>, DecodeError> {
    messages.iter().map(decoded_message).collect()
}

fn decoded_message(message: &WireMessage) -> Result<Message, DecodeError> {
    let role = match message.role {
        WireRole::User => Role::User,
        WireRole::Assistant => Role::Assistant,
    };
    let content = message
        .content
        .iter()
        .map(decoded_block)
        .collect::<Result<_, _>>()?;
    Ok(Message::new(role, content))
}

fn decoded_block(block: &WireBlock) -> Result<ContentBlock, DecodeError> {
    Ok(match block {
        WireBlock::Text(text) => ContentBlock::text(text.clone()),
        WireBlock::Image(image) => ContentBlock::Image(ImageBlock::new(
            image_format(image.format),
            ImageSource::Bytes(decoded_bytes(&image.source, "an image")?),
        )),
        WireBlock::Document(document) => ContentBlock::Document(DocumentBlock::new(
            document.name.clone(),
            document_format(document.format),
            DocumentSource::Bytes(decoded_bytes(&document.source, "a document")?),
        )),
        WireBlock::Video(video) => ContentBlock::Video(VideoBlock::new(
            video_format(video.format),
            VideoSource::Bytes(decoded_bytes(&video.source, "a video")?),
        )),
    })
}

/// Decode one block's base64 bytes.
///
/// The standard alphabet with its padding, as Welt encodes: the SDK's own
/// decoder lets whitespace and missing padding through, and a payload that
/// needs that leniency is not one Welt built.
fn decoded_bytes(source: &WireSource, subject: &str) -> Result<Vec<u8>, DecodeError> {
    STANDARD
        .decode(&source.bytes)
        .map_err(|error| DecodeError(format!("{subject}'s bytes are not valid base64: {error}")))
}

fn image_format(format: WireImageFormat) -> ImageFormat {
    match format {
        WireImageFormat::Gif => ImageFormat::Gif,
        WireImageFormat::Jpeg => ImageFormat::Jpeg,
        WireImageFormat::Png => ImageFormat::Png,
        WireImageFormat::Webp => ImageFormat::Webp,
    }
}

fn document_format(format: WireDocumentFormat) -> DocumentFormat {
    match format {
        WireDocumentFormat::Csv => DocumentFormat::Csv,
        WireDocumentFormat::Doc => DocumentFormat::Doc,
        WireDocumentFormat::Docx => DocumentFormat::Docx,
        WireDocumentFormat::Html => DocumentFormat::Html,
        WireDocumentFormat::Md => DocumentFormat::Md,
        WireDocumentFormat::Pdf => DocumentFormat::Pdf,
        WireDocumentFormat::Txt => DocumentFormat::Txt,
        WireDocumentFormat::Xls => DocumentFormat::Xls,
        WireDocumentFormat::Xlsx => DocumentFormat::Xlsx,
    }
}

fn video_format(format: WireVideoFormat) -> VideoFormat {
    match format {
        WireVideoFormat::Flv => VideoFormat::Flv,
        WireVideoFormat::Mkv => VideoFormat::Mkv,
        WireVideoFormat::Mov => VideoFormat::Mov,
        WireVideoFormat::Mp4 => VideoFormat::Mp4,
        WireVideoFormat::Mpeg => VideoFormat::Mpeg,
        WireVideoFormat::Mpg => VideoFormat::Mpg,
        WireVideoFormat::ThreeGp => VideoFormat::ThreeGp,
        WireVideoFormat::Webm => VideoFormat::Webm,
        WireVideoFormat::Wmv => VideoFormat::Wmv,
    }
}

/// Decode Welt's interrupt answers into Strands' resume input.
///
/// Each answer travels on as the value it was given, since what it means
/// is for the interrupting tool to decide. The widget it came from is
/// Welt's own vocabulary, and a tool that reads its own option values
/// already knows which of them it declared.
#[must_use]
pub fn decode_interrupt_responses(
    responses: &BTreeMap<String, InterruptAnswer>,
) -> Vec<InterruptResponse> {
    responses
        .iter()
        .map(|(id, answer)| InterruptResponse::new(id.clone(), answer.value.clone()))
        .collect()
}

/// Start the stream that replies to the payload Welt sent.
///
/// ```no_run
/// # async fn reply(agent: &mut strands::Agent, payload: welt_io_strands::WeltPayload) -> Result<(), Box<dyn std::error::Error>> {
/// use futures::StreamExt as _;
///
/// let stream = welt_io_strands::start_reply(agent, &payload)?;
/// let mut events = std::pin::pin!(welt_io_strands::renderable_events(stream, ["create_sample_file"]));
/// while let Some(event) = events.next().await {
///     println!("data: {}", serde_json::to_string(&event?)?);
/// }
/// # Ok(())
/// # }
/// ```
///
/// It decodes whichever envelope Welt sent — Converse-shaped `messages` for
/// a conversation turn, `interrupt_responses` for the answers that resume an
/// interrupted run — and streams the agent it was given on the result. What
/// comes back is the agent's raw stream, for [`renderable_events`] to
/// reduce.
///
/// Which agent that is stays with the caller. A conversation turn runs on a
/// fresh agent, because the Slack thread is the source of truth for
/// conversation history and the messages Welt sends carry it whole; a resume
/// runs on the agent that raised the interrupt, which the caller kept —
/// under the interrupt ids Welt sends back, or however else suits it.
///
/// [`renderable_events`]: crate::renderable_events
///
/// # Errors
///
/// A [`DecodeError`] if a file block's bytes are not valid standard base64.
pub fn start_reply<'a>(
    agent: &'a mut Agent,
    payload: &WeltPayload,
) -> Result<AgentStream<'a>, DecodeError> {
    Ok(match payload {
        WeltPayload::Messages(messages) => agent.stream(decode_messages(messages)?),
        WeltPayload::InterruptResponses(responses) => {
            agent.stream(decode_interrupt_responses(responses))
        }
    })
}
