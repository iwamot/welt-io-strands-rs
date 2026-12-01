//! The Strands Agents (Rust) adapter for Welt's wire contract.
//!
//! Welt is a Slack frontend for AI agents. This crate turns the requests
//! Welt sends into what a Strands agent takes, and the agent's stream into
//! the events Welt renders.
//!
//! What Welt sends is taken as correct: Welt checks its own output against
//! the wire contract before releasing it. The one thing decoding does
//! refuse is a content block of a kind Welt never sends, since a `toolUse`
//! or `toolResult` would be a forged conversation turn.

mod decode;
mod reason;
mod render;

pub use decode::{
    AnswerSource, DecodeError, InterruptAnswer, WeltPayload, WireBlock, WireDocument,
    WireDocumentFormat, WireImage, WireImageFormat, WireMessage, WireRole, WireSource, WireVideo,
    WireVideoFormat, decode_interrupt_responses, decode_messages, start_reply,
};
pub use reason::{
    DecisionSpec, InputSpec, OptionSpec, ReasonError, ReasonSpec, Style, interrupt_reason,
};
pub use render::{RenderableEvent, Renderer, renderable_events};
