//! Every action a key can trigger, its default key, and each person's changes.

use std::collections::{BTreeMap, HashMap};

/// Action name to keys, as stored in settings. Only changed actions are listed.
pub type KeyOverrides = BTreeMap<String, Vec<String>>;

pub const INDEX: u8 = 1;
pub const PAGER: u8 = 2;
pub const SUBS: u8 = 4;

macro_rules! actions {
    ($($variant:ident, $name:literal, $label:literal, $contexts:expr, [$($key:literal),*];)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $($variant),* }

        impl Action {
            pub const ALL: &'static [Action] = &[$(Action::$variant),*];
            /// Stable name used in settings files.
            pub fn name(self) -> &'static str { match self { $(Action::$variant => $name),* } }
            pub fn label(self) -> &'static str { match self { $(Action::$variant => $label),* } }
            pub fn contexts(self) -> u8 { match self { $(Action::$variant => $contexts),* } }
            pub fn default_keys(self) -> &'static [&'static str] {
                match self { $(Action::$variant => &[$($key),*]),* }
            }
        }
    };
}

actions! {
    Next, "next", "Next", INDEX|PAGER|SUBS, ["j"];
    Prev, "prev", "Previous", INDEX|PAGER|SUBS, ["k"];
    Down, "down", "Down one line", INDEX|PAGER|SUBS, ["down"];
    Up, "up", "Up one line", INDEX|PAGER|SUBS, ["up"];
    First, "first", "First", INDEX|PAGER|SUBS, ["=", "home"];
    Last, "last", "Last", INDEX|PAGER|SUBS, ["*", "end"];
    PageDown, "page-down", "Page down", INDEX|PAGER|SUBS, ["space", "pagedown", "ctrl-d"];
    PageUp, "page-up", "Page up", INDEX|PAGER|SUBS, ["-", "pageup", "ctrl-u"];
    Open, "open", "Open", INDEX|SUBS, ["enter"];
    Back, "back", "Back or quit", INDEX|PAGER|SUBS, ["q"];
    Clear, "clear", "Clear tags, search and filters", INDEX, ["esc"];
    Tag, "tag", "Tag", INDEX, ["t"];
    TagAll, "tag-all", "Tag all shown", INDEX, ["T"];
    Delete, "delete", "Delete (to trash)", INDEX|PAGER, ["d"];
    Undo, "undo", "Undo", INDEX|PAGER|SUBS, ["u"];
    Archive, "archive", "Archive", INDEX|PAGER, ["a"];
    ToggleRead, "toggle-read", "Read or unread", INDEX|PAGER, ["N"];
    Flag, "flag", "Flag", INDEX|PAGER, ["F"];
    Reply, "reply", "Reply", INDEX|PAGER, ["r"];
    GroupReply, "group-reply", "Reply to all", INDEX|PAGER, ["g"];
    Forward, "forward", "Forward", INDEX|PAGER, ["f"];
    Compose, "compose", "New message", INDEX|PAGER|SUBS, ["m"];
    Search, "search", "Search", INDEX, ["/"];
    Folder, "folder", "Change folder", INDEX|PAGER|SUBS, ["c"];
    Time, "time", "Time filter", INDEX, ["w"];
    Category, "category", "Category filter", INDEX, ["C"];
    Sort, "sort", "Newest or oldest first", INDEX, ["o"];
    Attachments, "attachments", "Attachments", INDEX|PAGER, ["v"];
    Links, "links", "Links in the email", PAGER, ["ctrl-b"];
    OpenInGmail, "open-in-gmail", "Open in Gmail", INDEX|PAGER, ["O"];
    Subscriptions, "subscriptions", "Subscriptions", INDEX|PAGER, ["S"];
    Unsubscribe, "unsubscribe", "Unsubscribe", INDEX|PAGER|SUBS, ["U"];
    UnsubscribeDelete, "unsubscribe-delete", "Unsubscribe and delete all", SUBS, ["D"];
    Outbox, "outbox", "Outbox", INDEX|PAGER|SUBS, ["E"];
    Sidebar, "sidebar", "Show or hide sidebar", INDEX|PAGER|SUBS, ["b"];
    Sync, "sync", "Sync now", INDEX|PAGER|SUBS, ["$"];
    Settings, "settings", "Settings", INDEX|PAGER|SUBS, [","];
    Help, "help", "All keys", INDEX|PAGER|SUBS, ["?"];
}

impl Action {
    pub fn from_name(name: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.name() == name)
    }
}

#[derive(Clone, Debug)]
pub struct KeyMap {
    keys: HashMap<Action, Vec<String>>,
}

