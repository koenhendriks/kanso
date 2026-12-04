//! The Slack step of the setup: the session of the user's own Slack login,
//! copied from the browser, tested before it is saved.

use tui_input::Input;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SlackField {
    #[default]
    Token,
    Cookie,
}

pub const SLACK_FIELDS: [SlackField; 2] = [SlackField::Token, SlackField::Cookie];

#[derive(Default)]
pub struct SlackForm {
    pub token: Input,
    pub cookie: Input,
    pub focus: SlackField,
    pub error: Option<String>,
}

impl SlackForm {
    pub fn input(&mut self) -> &mut Input {
        match self.focus {
            SlackField::Token => &mut self.token,
            SlackField::Cookie => &mut self.cookie,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.token.value().trim().is_empty() && self.cookie.value().trim().is_empty()
    }

    /// The field to fill in first, when only one of the two is.
    pub fn first_empty(&self) -> Option<SlackField> {
        [
            (SlackField::Token, &self.token),
            (SlackField::Cookie, &self.cookie),
        ]
        .into_iter()
        .find(|(_, input)| input.value().trim().is_empty())
        .map(|(field, _)| field)
    }
}
