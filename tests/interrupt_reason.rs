//! What `interrupt_reason` promises: the reason Welt receives carries exactly
//! what was asked for, under the wire contract's keys, and a reason with an
//! empty message, empty options, or an empty label is refused.

use serde_json::{Map, Value, json};
use welt_io_strands::{DecisionSpec, InputSpec, OptionSpec, ReasonSpec, Style, interrupt_reason};

fn decisions() -> Vec<Option<DecisionSpec>> {
    vec![
        None,
        Some(DecisionSpec::default()),
        Some(DecisionSpec {
            label: Some("Deploy".into()),
            style: None,
        }),
        Some(DecisionSpec {
            label: Some("Cancel".into()),
            style: Some(Style::Primary),
        }),
        Some(DecisionSpec {
            label: None,
            style: Some(Style::Danger),
        }),
    ]
}

fn inputs() -> Vec<Option<InputSpec>> {
    vec![
        None,
        Some(InputSpec::default()),
        Some(InputSpec {
            label: Some("City".into()),
            multiline: None,
        }),
        Some(InputSpec {
            label: Some("Draft".into()),
            multiline: Some(true),
        }),
        Some(InputSpec {
            label: None,
            multiline: Some(false),
        }),
    ]
}

fn choices() -> Vec<Option<Vec<OptionSpec>>> {
    let values = [
        json!(true),
        json!(false),
        Value::Null,
        json!(0),
        json!(42),
        json!(""),
        json!(["a"]),
        json!({"d": "h"}),
    ];
    vec![
        None,
        Some(
            values
                .iter()
                .map(|value| OptionSpec {
                    value: value.clone(),
                    label: Some("Pick".into()),
                    style: None,
                })
                .collect(),
        ),
        Some(vec![
            OptionSpec {
                value: json!("y"),
                label: None,
                style: None,
            },
            OptionSpec {
                value: json!("n"),
                label: Some("Cancel".into()),
                style: None,
            },
        ]),
        Some(vec![
            OptionSpec {
                value: json!("y"),
                label: Some("Deploy".into()),
                style: Some(Style::Primary),
            },
            OptionSpec {
                value: json!("n"),
                label: None,
                style: Some(Style::Danger),
            },
        ]),
    ]
}

/// The wire form of a style, as Welt reads it.
fn style_wire(style: Style) -> Value {
    match style {
        Style::Primary => json!("primary"),
        Style::Danger => json!("danger"),
    }
}

/// The wire form of a widget: only the keys that were given.
fn widget_wire(fields: &[(&str, Option<Value>)]) -> Value {
    let mut object = Map::new();
    for (key, value) in fields {
        if let Some(value) = value {
            object.insert((*key).into(), value.clone());
        }
    }
    Value::Object(object)
}

fn decision_wire(decision: &DecisionSpec) -> Value {
    widget_wire(&[
        ("label", decision.label.clone().map(Value::String)),
        ("style", decision.style.map(style_wire)),
    ])
}

fn option_wire(option: &OptionSpec) -> Value {
    widget_wire(&[
        ("value", Some(option.value.clone())),
        ("label", option.label.clone().map(Value::String)),
        ("style", option.style.map(style_wire)),
    ])
}

fn input_wire(input: &InputSpec) -> Value {
    widget_wire(&[
        ("label", input.label.clone().map(Value::String)),
        ("multiline", input.multiline.map(Value::Bool)),
    ])
}

#[test]
fn every_widget_combination_reaches_welt_as_asked() {
    let mut checked = 0;
    for message in ["Deploy?", "日本語\n質問"] {
        for approve in decisions() {
            for reject in decisions() {
                for input in inputs() {
                    for options in choices() {
                        let spec = ReasonSpec {
                            message: message.into(),
                            approve: approve.clone(),
                            reject: reject.clone(),
                            options: options.clone(),
                            input: input.clone(),
                        };
                        let before = spec.clone();

                        let reason = interrupt_reason(&spec).unwrap();

                        let expected = widget_wire(&[
                            ("message", Some(json!(message))),
                            ("approve", approve.as_ref().map(decision_wire)),
                            ("reject", reject.as_ref().map(decision_wire)),
                            (
                                "options",
                                options
                                    .as_ref()
                                    .map(|o| Value::Array(o.iter().map(option_wire).collect())),
                            ),
                            ("input", input.as_ref().map(input_wire)),
                        ]);
                        assert_eq!(reason, expected, "{spec:?}");
                        assert_eq!(spec, before);
                        checked += 1;
                    }
                }
            }
        }
    }
    assert_eq!(checked, 2 * 5 * 5 * 5 * 4);
}

#[test]
fn leaves_welts_own_rendering_caps_to_welt() {
    let many = (0..26)
        .map(|i| OptionSpec {
            value: json!(format!("v{i}")),
            label: None,
            style: None,
        })
        .collect();
    let reason = interrupt_reason(&ReasonSpec {
        message: "m".into(),
        options: Some(many),
        ..ReasonSpec::default()
    })
    .unwrap();
    assert_eq!(reason["options"].as_array().unwrap().len(), 26);

    let long_value = vec![OptionSpec {
        value: json!("v".repeat(1801)),
        label: None,
        style: None,
    }];
    assert!(
        interrupt_reason(&ReasonSpec {
            message: "m".repeat(12_001),
            options: Some(long_value),
            ..ReasonSpec::default()
        })
        .is_ok()
    );
}

fn refused(spec: &ReasonSpec) -> String {
    interrupt_reason(spec).unwrap_err().to_string()
}

#[test]
fn refuses_an_empty_message() {
    assert_eq!(refused(&ReasonSpec::default()), "message must not be empty");
}

#[test]
fn refuses_empty_options() {
    let spec = ReasonSpec {
        message: "m".into(),
        options: Some(vec![]),
        ..ReasonSpec::default()
    };
    assert!(refused(&spec).starts_with("options must not be empty"));
}

#[test]
fn refuses_an_empty_label_wherever_it_is() {
    let empty = Some(String::new());
    let cases = [
        (
            ReasonSpec {
                message: "m".into(),
                approve: Some(DecisionSpec {
                    label: empty.clone(),
                    style: None,
                }),
                ..ReasonSpec::default()
            },
            "approve's label must not be empty",
        ),
        (
            ReasonSpec {
                message: "m".into(),
                reject: Some(DecisionSpec {
                    label: empty.clone(),
                    style: None,
                }),
                ..ReasonSpec::default()
            },
            "reject's label must not be empty",
        ),
        (
            ReasonSpec {
                message: "m".into(),
                options: Some(vec![OptionSpec {
                    value: json!("y"),
                    label: empty.clone(),
                    style: None,
                }]),
                ..ReasonSpec::default()
            },
            "an option's label must not be empty",
        ),
        (
            ReasonSpec {
                message: "m".into(),
                input: Some(InputSpec {
                    label: empty,
                    multiline: None,
                }),
                ..ReasonSpec::default()
            },
            "input's label must not be empty",
        ),
    ];
    for (spec, message) in cases {
        assert_eq!(refused(&spec), message);
    }
}
