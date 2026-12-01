//! The structured interrupt reasons Welt renders as buttons and a text field.

use std::fmt;

use serde::Serialize;
use serde_json::Value;

/// How Welt colors a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// The button for the action the prompt expects.
    Primary,
    /// The button for an action that destroys or cannot be undone.
    Danger,
}

/// The look of the approve or reject button, which Welt words itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DecisionSpec {
    /// The button's text, in place of Welt's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The button's color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
}

/// One button of a structured interrupt reason.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OptionSpec {
    /// What the interrupt is answered with when the button is pressed.
    pub value: Value,
    /// The button's text; Welt shows the value when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The button's color.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
}

/// The free-text field of a structured interrupt reason.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct InputSpec {
    /// The field's label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether the field takes several lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multiline: Option<bool>,
}

/// What a reason asks Welt to render.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ReasonSpec {
    /// The question the prompt asks.
    pub message: String,
    /// An approve button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approve: Option<DecisionSpec>,
    /// A reject button.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reject: Option<DecisionSpec>,
    /// Buttons that answer with a value of their own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<OptionSpec>>,
    /// A free-text field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<InputSpec>,
}

/// A reason Welt would not render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonError(String);

impl fmt::Display for ReasonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReasonError {}

/// Build the interrupt reason Welt renders as buttons and a text field.
///
/// The shape is the type's to keep: which keys there are, what each holds,
/// and which styles there are. What is checked here is what a type cannot
/// say — that the message, a list of options, and any label are not empty.
/// Welt's own rendering caps (how many buttons fit, how long a value may
/// be) stay Welt's to enforce.
///
/// # Errors
///
/// Returns a [`ReasonError`] when the message, the options, or a label is
/// empty.
///
/// # Panics
///
/// Never: every field of a [`ReasonSpec`] serializes to JSON.
pub fn interrupt_reason(spec: &ReasonSpec) -> Result<Value, ReasonError> {
    if spec.message.is_empty() {
        return Err(ReasonError("message must not be empty".into()));
    }
    for (decision, subject) in [(&spec.approve, "approve"), (&spec.reject, "reject")] {
        if let Some(decision) = decision {
            refuse_empty_label(decision.label.as_deref(), &format!("{subject}'s label"))?;
        }
    }
    if let Some(options) = &spec.options {
        if options.is_empty() {
            return Err(ReasonError(
                "options must not be empty; leave them out to show no buttons".into(),
            ));
        }
        for option in options {
            refuse_empty_label(option.label.as_deref(), "an option's label")?;
        }
    }
    if let Some(input) = &spec.input {
        refuse_empty_label(input.label.as_deref(), "input's label")?;
    }
    Ok(serde_json::to_value(spec).expect("a reason serializes to JSON"))
}

fn refuse_empty_label(label: Option<&str>, subject: &str) -> Result<(), ReasonError> {
    if label == Some("") {
        return Err(ReasonError(format!("{subject} must not be empty")));
    }
    Ok(())
}
