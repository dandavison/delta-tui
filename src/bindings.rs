use std::collections::BTreeMap;

use crate::feature_key::FeatureKey;

use crate::{
    key_parser,
    menu::{Menu, PendingMenu},
    ops::Op,
};
use crossterm::event::{KeyCode, KeyModifiers};

pub struct Bindings {
    vec: Vec<Binding>,
    /// Every operation each menu can bind, bound or not, for the list of them.
    table: Vec<Listed>,
}

/// An operation as the list of bindings shows it.
pub(crate) struct Listed {
    pub menu: Menu,
    pub op: Op,
    pub keys: Vec<String>,
    /// Whether the user set the keys.
    pub set_by_user: bool,
    pub default: Vec<String>,
}

// Used to parse the bindings coming out of `figment`. Invalid key strings are
// recorded in `errors` and skipped rather than stopping startup.
impl Bindings {
    /// The menus and actions of bindings by the names the user wrote. A binding of a menu or an
    /// action that does not exist is recorded in `errors` and skipped. An action that is not an
    /// op is taken as a menu argument, such as `--all`, only when it starts with `-`.
    pub(crate) fn menus(
        value: BTreeMap<String, BTreeMap<String, Vec<String>>>,
        errors: &mut Vec<String>,
    ) -> BTreeMap<Menu, BTreeMap<Op, Vec<String>>> {
        use serde::de::{Deserialize, value::StrDeserializer};
        type De<'a> = StrDeserializer<'a, serde::de::value::Error>;
        let mut menus = BTreeMap::new();
        for (menu_name, ops) in value {
            let Ok(menu) = Menu::deserialize(De::new(&menu_name)) else {
                let menus: Vec<String> = <Menu as strum::VariantNames>::VARIANTS
                    .iter()
                    .map(|menu| dashed(menu))
                    .collect();
                let reason = format!(
                    "no menu {}; menus are {}",
                    dashed(&menu_name),
                    menus.join(", ")
                );
                errors.extend(unknown(&menu_name, ops, &reason));
                continue;
            };
            let entry: &mut BTreeMap<Op, Vec<String>> = menus.entry(menu).or_default();
            for (op_name, binds) in ops {
                let op = Op::deserialize(De::new(&op_name))
                    .ok()
                    .filter(|op| !matches!(op, Op::ToggleArg(arg) if !arg.starts_with('-')));
                if let Some(op) = op {
                    entry.insert(op, binds);
                } else {
                    let reason =
                        format!("no action {} in {}", dashed(&op_name), dashed(&menu_name));
                    errors.extend(unknown(
                        &menu_name,
                        BTreeMap::from([(op_name, binds)]),
                        &reason,
                    ));
                }
            }
        }
        menus
    }

    pub(crate) fn from_menus(
        value: BTreeMap<Menu, BTreeMap<Op, Vec<String>>>,
        errors: &mut Vec<String>,
    ) -> Self {
        let mut bindings = Vec::new();
        let mut table = Vec::new();
        for (menu, ops) in value {
            for (op, binds) in ops {
                if !matches!(op, Op::ToggleArg(_) | Op::MoveToScreenLine(_)) {
                    table.push(Listed {
                        menu,
                        op: op.clone(),
                        keys: binds.clone(),
                        set_by_user: false,
                        default: binds.clone(),
                    });
                }
                for keys in binds {
                    if let Some(binding) = Binding::parse(menu, &keys, op.clone()) {
                        bindings.push(binding);
                    } else {
                        errors.push(format!(
                            "- {} (not a key)",
                            bind_line(menu.as_ref(), &op.config_name(), &keys)
                        ));
                    }
                }
            }
        }

        Self {
            vec: bindings,
            table,
        }
    }

