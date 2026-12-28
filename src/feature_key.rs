//! The key of a feature, command, view or agent prompt (`feature-key`): one key, written as a
//! single character or as `bind` writes keys, such as `ctrl+p`, or `none`, which unsets a
//! default key.

use crossterm::event::{KeyCode, KeyModifiers};
use serde::{Deserialize, Deserializer, de};
use std::{collections::BTreeMap, fmt};

/// What unsets a default feature key.
pub(crate) const NONE: &str = "none";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeatureKey {
    pub modifiers: KeyModifiers,
    pub code: KeyCode,
}

impl From<char> for FeatureKey {
    fn from(c: char) -> Self {
        Self {
            modifiers: KeyModifiers::NONE,
            code: KeyCode::Char(c),
        }
    }
}

impl PartialEq<char> for FeatureKey {
    fn eq(&self, c: &char) -> bool {
        self.char() == Some(*c)
    }
}

impl FeatureKey {
    /// `input` as a feature key: a single character is that key, whatever it is, and anything
    /// else must be one key as `bind` writes keys.
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut chars = input.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return Ok(c.into());
        }
        match crate::key_parser::parse_config_keys(input) {
            Ok(("", keys)) if keys.len() == 1 => Ok(Self {
                modifiers: keys[0].0,
                code: keys[0].1,
            }),
            _ => Err(format!(
                "`{input}` is not one key, written as a character or as bind writes keys"
            )),
        }
    }

    /// The key as the TUI receives it, for matching against key bindings.
    pub fn events(&self) -> Vec<(KeyModifiers, KeyCode)> {
        vec![(self.modifiers, self.code)]
    }

    /// The character, for a key with no modifiers that is one.
    pub fn char(&self) -> Option<char> {
        match (self.modifiers, self.code) {
            (KeyModifiers::NONE, KeyCode::Char(c)) => Some(c),
            _ => None,
        }
    }
}

/// As [`FeatureKey::parse`] reads it.
impl fmt::Display for FeatureKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(c) = self.char() {
            return write!(f, "{c}");
        }
        // A terminal sends shift+tab as backtab, with or without shift.
        let (modifiers, code) = match self.code {
            KeyCode::BackTab => (self.modifiers | KeyModifiers::SHIFT, KeyCode::Tab),
            code => (self.modifiers, code),
        };
        for (modifier, name) in [
            (KeyModifiers::CONTROL, "ctrl"),
            (KeyModifiers::ALT, "alt"),
            (KeyModifiers::SHIFT, "shift"),
            (KeyModifiers::SUPER, "super"),
            (KeyModifiers::HYPER, "hyper"),
            (KeyModifiers::META, "meta"),
        ] {
            if modifiers.contains(modifier) {
                write!(f, "{name}+")?;
            }
        }
        match code {
            KeyCode::Char(' ') => write!(f, "space"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::F(n) => write!(f, "f{n}"),
            KeyCode::Backspace => write!(f, "backspace"),
            KeyCode::Enter => write!(f, "enter"),
            KeyCode::Left => write!(f, "left"),
            KeyCode::Right => write!(f, "right"),
            KeyCode::Up => write!(f, "up"),
            KeyCode::Down => write!(f, "down"),
            KeyCode::Home => write!(f, "home"),
            KeyCode::End => write!(f, "end"),
            KeyCode::PageUp => write!(f, "pageup"),
            KeyCode::PageDown => write!(f, "pagedown"),
            KeyCode::Tab => write!(f, "tab"),
            KeyCode::Delete => write!(f, "delete"),
            KeyCode::Insert => write!(f, "insert"),
            KeyCode::Esc => write!(f, "esc"),
            KeyCode::CapsLock => write!(f, "capslock"),
            code => write!(f, "{code:?}"),
        }
    }
}

impl<'de> Deserialize<'de> for FeatureKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        Self::parse(&input).map_err(de::Error::custom)
    }
}

/// A feature's entry in `feature_keys`: its key, or `none`.
pub(crate) struct Entry(pub Option<FeatureKey>);

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        if input == NONE {
            return Ok(Self(None));
        }
        FeatureKey::parse(&input)
            .map(|key| Self(Some(key)))
            .map_err(de::Error::custom)
    }
}

/// `feature_keys` less the features whose entry is `none`.
pub(crate) fn deserialize_keys<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, FeatureKey>, D::Error> {
    Ok(BTreeMap::<String, Entry>::deserialize(deserializer)?
        .into_iter()
        .filter_map(|(feature, Entry(key))| Some((feature, key?)))
        .collect())
}

/// What a feature key's name is: the command, view, app or agent prompt of that name, in
/// that order, and otherwise a delta feature, which the key turns on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Named {
    Command,
    View,
    App,
    AgentPrompt,
    Feature,
}

impl Named {
    pub(crate) fn of(config: &crate::config::Config, name: &str) -> Self {
        let general = &config.general;
        if general.commands.contains_key(name) {
            Named::Command
        } else if general.views.contains_key(name) {
            Named::View
        } else if general.apps.contains_key(name) {
            Named::App
        } else if crate::ops::pr::is_agent_prompt(config, name) {
            Named::AgentPrompt
        } else {
            Named::Feature
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feature_key_reads_as_it_is_written() {
        for written in [
            "e",
            "+",
            "<",
            " ",
            "ctrl+p",
            "alt+enter",
            "ctrl+alt+x",
            "f5",
            "shift+tab",
        ] {
            assert_eq!(FeatureKey::parse(written).unwrap().to_string(), written);
        }
    }

    #[test]
    fn a_feature_key_is_one_key() {
        assert!(FeatureKey::parse("gr").is_err());
        assert!(FeatureKey::parse("ctrl+a+b").is_err());
        assert!(FeatureKey::parse("").is_err());
    }
}