impl KeyMap {
    pub fn new(overrides: &KeyOverrides) -> Self {
        let keys = Action::ALL
            .iter()
            .map(|a| {
                let keys = match overrides.get(a.name()) {
                    Some(keys) => keys.clone(),
                    None => a.default_keys().iter().map(|k| k.to_string()).collect(),
                };
                (*a, keys)
            })
            .collect();
        Self { keys }
    }

    pub fn keys(&self, action: Action) -> &[String] {
        &self.keys[&action]
    }

    /// The first key for an action, for hints on screen.
    pub fn hint(&self, action: Action) -> &str {
        self.keys(action).first().map_or("unset", |k| k.as_str())
    }

    pub fn action(&self, context: u8, key: &str) -> Option<Action> {
        Action::ALL
            .iter()
            .copied()
            .find(|a| a.contexts() & context != 0 && self.keys(*a).iter().any(|k| k == key))
    }
}

/// Changes one action's keys. Refuses unknown keys and keys already used on the same screen.
pub fn rebind(overrides: &mut KeyOverrides, action: Action, keys: &[String]) -> Result<(), String> {
    let keys: Vec<String> = keys
        .iter()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect();
    if keys.is_empty() {
        return Err(format!("{} needs at least one key", action.label()));
    }
    if let Some(bad) = keys.iter().find(|k| !valid_key(k)) {
        return Err(format!("\"{bad}\" is not a key name"));
    }
    let map = KeyMap::new(overrides);
    for key in &keys {
        for other in Action::ALL.iter().filter(|o| **o != action) {
            if other.contexts() & action.contexts() != 0 && map.keys(*other).contains(key) {
                return Err(format!("{key} is already used for \"{}\"", other.label()));
            }
        }
    }
    if keys
        .iter()
        .map(String::as_str)
        .eq(action.default_keys().iter().copied())
    {
        overrides.remove(action.name());
    } else {
        overrides.insert(action.name().into(), keys);
    }
    Ok(())
}

/// Checks a whole set of keys at once, for a form where several change together.
/// Drops entries that equal the defaults and returns the problems found.
pub fn check(overrides: &mut KeyOverrides) -> Vec<String> {
    overrides.retain(|name, keys| {
        Action::from_name(name).is_some_and(|a| {
            !keys
                .iter()
                .map(String::as_str)
                .eq(a.default_keys().iter().copied())
        })
    });
    let map = KeyMap::new(overrides);
    let mut errors = vec![];
    for (i, a) in Action::ALL.iter().enumerate() {
        for key in map.keys(*a) {
            if !valid_key(key) {
                errors.push(format!(
                    "\"{key}\" is not a key name (for \"{}\")",
                    a.label()
                ));
            }
            for b in &Action::ALL[i + 1..] {
                if a.contexts() & b.contexts() != 0 && map.keys(*b).contains(key) {
                    errors.push(format!(
                        "{key} is used for both \"{}\" and \"{}\"",
                        a.label(),
                        b.label()
                    ));
                }
            }
        }
    }
    errors
}

fn valid_key(key: &str) -> bool {
    const NAMED: &[&str] = &[
        "enter",
        "esc",
        "tab",
        "space",
        "backspace",
        "delete",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "pageup",
        "pagedown",
    ];
    // Ctrl-C always quits, so it cannot be assigned.
    if let Some(rest) = key.strip_prefix("ctrl-") {
        return rest.len() == 1 && rest != "c" && rest.bytes().all(|b| b.is_ascii_lowercase());
    }
    let one_char =
        key.chars().count() == 1 && !key.chars().any(|c| c.is_whitespace() || c.is_control());
    one_char || NAMED.contains(&key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_clashes() {
        for a in Action::ALL {
            for key in a.default_keys() {
                assert!(valid_key(key), "{key}");
                for b in Action::ALL
                    .iter()
                    .filter(|b| *b != a && b.contexts() & a.contexts() != 0)
                {
                    assert!(!b.default_keys().contains(key), "{key}: {a:?} and {b:?}");
                }
            }
        }
    }

    #[test]
    fn rebinding() {
        let mut o = KeyOverrides::new();
        assert!(rebind(&mut o, Action::Delete, &["j".into()]).is_err());
        assert!(rebind(&mut o, Action::Delete, &["ctrl-c".into()]).is_err());
        assert!(rebind(&mut o, Action::Delete, &[" ".into()]).is_err());
        rebind(&mut o, Action::Delete, &["x".into(), "delete".into()]).unwrap();
        let map = KeyMap::new(&o);
        assert_eq!(map.action(INDEX, "x"), Some(Action::Delete));
        assert_eq!(map.action(INDEX, "d"), None);
        assert_eq!(map.action(SUBS, "x"), None);
        rebind(&mut o, Action::Delete, &["d".into()]).unwrap();
        assert!(o.is_empty());
    }
}
