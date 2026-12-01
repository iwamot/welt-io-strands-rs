//! What rendering the agent's stream promises, checked over the events,
//! formats and sources the SDK can produce.

use futures::executor::block_on;
use futures::{StreamExt as _, stream};
use serde_json::{Value, json};
use strands::hooks::{
    AfterToolCallEventData, BeforeToolCallEventData, ModelMessageEventData,
    ModelStreamUpdateEventData, ToolResultEventData,
};
use strands::{
    AgentResult, AgentStreamEvent, ContentBlock, ContentBlockDelta, DocumentBlock, DocumentFormat,
    DocumentSource, ImageBlock, ImageFormat, ImageSource, Interrupt, JsonBlock, Message,
    ModelContentBlockDeltaEvent, ModelContentBlockStartEvent, ModelContentBlockStopEvent,
    ModelMessageStartEvent, Role, S3Location, StopReason, TextBlock, TextDelta, ToolResultBlock,
    ToolResultContent, ToolResultStatus, ToolUse, ToolUseInputDelta, ToolUseStart, VideoBlock,
    VideoFormat, VideoSource,
};
use welt_io_strands::{RenderableEvent, Renderer, renderable_events};

const IMAGE_FORMATS: [(ImageFormat, &str); 5] = [
    (ImageFormat::Png, "png"),
    (ImageFormat::Jpg, "jpg"),
    (ImageFormat::Jpeg, "jpeg"),
    (ImageFormat::Gif, "gif"),
    (ImageFormat::Webp, "webp"),
];
const DOCUMENT_FORMATS: [(DocumentFormat, &str); 11] = [
    (DocumentFormat::Pdf, "pdf"),
    (DocumentFormat::Csv, "csv"),
    (DocumentFormat::Doc, "doc"),
    (DocumentFormat::Docx, "docx"),
    (DocumentFormat::Xls, "xls"),
    (DocumentFormat::Xlsx, "xlsx"),
    (DocumentFormat::Html, "html"),
    (DocumentFormat::Txt, "txt"),
    (DocumentFormat::Md, "md"),
    (DocumentFormat::Json, "json"),
    (DocumentFormat::Xml, "xml"),
];
const VIDEO_FORMATS: [(VideoFormat, &str); 9] = [
    (VideoFormat::Mkv, "mkv"),
    (VideoFormat::Mov, "mov"),
    (VideoFormat::Mp4, "mp4"),
    (VideoFormat::Webm, "webm"),
    (VideoFormat::Flv, "flv"),
    (VideoFormat::Mpeg, "mpeg"),
    (VideoFormat::Mpg, "mpg"),
    (VideoFormat::Wmv, "wmv"),
    (VideoFormat::ThreeGp, "3gp"),
];

fn delta(text: &str) -> AgentStreamEvent {
    AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
        ModelContentBlockDeltaEvent::new(ContentBlockDelta::Text(TextDelta::new(text))).into(),
    ))
}

fn tool_start(name: &str, id: &str) -> AgentStreamEvent {
    AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
        ModelContentBlockStartEvent::new()
            .with_start(ToolUseStart::new(name, id))
            .into(),
    ))
}

fn before_call(name: &str, id: &str) -> AgentStreamEvent {
    AgentStreamEvent::BeforeToolCall(BeforeToolCallEventData::new(ToolUse::new(
        name,
        id,
        json!({}),
    )))
}

fn tool_result(
    id: &str,
    status: ToolResultStatus,
    content: Vec<ToolResultContent>,
) -> AgentStreamEvent {
    AgentStreamEvent::ToolResult(ToolResultEventData::new(ToolResultBlock::new(
        id, status, content,
    )))
}

fn model_message(content: Vec<ContentBlock>) -> AgentStreamEvent {
    AgentStreamEvent::ModelMessage(ModelMessageEventData::new(
        Message::new(Role::Assistant, content),
        StopReason::EndTurn,
    ))
}

fn agent_result(interrupts: Vec<Interrupt>) -> AgentStreamEvent {
    AgentStreamEvent::AgentResult(
        AgentResult::new(StopReason::Interrupt, Message::new(Role::Assistant, vec![]))
            .with_interrupts(interrupts),
    )
}

fn render_all(renderer: &mut Renderer, events: &[AgentStreamEvent]) -> Vec<RenderableEvent> {
    events
        .iter()
        .flat_map(|event| renderer.render(event))
        .collect()
}

