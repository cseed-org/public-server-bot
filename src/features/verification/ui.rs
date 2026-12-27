//! Buttons and forms.

use super::NAME;
use crate::{
    features::{custom_id, roles},
    outbound::Outgoing,
};
use twilight_model::{
    application::interaction::{
        Interaction, InteractionData, modal::ModalInteractionComponent as Sent,
    },
    channel::message::{
        AllowedMentions, Component, MessageFlags,
        component::{ActionRow, Button, ButtonStyle, Label, TextInput, TextInputStyle},
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
};

/// What a button does. A form's answer uses `custom_id`s of its own.
pub(super) mod action {
    pub const START: &str = "start";
    pub const REMIND: &str = "remind";
    pub const DECLINE: &str = "decline";
    pub const ENTER: &str = "enter";
    pub const NICKNAME: &str = "nickname";
    pub const EMAIL_FORM: &str = "email";
    pub const CODE_FORM: &str = "code";
}

/// The one input that each form has.
const FIELD: &str = "value";

/// The feature that answers the press, its action, the label and the style.
pub(super) type Choice = (&'static str, &'static str, &'static str, ButtonStyle);

const fn own(action: &'static str, label: &'static str, main: bool) -> Choice {
    let style = if main {
        ButtonStyle::Primary
    } else {
        ButtonStyle::Secondary
    };
    (NAME, action, label, style)
}

/// Asks the officers. The roles feature answers it.
const fn help(reason: &'static str, label: &'static str) -> Choice {
    (roles::NAME, reason, label, ButtonStyle::Secondary)
}

pub(super) const VERIFY: Choice = own(action::START, "Verify", true);
pub(super) const REMIND: Choice = own(action::REMIND, "Remind me", false);
pub(super) const DECLINE: Choice = own(action::DECLINE, "No thanks", false);
pub(super) const ENTER: Choice = own(action::ENTER, "Enter code", true);
/// It opens the email form again, because the bot does not keep the address.
pub(super) const RESEND: Choice = own(action::START, "Resend code", false);
pub(super) const TRY_AGAIN: Choice = own(action::START, "Try again", true);
pub(super) const NICKNAME: Choice = own(action::NICKNAME, "Use my cseed name", false);

pub(super) const HELP: Choice = help("help:asked", "Get help");
pub(super) const HELP_LAPSED: Choice = help("help:lapsed", "Can't use that address");
pub(super) const HELP_TOO_MANY: Choice = help("help:too-many-codes", "Get help");
/// Only after a right code: it says that the membership exists.
pub(super) const HELP_SECOND_ACCOUNT: Choice = help("help:second-account", "Get help");

pub(super) fn message(text: impl Into<String>, choices: &[Choice]) -> Outgoing {
    let buttons: Vec<_> = choices
        .iter()
        .map(|(feature, action, label, style)| {
            Component::Button(Button {
                custom_id: Some(custom_id(feature, action)),
                disabled: false,
                emoji: None,
                id: None,
                label: Some((*label).to_owned()),
                sku_id: None,
                style: *style,
                url: None,
            })
        })
        .collect();
    let row = |components| {
        Component::ActionRow(ActionRow {
            components,
            id: None,
        })
    };
    Outgoing {
        text: text.into(),
        components: if buttons.is_empty() {
            Vec::new()
        } else {
            vec![row(buttons)]
        },
    }
}

struct Form {
    action: &'static str,
    title: &'static str,
    label: &'static str,
    hint: &'static str,
    lengths: (u16, u16),
}

#[allow(deprecated)] // The input has a deprecated field that has to be named.
fn open(form: &Form) -> InteractionResponse {
    let input = Component::TextInput(TextInput {
        custom_id: FIELD.to_owned(),
        id: None,
        label: None,
        max_length: Some(form.lengths.1),
        min_length: Some(form.lengths.0),
        placeholder: None,
        required: Some(true),
        style: TextInputStyle::Short,
        value: None,
    });
    InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: Some(InteractionResponseData {
            custom_id: Some(custom_id(NAME, form.action)),
            title: Some(form.title.to_owned()),
            components: Some(vec![Component::Label(Label {
                component: Box::new(input),
                description: Some(form.hint.to_owned()),
                id: None,
                label: form.label.to_owned(),
            })]),
            ..InteractionResponseData::default()
        }),
    }
}

pub(super) fn email_form() -> InteractionResponse {
    open(&Form {
        action: action::EMAIL_FORM,
        title: "Verify your membership",
        label: "School email",
        hint: "The one you joined cseed with, @uw.edu or @cs.washington.edu",
        lengths: (3, 254),
    })
}

pub(super) fn code_form() -> InteractionResponse {
    open(&Form {
        action: action::CODE_FORM,
        title: "Enter your code",
        label: "Code",
        hint: "The 6 digits from the email. Only the newest code works.",
        lengths: (6, 12),
    })
}

/// "The bot is thinking", which leaves 15 minutes for the real answer. In a server channel only
/// the person who pressed sees it, and the answer that replaces it.
pub(super) fn thinking(to: &Interaction) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::DeferredChannelMessageWithSource,
        data: Some(InteractionResponseData {
            allowed_mentions: Some(AllowedMentions::default()),
            flags: to.guild_id.map(|_| MessageFlags::EPHEMERAL),
            ..InteractionResponseData::default()
        }),
    }
}

/// What was typed into a form.
pub(super) fn typed(form: &Interaction) -> Option<&str> {
    fn find(component: &Sent) -> Option<&str> {
        match component {
            Sent::ActionRow(row) => row.components.iter().find_map(find),
            Sent::Label(label) => find(&label.component),
            Sent::TextInput(input) if input.custom_id == FIELD => Some(&input.value),
            _ => None,
        }
    }
    match form.data.as_ref()? {
        InteractionData::ModalSubmit(form) => form.components.iter().find_map(find),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape that Discord documents for a form with a label.
    #[test]
    fn forms_have_the_shape_that_discord_expects() {
        let form = serde_json::to_value(email_form()).unwrap();
        assert_eq!(form["type"], 9);
        assert_eq!(form["data"]["custom_id"], "verification:email");
        let label = &form["data"]["components"][0];
        assert_eq!(label["type"], 18);
        assert_eq!(label["component"]["type"], 4);
        assert_eq!(label["component"]["custom_id"], FIELD);
        for form in [email_form(), code_form()] {
            let form = serde_json::to_value(form).unwrap();
            let length = |text: &serde_json::Value| text.as_str().unwrap().chars().count();
            assert!(length(&form["data"]["title"]) <= 45);
            assert!(length(&form["data"]["components"][0]["label"]) <= 45);
            assert!(length(&form["data"]["components"][0]["description"]) <= 100);
        }
    }

    #[test]
    fn a_form_is_read_in_both_of_its_shapes() {
        use crate::testing::payloads::{button, form, form_json};
        assert_eq!(
            typed(&form("verification:code", &[(FIELD, "1")])),
            Some("1")
        );
        assert_eq!(typed(&form("verification:code", &[("other", "1")])), None);
        assert_eq!(typed(&button("verification:code", true)), None);
        let mut labelled = form_json("verification:code", &[]);
        labelled["data"]["components"] = serde_json::json!([{
            "type": 18, "id": 1,
            "component": {"type": 4, "id": 2, "custom_id": FIELD, "value": "2"},
        }]);
        assert_eq!(typed(&serde_json::from_value(labelled).unwrap()), Some("2"));
    }
}
