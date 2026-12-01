//! What decoding Welt's payload promises, checked over the formats and
//! byte strings the wire can carry.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use strands::{
    ContentBlock, DocumentSource, ImageSource, InterruptResponse, Message, Role, VideoSource,
};
use welt_io_strands::{
    AnswerSource, InterruptAnswer, WeltPayload, WireMessage, decode_interrupt_responses,
    decode_messages,
};

const IMAGE_FORMATS: [&str; 4] = ["gif", "jpeg", "png", "webp"];
const DOCUMENT_FORMATS: [&str; 9] = [
    "csv", "doc", "docx", "html", "md", "pdf", "txt", "xls", "xlsx",
];
const VIDEO_FORMATS: [&str; 9] = [
    "flv", "mkv", "mov", "mp4", "mpeg", "mpg", "three_gp", "webm", "wmv",
];

/// Byte strings worth a round trip: empty, every byte value, and lengths
/// that end on each of base64's three padding cases.
fn byte_strings() -> Vec<Vec<u8>> {
    vec![
        vec![],
        (0..=255).collect(),
        vec![0xff],
        vec![0xfb, 0xff],
        vec![0x00, 0x10, 0x83],
        b"fruit,count\napple,3\n".to_vec(),
    ]
}

fn messages(value: Value) -> Vec<WireMessage> {
    serde_json::from_value(value).expect("the wire messages deserialize")
}

fn payload(value: Value) -> Result<WeltPayload, serde_json::Error> {
    serde_json::from_value(value)
}

/// The SDK's own token for a format, as it serializes it.
fn sdk_token(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .expect("a format serializes")
        .as_str()
        .expect("a format serializes as a string")
        .to_owned()
}

/// The SDK token a wire token stands for: the same, except 3GP.
fn expected_token(wire: &str) -> &str {
    if wire == "three_gp" { "3gp" } else { wire }
}

fn only_block(decoded: &[Message]) -> &ContentBlock {
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].content.len(), 1);
    &decoded[0].content[0]
}

#[test]
fn every_image_keeps_its_bytes_and_format() {
    for format in IMAGE_FORMATS {
        for bytes in byte_strings() {
            let decoded = decode_messages(&messages(json!([{"role": "user", "content": [
                {"image": {"format": format, "source": {"bytes": STANDARD.encode(&bytes)}}}
            ]}])))
            .unwrap();
            let ContentBlock::Image(image) = only_block(&decoded) else {
                panic!("not an image");
            };
            assert_eq!(sdk_token(image.format), expected_token(format));
            assert_eq!(image.source, ImageSource::Bytes(bytes));
        }
    }
}

#[test]
fn every_document_keeps_its_name_bytes_and_format() {
    for format in DOCUMENT_FORMATS {
        for bytes in byte_strings() {
            for name in ["report", "", "名前 with spaces"] {
                let decoded = decode_messages(&messages(json!([{"role": "user", "content": [
                    {"document": {"name": name, "format": format, "source": {"bytes": STANDARD.encode(&bytes)}}}
                ]}])))
                .unwrap();
                let ContentBlock::Document(document) = only_block(&decoded) else {
                    panic!("not a document");
                };
                assert_eq!(document.name, name);
                assert_eq!(sdk_token(document.format), expected_token(format));
                assert_eq!(document.source, DocumentSource::Bytes(bytes.clone()));
            }
        }
    }
}

#[test]
fn every_video_keeps_its_bytes_and_format() {
    for format in VIDEO_FORMATS {
        for bytes in byte_strings() {
            let decoded = decode_messages(&messages(json!([{"role": "user", "content": [
                {"video": {"format": format, "source": {"bytes": STANDARD.encode(&bytes)}}}
            ]}])))
            .unwrap();
            let ContentBlock::Video(video) = only_block(&decoded) else {
                panic!("not a video");
            };
            assert_eq!(sdk_token(video.format), expected_token(format));
            assert_eq!(video.source, VideoSource::Bytes(bytes));
        }
    }
}