    /// Says which bindings the user set, given whether they set each binding's
    /// path (`root.move_down`), and the default bindings. Bindings of the same keys are tried in
    /// turn, the user's first, and the first whose op has an action runs. A binding the user set
    /// displaces a default binding in the same menu whose keys start with its keys, or that its
    /// keys start with; two user-set bindings that conflict so are recorded in `errors` and the
    /// later one is dropped.
    pub(crate) fn set_by_user(
        mut self,
        defaults: &BTreeMap<Menu, BTreeMap<Op, Vec<String>>>,
        is_set: impl Fn(&str) -> bool,
        errors: &mut Vec<String>,
    ) -> Self {
        let is_user = |menu: Menu, op: &Op| {
            is_set(&format!("{}.{}", menu.as_ref(), op.config_name()))
                || (matches!(op, Op::Copy) && is_set(&format!("{}.copy_hash", menu.as_ref())))
        };

        for binding in &mut self.vec {
            binding.set_by_user = is_user(binding.menu, &binding.op);
        }

        let mut kept_indices: Vec<usize> = Vec::new();
        let mut drop_indices = std::collections::HashSet::new();
        for (idx, binding) in self.vec.iter().enumerate() {
            if !binding.set_by_user {
                continue;
            }
            if let Some(&prev_idx) = kept_indices.iter().find(|&&prev_idx| {
                let prev = &self.vec[prev_idx];
                prev.menu == binding.menu
                    && prev.op != binding.op
                    && prefix_conflict(&prev.keys, &binding.keys)
            }) {
                let prev = &self.vec[prev_idx];
                errors.push(format!(
                    "- {} conflicts with {}",
                    bind_line(prev.menu.as_ref(), &prev.op.config_name(), &prev.raw),
                    bind_line(
                        binding.menu.as_ref(),
                        &binding.op.config_name(),
                        &binding.raw
                    ),
                ));
                drop_indices.insert(idx);
            } else {
                kept_indices.push(idx);
            }
        }

        let user_keys: Vec<(Menu, Vec<(KeyModifiers, KeyCode)>)> = kept_indices
            .into_iter()
            .map(|idx| (self.vec[idx].menu, self.vec[idx].keys.clone()))
            .collect();

        let mut idx = 0;
        self.vec.retain(|b| {
            let current = idx;
            idx += 1;
            if drop_indices.contains(&current) {
                return false;
            }
            b.set_by_user
                || !user_keys
                    .iter()
                    .any(|(m, k)| *m == b.menu && prefix_conflict(&b.keys, k))
        });
        // The user's bindings are tried first.
        self.vec.sort_by_key(|b| !b.set_by_user);

        for listed in &mut self.table {
            listed.set_by_user = is_user(listed.menu, &listed.op);
            listed.default = defaults
                .get(&listed.menu)
                .and_then(|ops| ops.get(&listed.op))
                .cloned()
                .unwrap_or_default();
            if !listed.set_by_user {
                listed.keys.retain(|raw| {
                    key_parser::parse_config_keys(raw)
                        .ok()
                        .is_none_or(|(_, parsed)| {
                            !user_keys
                                .iter()
                                .any(|(m, k)| *m == listed.menu && prefix_conflict(&parsed, k))
                        })
                });
            }
        }
        self
    }

    /// Apply `feature_keys`: a feature key steals any conflicting default top-level binding,
    /// while one that conflicts with a user-set top-level binding is dropped, and recorded in
    /// `errors` if the user set it too (`set_by_user`).
    pub(crate) fn apply_feature_keys(
        &mut self,
        feature_keys: &mut BTreeMap<String, FeatureKey>,
        set_by_user: &dyn Fn(&str) -> bool,
        errors: &mut Vec<String>,
    ) {
        let mut stolen: Vec<Vec<(KeyModifiers, KeyCode)>> = Vec::new();
        feature_keys.retain(|feature, &mut key| {
            let seq = key.events();
            let conflicts_with_user = self
                .vec
                .iter()
                .any(|b| b.menu == Menu::Root && b.set_by_user && keys_conflict(&b.keys, &seq));
            if conflicts_with_user {
                if !set_by_user(feature) {
                    return false;
                }
                errors.push(format!("- feature-key = {feature} {key} (bound already)"));
                false
            } else {
                stolen.push(seq);
                true
            }
        });

        if stolen.is_empty() {
            return;
        }

        self.vec.retain(|b| {
            b.menu != Menu::Root
                || b.set_by_user
                || !stolen.iter().any(|k| keys_conflict(&b.keys, k))
        });

        for listed in &mut self.table {
            if listed.menu == Menu::Root && !listed.set_by_user {
                listed.keys.retain(|raw| {
                    key_parser::parse_config_keys(raw)
                        .ok()
                        .is_none_or(|(_, parsed)| !stolen.iter().any(|k| keys_conflict(&parsed, k)))
                });
            }
        }
    }