fn file(name: &str, bytes: &[u8]) -> RenderableEvent {
    RenderableEvent::File {
        name: name.to_owned(),
        bytes: bytes.to_vec(),
    }
}

/// Every file block the SDK can hold in bytes, with the filename Welt
/// should upload it under: the block's kind (or a document's own name)
/// plus the format token as the extension.
fn file_blocks(bytes: &[u8]) -> Vec<(ContentBlock, String)> {
    let mut blocks = Vec::new();
    for (format, token) in IMAGE_FORMATS {
        blocks.push((
            ContentBlock::Image(ImageBlock::new(format, ImageSource::Bytes(bytes.to_vec()))),
            format!("image.{token}"),
        ));
    }
    for (format, token) in DOCUMENT_FORMATS {
        for (name, expected) in [
            ("report-1a2b", "report-1a2b"),
            ("", "document"),
            ("a.b", "a.b"),
        ] {
            blocks.push((
                ContentBlock::Document(DocumentBlock::new(
                    name,
                    format,
                    DocumentSource::Bytes(bytes.to_vec()),
                )),
                format!("{expected}.{token}"),
            ));
        }
    }
    for (format, token) in VIDEO_FORMATS {
        blocks.push((
            ContentBlock::Video(VideoBlock::new(format, VideoSource::Bytes(bytes.to_vec()))),
            format!("video.{token}"),
        ));
    }
    blocks
}

/// File blocks whose file lives somewhere other than bytes they carry.
fn elsewhere_blocks() -> Vec<ContentBlock> {
    let s3 = || S3Location::new("s3://bucket/key");
    vec![
        ContentBlock::Image(ImageBlock::new(
            ImageFormat::Png,
            ImageSource::Location(s3()),
        )),
        ContentBlock::Image(ImageBlock::new(
            ImageFormat::Png,
            ImageSource::Url("https://example.com/a.png".to_owned()),
        )),
        ContentBlock::Document(DocumentBlock::new(
            "d",
            DocumentFormat::Pdf,
            DocumentSource::Location(s3()),
        )),
        ContentBlock::Document(DocumentBlock::new(
            "d",
            DocumentFormat::Txt,
            DocumentSource::Text("text".to_owned()),
        )),
        ContentBlock::Document(DocumentBlock::new(
            "d",
            DocumentFormat::Txt,
            DocumentSource::Content(vec![TextBlock::new("text")]),
        )),
        ContentBlock::Video(VideoBlock::new(
            VideoFormat::Mp4,
            VideoSource::Location(s3()),
        )),
    ]
}

fn as_tool_content(block: ContentBlock) -> ToolResultContent {
    match block {
        ContentBlock::Image(image) => ToolResultContent::Image(image),
        ContentBlock::Document(document) => ToolResultContent::Document(document),
        ContentBlock::Video(video) => ToolResultContent::Video(video),
        _ => panic!("not a file block"),
    }
}

#[test]
fn the_text_is_the_non_empty_deltas_in_order() {
    let chunks = ["Hel", "", "lo", " ", "", "世界\n", "!"];
    for end in 0..=chunks.len() {
        let events: Vec<_> = chunks[..end].iter().map(|text| delta(text)).collect();
        let rendered = render_all(&mut Renderer::default(), &events);
        let expected: Vec<_> = chunks[..end]
            .iter()
            .filter(|text| !text.is_empty())
            .map(|text| RenderableEvent::Data((*text).to_owned()))
            .collect();
        assert_eq!(rendered, expected);
    }
}

#[test]
fn a_tool_use_start_announces_the_call() {
    for (name, id) in [("current_time", "tooluse_1"), ("x", "")] {
        assert_eq!(
            Renderer::default().render(&tool_start(name, id)),
            [RenderableEvent::CurrentToolUse {
                tool_use_id: id.to_owned(),
                name: name.to_owned(),
            }]
        );
    }
}