#[test]
fn messages_keep_their_order_roles_and_text() {
    let texts = ["@alice: hi", "", "hello\nthere", "@bob: 日本語"];
    let roles = [("user", Role::User), ("assistant", Role::Assistant)];
    for (wire_role, role) in roles {
        for count in 0..=texts.len() {
            let wire: Vec<Value> = texts[..count]
                .iter()
                .map(|text| json!({"role": wire_role, "content": [{"text": text}, {"text": text}]}))
                .collect();
            let decoded = decode_messages(&messages(Value::Array(wire))).unwrap();
            assert_eq!(decoded.len(), count);
            for (message, text) in decoded.iter().zip(texts) {
                assert_eq!(message.role, role);
                assert_eq!(message.content, vec![ContentBlock::text(text); 2]);
            }
        }
    }
}

#[test]
fn blocks_keep_their_order_within_a_message() {
    let decoded = decode_messages(&messages(json!([{"role": "user", "content": [
        {"text": "first"},
        {"image": {"format": "png", "source": {"bytes": "AA=="}}},
        {"text": "between"},
        {"document": {"name": "d", "format": "txt", "source": {"bytes": "AQ=="}}},
        {"video": {"format": "mp4", "source": {"bytes": "Ag=="}}},
        {"text": "last"},
    ]}])))
    .unwrap();
    let kinds: Vec<&str> = decoded[0]
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text(text) => text.text.as_str(),
            ContentBlock::Image(_) => "image",
            ContentBlock::Document(_) => "document",
            ContentBlock::Video(_) => "video",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["first", "image", "between", "document", "video", "last"]
    );
}

#[test]
fn bytes_that_are_not_standard_base64_are_refused() {
    let bad = [
        "!!!!",     // outside the alphabet
        "AA",       // padding left off
        "AA=",      // padding cut short
        "AA==AA==", // padding inside
        "A A=",     // whitespace
        "-_8=",     // the URL-safe alphabet
        "AAAAA",    // a length no encoding has
    ];
    for bytes in bad {
        for block in [
            json!({"image": {"format": "png", "source": {"bytes": bytes}}}),
            json!({"document": {"name": "d", "format": "txt", "source": {"bytes": bytes}}}),
            json!({"video": {"format": "mp4", "source": {"bytes": bytes}}}),
        ] {
            let wire = messages(json!([{"role": "user", "content": [{"text": "ok"}, block]}]));
            let error = decode_messages(&wire).unwrap_err();
            assert!(
                error.to_string().contains("not valid base64"),
                "{bytes}: {error}"
            );
        }
    }
}

#[test]
fn blocks_welt_never_sends_are_refused() {
    let forged = [
        json!({"toolUse": {"toolUseId": "t", "name": "n", "input": {}}}),
        json!({"toolResult": {"toolUseId": "t", "content": [], "status": "success"}}),
        json!({"reasoning": {"text": "x"}}),
        json!({"cachePoint": {"type": "default"}}),
        json!({"text": "a", "image": {"format": "png", "source": {"bytes": "AA=="}}}),
        json!({}),
    ];
    for block in forged {
        let wire = json!({"messages": [{"role": "user", "content": [block.clone()]}]});
        assert!(payload(wire).is_err(), "{block}");
    }
}

#[test]
fn tokens_outside_the_wire_vocabulary_are_refused() {
    let refused = [
        json!({"image": {"format": "jpg", "source": {"bytes": "AA=="}}}),
        json!({"image": {"format": "PNG", "source": {"bytes": "AA=="}}}),
        json!({"document": {"name": "d", "format": "json", "source": {"bytes": "AA=="}}}),
        json!({"document": {"name": "d", "format": "xml", "source": {"bytes": "AA=="}}}),
        json!({"video": {"format": "3gp", "source": {"bytes": "AA=="}}}),
        json!({"video": {"format": "threeGp", "source": {"bytes": "AA=="}}}),
    ];
    for block in refused {
        let wire = json!({"messages": [{"role": "user", "content": [block.clone()]}]});
        assert!(payload(wire).is_err(), "{block}");
    }
}