    /// Every operation each menu can bind, in order of menu.
    pub(crate) fn table(&self) -> &[Listed] {
        &self.table
    }

    #[cfg(test)]
    pub(crate) fn push_test(&mut self, binding: Binding) {
        self.vec.push(binding);
    }

    pub(crate) fn match_bindings<'a>(
        &'a self,
        pending: &'a Menu,
        events: &'a [(KeyModifiers, KeyCode)],
    ) -> impl Iterator<Item = &'a Binding> + 'a {
        self.vec
            .iter()
            .filter(move |binding| &binding.menu == pending)
            .filter(|binding| binding.keys.starts_with(events))
    }

    /// Whether `key` does something at the top level, alone or as the first of
    /// several keys.
    pub(crate) fn binds_at_top_level(&self, key: char) -> bool {
        self.match_bindings(&Menu::Root, &[(KeyModifiers::NONE, KeyCode::Char(key))])
            .next()
            .is_some()
    }

    /// The bindings a menu lists. The help lists the top-level keys, and its
    /// own but for closing it.
    pub(crate) fn list<'a>(&'a self, pending: &Menu) -> impl Iterator<Item = &'a Binding> {
        let pending = *pending;
        self.vec
            .iter()
            .filter(|keybind| !matches!(keybind.op, Op::ToggleArg(_)))
            .filter(move |keybind| match pending {
                Menu::Help => {
                    (keybind.menu == Menu::Help && keybind.op != Op::Quit)
                        || (keybind.menu == Menu::Root && keybind.op != Op::OpenMenu(Menu::Help))
                }
                menu => keybind.menu == menu,
            })
    }

    pub(crate) fn arg_list<'a>(
        &'a self,
        pending: &'a PendingMenu,
    ) -> impl Iterator<Item = &'a Binding> {
        let expected = if pending.menu == Menu::Help {
            Menu::Root
        } else {
            pending.menu
        };

        self.vec
            .iter()
            .filter(|keybind| {
                if let Op::ToggleArg(ref arg) = keybind.op {
                    pending.args.contains_key(arg.as_str())
                } else {
                    false
                }
            })
            .filter(move |keybind| keybind.menu == expected)
    }
}

/// Whether two key sequences in the same menu conflict (are equal or one is a prefix of the
/// other, which would make `handle_key_input` wait ambiguously).
fn keys_conflict(a: &[(KeyModifiers, KeyCode)], b: &[(KeyModifiers, KeyCode)]) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(crate) struct Binding {
    pub menu: Menu,
    pub raw: String,
    pub keys: Vec<(KeyModifiers, KeyCode)>,
    pub op: Op,
    pub set_by_user: bool,
}

impl Binding {
    /// Attempt to parse the key combination passed in. If it fails, `None` is
    /// returned; the caller should report this to the user.
    pub fn parse(menu: Menu, raw_keys: &str, op: Op) -> Option<Self> {
        if let Ok(("", keys)) = key_parser::parse_config_keys(raw_keys) {
            Some(Self {
                menu,
                raw: raw_keys.to_string(),
                keys,
                op,
                set_by_user: false,
            })
        } else {
            None
        }
    }
}

/// Whether one of two different key sequences starts with the other, so that the shorter would
/// run before the longer could be typed. Bindings of the same keys don't conflict so: they are
/// tried in turn.
fn prefix_conflict(a: &[(KeyModifiers, KeyCode)], b: &[(KeyModifiers, KeyCode)]) -> bool {
    a != b && keys_conflict(a, b)
}

/// An error for each key bound to the actions `ops` of the menu `menu`, which are not bindings for
/// `reason`.
fn unknown<'a>(
    menu: &'a str,
    ops: BTreeMap<String, Vec<String>>,
    reason: &'a str,
) -> impl Iterator<Item = String> + 'a {
    ops.into_iter().flat_map(move |(op, binds)| {
        binds
            .into_iter()
            .map(move |keys| format!("- {} ({reason})", bind_line(menu, &op, &keys)))
    })
}

/// A binding as git config writes it, such as `bind = root.show-in-alt-editor alt+enter`.
pub(crate) fn bind_line(menu: &str, action: &str, keys: &str) -> String {
    format!("bind = {}.{} {keys}", dashed(menu), dashed(action))
}

/// A menu or action's name as git config writes it.
fn dashed(name: &str) -> String {
    name.replace('_', "-")
}