#[test]
fn events_with_nothing_to_render_are_dropped() {
    let silent = [
        AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
            ModelContentBlockStartEvent::new().into(),
        )),
        AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
            ModelContentBlockDeltaEvent::new(ContentBlockDelta::ToolUseInput(
                ToolUseInputDelta::new("{\"a\":"),
            ))
            .into(),
        )),
        AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
            ModelMessageStartEvent::new(Role::Assistant).into(),
        )),
        AgentStreamEvent::ModelStreamUpdate(ModelStreamUpdateEventData::new(
            ModelContentBlockStopEvent::new().into(),
        )),
        before_call("create_sample_file", "t1"),
        AgentStreamEvent::AfterToolCall(AfterToolCallEventData::new(
            ToolUse::new("create_sample_file", "t1", json!({})),
            ToolResultBlock::success("t1", vec![]),
        )),
        // Text the model's message carries already went out as deltas.
        model_message(vec![ContentBlock::text("done")]),
        agent_result(vec![]),
    ];
    let mut renderer = Renderer::new(["create_sample_file"]);
    for event in &silent {
        assert_eq!(renderer.render(event), [], "{event:?}");
    }
}

#[test]
fn every_file_the_model_returns_goes_to_the_thread() {
    for bytes in [vec![0x00], (0..=255).collect::<Vec<u8>>()] {
        let blocks = file_blocks(&bytes);
        let mut content = vec![ContentBlock::text("Here you go.")];
        content.extend(blocks.iter().map(|(block, _)| block.clone()));
        content.extend(elsewhere_blocks());
        let rendered = Renderer::default().render(&model_message(content));
        let expected: Vec<_> = blocks.iter().map(|(_, name)| file(name, &bytes)).collect();
        assert_eq!(rendered, expected);
    }
}

#[test]
fn a_tools_files_go_only_when_the_tool_was_announced_and_listed() {
    let bytes = b"fruit,count\napple,3\n";
    let blocks = file_blocks(bytes);
    let mut content = vec![
        ToolResultContent::Text(TextBlock::new("Created.")),
        ToolResultContent::Json(JsonBlock::new(json!({"ok": true}))),
    ];
    content.extend(
        blocks
            .iter()
            .map(|(block, _)| as_tool_content(block.clone())),
    );
    content.extend(elsewhere_blocks().into_iter().map(as_tool_content));
    let files: Vec<_> = blocks.iter().map(|(_, name)| file(name, bytes)).collect();

    for status in [ToolResultStatus::Success, ToolResultStatus::Error] {
        for announced in [None, Some("create_sample_file"), Some("current_time")] {
            for files_from in [
                &[][..],
                &["create_sample_file"][..],
                &["current_time", "create_sample_file"][..],
            ] {
                let mut renderer = Renderer::new(files_from.iter().copied());
                if let Some(name) = announced {
                    assert_eq!(renderer.render(&before_call(name, "t1")), []);
                }
                let output = renderer.render(&tool_result("t1", status, content.clone()));
                let mut expected = vec![RenderableEvent::ToolResult {
                    tool_use_id: "t1".to_owned(),
                    status,
                }];
                if announced.is_some_and(|name| files_from.contains(&name)) {
                    expected.extend(files.clone());
                }
                assert_eq!(output, expected, "{status:?} {announced:?} {files_from:?}");
            }
        }
    }
}

#[test]
fn a_tool_is_named_by_its_own_call_only() {
    let content = vec![as_tool_content(file_blocks(b"x")[0].0.clone())];
    let rendered = render_all(
        &mut Renderer::new(["create_sample_file"]),
        &[
            before_call("create_sample_file", "t1"),
            before_call("current_time", "t2"),
            tool_result("t2", ToolResultStatus::Success, content.clone()),
            tool_result("t1", ToolResultStatus::Success, content.clone()),
            tool_result("t3", ToolResultStatus::Success, content),
        ],
    );
    let result = |id: &str| RenderableEvent::ToolResult {
        tool_use_id: id.to_owned(),
        status: ToolResultStatus::Success,
    };
    assert_eq!(
        rendered,
        [
            result("t2"),
            result("t1"),
            file("image.png", b"x"),
            result("t3")
        ]
    );
}

#[test]
fn an_empty_file_is_dropped() {
    let blocks = file_blocks(&[]);
    let content: Vec<_> = blocks.iter().map(|(block, _)| block.clone()).collect();
    assert_eq!(
        Renderer::default().render(&model_message(content.clone())),
        []
    );

    let mut listing = Renderer::new(["create_sample_file"]);
    listing.render(&before_call("create_sample_file", "t1"));
    let rendered = listing.render(&tool_result(
        "t1",
        ToolResultStatus::Success,
        content.into_iter().map(as_tool_content).collect(),
    ));
    assert_eq!(
        rendered,
        [RenderableEvent::ToolResult {
            tool_use_id: "t1".to_owned(),
            status: ToolResultStatus::Success,
        }]
    );
}