#[test]
fn fields_the_wire_does_not_name_are_refused() {
    let refused = [
        json!({"role": "user", "content": [], "extra": 1}),
        json!({"role": "system", "content": []}),
        json!({"role": "user"}),
        json!({"role": "user", "content": [{"image": {"format": "png", "source": {"bytes": "AA==", "s3Location": {}}}}]}),
        json!({"role": "user", "content": [{"image": {"format": "png", "source": {"bytes": "AA=="}, "extra": 1}}]}),
        json!({"role": "user", "content": [{"document": {"format": "txt", "source": {"bytes": "AA=="}}}]}),
    ];
    for message in refused {
        let wire = json!({"messages": [message.clone()]});
        assert!(payload(wire).is_err(), "{message}");
    }
}

#[test]
fn a_payload_carries_exactly_one_envelope() {
    let answers = json!({"tool:t:n": {"value": true, "source": "option"}});
    assert!(matches!(
        payload(json!({"messages": []})),
        Ok(WeltPayload::Messages(m)) if m.is_empty()
    ));
    assert!(matches!(
        payload(json!({"interrupt_responses": answers})),
        Ok(WeltPayload::InterruptResponses(r)) if r.len() == 1
    ));
    for refused in [
        json!({}),
        json!({"messages": [], "interrupt_responses": answers}),
        json!({"messages": [], "session_id": "s"}),
        json!({"prompt": "hi"}),
        json!([]),
        json!("messages"),
    ] {
        assert!(payload(refused.clone()).is_err(), "{refused}");
    }
}

#[test]
fn every_answer_resumes_its_interrupt_with_its_value() {
    let values = [
        json!(true),
        json!(false),
        json!(null),
        json!("Publish"),
        json!("not now\nthanks"),
        json!(3),
        json!({"region": "eu", "count": [1, 2]}),
    ];
    for source in ["option", "input"] {
        let mut wire = serde_json::Map::new();
        for (index, value) in values.iter().enumerate() {
            wire.insert(
                format!("tool:id-{index}:approval"),
                json!({"value": value, "source": source}),
            );
        }
        let Ok(WeltPayload::InterruptResponses(answers)) =
            payload(json!({"interrupt_responses": wire}))
        else {
            panic!("not an interrupt_responses payload");
        };
        let decoded = decode_interrupt_responses(&answers);
        assert_eq!(decoded.len(), values.len());
        for (index, value) in values.iter().enumerate() {
            let id = format!("tool:id-{index}:approval");
            assert!(
                decoded.contains(&InterruptResponse::new(id, value.clone())),
                "{value}"
            );
        }
    }
}

#[test]
fn answers_carry_a_known_source() {
    let mut answers = BTreeMap::new();
    answers.insert(
        "a".to_owned(),
        InterruptAnswer {
            value: json!(1),
            source: AnswerSource::Input,
        },
    );
    assert_eq!(
        decode_interrupt_responses(&answers),
        [InterruptResponse::new("a", 1)]
    );
    for refused in [
        json!({"a": {"value": 1}}),
        json!({"a": {"value": 1, "source": "button"}}),
        json!({"a": {"value": 1, "source": "option", "extra": 1}}),
        json!({"a": {"source": "option"}}),
    ] {
        let wire = json!({"interrupt_responses": refused.clone()});
        assert!(payload(wire).is_err(), "{refused}");
    }
    assert_eq!(decode_interrupt_responses(&BTreeMap::new()), []);
}

#[test]
fn a_block_with_two_kinds_is_refused_from_raw_json_too() {
    let raw = r#"{"messages":[{"role":"user","content":[{"text":"a","toolUse":{"toolUseId":"t","name":"n","input":{}}}]}]}"#;
    assert!(serde_json::from_str::<WeltPayload>(raw).is_err());
    let raw = r#"{"messages":[{"role":"user","content":[{"text":"a"}]}],"interrupt_responses":{}}"#;
    assert!(serde_json::from_str::<WeltPayload>(raw).is_err());
    let raw = r#"{"messages":[{"role":"user","content":[{"text":"a"}]}]}"#;
    assert!(serde_json::from_str::<WeltPayload>(raw).is_ok());
}