#[test]
fn every_pending_interrupt_is_rendered_as_raised() {
    let reasons = [
        Some(json!({"message": "May I?", "approve": {}, "reject": {"label": "Cancel"}})),
        Some(json!("plain text")),
        Some(json!(null)),
        None,
    ];
    for count in 0..=reasons.len() {
        let interrupts: Vec<_> = reasons[..count]
            .iter()
            .enumerate()
            .map(|(index, reason)| {
                let interrupt =
                    Interrupt::new(format!("tool:t{index}:approval"), format!("name-{index}"));
                match reason {
                    Some(reason) => interrupt.with_reason(reason.clone()),
                    None => interrupt,
                }
            })
            .collect();
        let rendered = Renderer::default().render(&agent_result(interrupts));
        let expected: Vec<_> = reasons[..count]
            .iter()
            .enumerate()
            .map(|(index, reason)| RenderableEvent::Interrupt {
                id: format!("tool:t{index}:approval"),
                name: format!("name-{index}"),
                reason: reason.clone(),
            })
            .collect();
        assert_eq!(rendered, expected);
    }
}

#[test]
fn each_event_serializes_as_the_wire_event() {
    let cases: [(RenderableEvent, Value); 7] = [
        (
            RenderableEvent::Data("Hi".to_owned()),
            json!({"data": "Hi"}),
        ),
        (
            RenderableEvent::CurrentToolUse {
                tool_use_id: "t1".to_owned(),
                name: "current_time".to_owned(),
            },
            json!({"current_tool_use": {"toolUseId": "t1", "name": "current_time"}}),
        ),
        (
            RenderableEvent::ToolResult {
                tool_use_id: "t1".to_owned(),
                status: ToolResultStatus::Success,
            },
            json!({"tool_result": {"toolUseId": "t1", "status": "success"}}),
        ),
        (
            RenderableEvent::ToolResult {
                tool_use_id: "t2".to_owned(),
                status: ToolResultStatus::Error,
            },
            json!({"tool_result": {"toolUseId": "t2", "status": "error"}}),
        ),
        (
            file("sample.csv", b"fruit,count\n"),
            json!({"file": {"name": "sample.csv", "bytes": "ZnJ1aXQsY291bnQK"}}),
        ),
        (
            RenderableEvent::Interrupt {
                id: "tool:t1:approval".to_owned(),
                name: "approval".to_owned(),
                reason: Some(json!({"message": "May I?"})),
            },
            json!({"interrupt": {"id": "tool:t1:approval", "name": "approval", "reason": {"message": "May I?"}}}),
        ),
        (
            RenderableEvent::Interrupt {
                id: "i".to_owned(),
                name: "n".to_owned(),
                reason: None,
            },
            json!({"interrupt": {"id": "i", "name": "n", "reason": null}}),
        ),
    ];
    for (event, wire) in cases {
        assert_eq!(serde_json::to_value(&event).unwrap(), wire);
    }
}

#[test]
fn the_stream_keeps_order_state_and_errors() {
    let content = vec![as_tool_content(file_blocks(b"x")[0].0.clone())];
    let events: Vec<Result<AgentStreamEvent, String>> = vec![
        Ok(delta("Let me")),
        Ok(tool_start("create_sample_file", "t1")),
        Ok(before_call("create_sample_file", "t1")),
        Err("throttled".to_owned()),
        Ok(tool_result("t1", ToolResultStatus::Success, content)),
        Ok(delta("")),
        Ok(delta("Done.")),
        Ok(agent_result(vec![Interrupt::new("i", "n")])),
    ];
    let rendered: Vec<_> = block_on(
        renderable_events(stream::iter(events), ["create_sample_file"]).collect::<Vec<_>>(),
    );
    assert_eq!(
        rendered,
        [
            Ok(RenderableEvent::Data("Let me".to_owned())),
            Ok(RenderableEvent::CurrentToolUse {
                tool_use_id: "t1".to_owned(),
                name: "create_sample_file".to_owned(),
            }),
            Err("throttled".to_owned()),
            Ok(RenderableEvent::ToolResult {
                tool_use_id: "t1".to_owned(),
                status: ToolResultStatus::Success,
            }),
            Ok(file("image.png", b"x")),
            Ok(RenderableEvent::Data("Done.".to_owned())),
            Ok(RenderableEvent::Interrupt {
                id: "i".to_owned(),
                name: "n".to_owned(),
                reason: None,
            }),
        ]
    );
}
