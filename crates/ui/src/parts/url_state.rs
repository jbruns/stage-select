//! A list's view state in the URL's query string, so a link or a reload keeps it: its filter (`q`), its sort
//! (`sort`, `-` first when descending), its open row (`row`), its page's tab (`tab`) and its checked rows (`sel`, with
//! `all=1` when every row matching the filter is checked and `sel` lists those left out). Other query parameters, such
//! as a plan's id, are kept as they are. A second list on a page takes a scope, such as `changes`, and keeps its state
//! under its own keys (`changes-q`, `changes-row`, …), leaving the page's `tab` to the page.

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_location, use_navigate, use_query_map};

use super::list_model::Selection;

/// A sort by one column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

/// A list's view state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListQuery {
    pub filter: String,
    pub sort: Option<Sort>,
    pub selected: Option<String>,
    pub tab: Option<String>,
    pub checked: Selection,
}

const FILTER: &str = "q";
const SORT: &str = "sort";
const ROW: &str = "row";
const TAB: &str = "tab";
const ALL: &str = "all";
const SEL: &str = "sel";
const KEYS: [&str; 6] = [FILTER, SORT, ROW, TAB, ALL, SEL];

/// Row keys as one value: comma-separated, with `\` escaping a comma or backslash within a key.
fn join_keys<'a>(keys: impl IntoIterator<Item = &'a String>) -> String {
    let escaped: Vec<String> = keys
        .into_iter()
        .map(|k| k.replace('\\', "\\\\").replace(',', "\\,"))
        .collect();
    escaped.join(",")
}

fn split_keys(value: &str) -> impl Iterator<Item = String> {
    let mut keys = Vec::new();
    let mut key = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => key.extend(chars.next()),
            ',' => keys.push(std::mem::take(&mut key)),
            c => key.push(c),
        }
    }
    keys.push(key);
    keys.into_iter().filter(|k| !k.is_empty())
}

/// The state key `key` stands for in a list scoped by `scope`, if it is one of that list's.
fn own_key<'a>(scope: Option<&str>, key: &'a str) -> Option<&'a str> {
    let base = match scope {
        None => key,
        Some(scope) => key.strip_prefix(scope)?.strip_prefix('-')?,
    };
    (KEYS.contains(&base) && (scope.is_none() || base != TAB)).then_some(base)
}

fn scoped_key(scope: Option<&str>, base: &str) -> String {
    match scope {
        None => base.to_string(),
        Some(scope) => format!("{scope}-{base}"),
    }
}

/// The key `base` stands for in a list scoped by `scope`, such as `changes-kind`, kept once for the life of the page:
/// for state a page keeps beside a scoped list's own, which `use_query_edit` sets by `&'static str`.
pub fn scoped(scope: Option<&str>, base: &'static str) -> &'static str {
    match scope {
        None => base,
        Some(_) => intern(scoped_key(scope, base)),
    }
}

/// `s`, kept once for the life of the page: for an ID or key made at run time where a `&'static str` is asked for.
pub fn intern(s: String) -> &'static str {
    thread_local! {
        static INTERNED: std::cell::RefCell<std::collections::HashSet<&'static str>> = Default::default();
    }
    INTERNED.with_borrow_mut(|interned| match interned.get(s.as_str()) {
        Some(kept) => kept,
        None => {
            let kept: &'static str = Box::leak(s.into_boxed_str());
            interned.insert(kept);
            kept
        }
    })
}

impl ListQuery {
    /// The state a query string's pairs hold; an empty value counts as none.
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self::from_pairs_in(None, pairs)
    }

    /// The state of the list scoped by `scope` among a query string's pairs, as `from_pairs` reads it.
    pub fn from_pairs_in<'a>(
        scope: Option<&str>,
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let mut q = ListQuery::default();
        for (key, value) in pairs {
            let Some(key) = own_key(scope, key) else {
                continue;
            };
            let some = (!value.is_empty()).then(|| value.to_string());
            match key {
                FILTER => q.filter = value.to_string(),
                SORT => {
                    q.sort = some.map(|v| match v.strip_prefix('-') {
                        Some(column) => Sort {
                            column: column.to_string(),
                            descending: true,
                        },
                        None => Sort {
                            column: v,
                            descending: false,
                        },
                    })
                }
                ROW => q.selected = some,
                TAB => q.tab = some,
                ALL => q.checked.matching = value == "1",
                SEL => q.checked.keys = split_keys(value).collect(),
                _ => {}
            }
        }
        q
    }

    /// The pairs that hold this state, leaving out what is at its default.
    pub fn to_pairs(&self) -> Vec<(&'static str, String)> {
        let sort = self
            .sort
            .as_ref()
            .map(|s| format!("{}{}", if s.descending { "-" } else { "" }, s.column));
        [
            (FILTER, Some(self.filter.clone()).filter(|f| !f.is_empty())),
            (SORT, sort),
            (ROW, self.selected.clone()),
            (TAB, self.tab.clone()),
            (ALL, self.checked.matching.then(|| "1".to_string())),
            (
                SEL,
                (!self.checked.keys.is_empty()).then(|| join_keys(&self.checked.keys)),
            ),
        ]
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| (k, v)))
        .collect()
    }

    /// `others` without this state's keys, followed by this state.
    pub fn merged<'a>(
        &self,
        others: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<(String, String)> {
        self.merged_in(None, others)
    }

    /// As `merged`, for the list scoped by `scope`.
    pub fn merged_in<'a>(
        &self,
        scope: Option<&str>,
        others: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<(String, String)> {
        let own = self
            .to_pairs()
            .into_iter()
            .filter(|(k, _)| scope.is_none() || *k != TAB)
            .map(|(k, v)| (scoped_key(scope, k), v));
        others
            .into_iter()
            .filter(|(k, _)| own_key(scope, k).is_none())
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .chain(own)
            .collect()
    }

    /// Sorted by `column`: ascending first, then descending, then ascending again.
    pub fn sorted_by(mut self, column: &str) -> Self {
        let descending = self
            .sort
            .as_ref()
            .is_some_and(|s| s.column == column && !s.descending);
        self.sort = Some(Sort {
            column: column.to_string(),
            descending,
        });
        self
    }
}

/// Percent-encodes a query string component, keeping only RFC 3986's unreserved characters.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `?k=v&…`, or nothing for no pairs.
pub fn query_string(pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let joined: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect();
    format!("?{}", joined.join("&"))
}

/// The current list state from the URL, and a way to change it. Changing it replaces the history entry rather than
/// adding one, and doesn't scroll.
pub fn use_list_query() -> (Memo<ListQuery>, Callback<ListQuery>) {
    use_list_query_in(None)
}

/// As `use_list_query`, for the list scoped by `scope`.
pub fn use_list_query_in(scope: Option<String>) -> (Memo<ListQuery>, Callback<ListQuery>) {
    let query = use_query_map();
    let scope = StoredValue::new(scope);
    let state = Memo::new(move |_| {
        query.with(|q| {
            ListQuery::from_pairs_in(
                scope.get_value().as_deref(),
                q.latest_values().map(|(k, v)| (k.as_ref(), v)),
            )
        })
    });
    let location = use_location();
    let target = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    Effect::new(move || {
        if let Some(path) = target.get() {
            navigate(
                &path,
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..Default::default()
                },
            );
        }
    });
    let set = Callback::new(move |next: ListQuery| {
        let pairs = query.with_untracked(|q| {
            next.merged_in(
                scope.get_value().as_deref(),
                q.latest_values().map(|(k, v)| (k.as_ref(), v)),
            )
        });
        let path = location.pathname.get_untracked();
        target.set(Some(format!("{path}{}", query_string(&pairs))));
    });
    (state, set)
}

/// Sets or removes the query string's `key`s, as `edit` gives them, keeping the rest: for a page's own state in the URL,
/// such as a plan review's kind. Like `use_list_query`, it replaces the history entry and doesn't scroll.
pub fn use_query_edit() -> Callback<Vec<(&'static str, Option<String>)>> {
    let query = use_query_map();
    let location = use_location();
    let target = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    Effect::new(move || {
        if let Some(path) = target.get() {
            navigate(
                &path,
                NavigateOptions {
                    replace: true,
                    scroll: false,
                    ..Default::default()
                },
            );
        }
    });
    Callback::new(move |edit: Vec<(&'static str, Option<String>)>| {
        let pairs = query
            .with_untracked(|q| edited(q.latest_values().map(|(k, v)| (k.as_ref(), v)), &edit));
        let path = location.pathname.get_untracked();
        target.set(Some(format!("{path}{}", query_string(&pairs))));
    })
}

/// The query edit that opens the row `key` under the URL key `name`, or closes the open row with `None`: once the open
/// row changes from `open`, the URL keys in `belongs` went with the row open before, and are dropped.
pub fn open_edit(
    name: &'static str,
    open: Option<&str>,
    key: Option<String>,
    belongs: &[&'static str],
) -> Vec<(&'static str, Option<String>)> {
    let other = open != key.as_deref();
    std::iter::once((name, key))
        .chain(
            belongs
                .iter()
                .filter(|_| other)
                .map(|&k| (k, None::<String>)),
        )
        .collect()
}

/// `pairs` with each key of `edit` set to its value, or removed for none.
pub fn edited<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    edit: &[(&str, Option<String>)],
) -> Vec<(String, String)> {
    pairs
        .into_iter()
        .filter(|(k, _)| !edit.iter().any(|(e, _)| e == k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .chain(
            edit.iter()
                .filter_map(|(k, v)| Some((k.to_string(), v.clone()?))),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_edit_sets_and_removes_its_keys_and_keeps_the_rest() {
        let pairs = [("tab", "repair"), ("kind", "rename"), ("q", "x")];
        assert_eq!(
            super::edited(pairs, &[("kind", None), ("plan", Some("3".into()))]),
            [
                ("tab".to_string(), "repair".to_string()),
                ("q".into(), "x".into()),
                ("plan".into(), "3".into())
            ]
        );
    }

    use super::*;

    #[test]
    fn a_list_query_survives_a_round_trip() {
        let q = ListQuery {
            filter: "Zelda & Link".to_string(),
            sort: Some(Sort {
                column: "name".to_string(),
                descending: true,
            }),
            selected: Some("12".to_string()),
            tab: Some("games".to_string()),
            ..Default::default()
        };
        let pairs = q.to_pairs();
        assert_eq!(
            ListQuery::from_pairs(pairs.iter().map(|(k, v)| (*k, v.as_str()))),
            q
        );
        assert_eq!(pairs[1], ("sort", "-name".to_string()));
    }

    #[test]
    fn defaults_stay_out_of_the_url() {
        assert!(ListQuery::default().to_pairs().is_empty());
        assert_eq!(
            ListQuery::from_pairs([("q", ""), ("sort", ""), ("row", ""), ("tab", "")]),
            ListQuery::default()
        );
        assert_eq!(query_string(&[]), "");
    }

    #[test]
    fn other_parameters_are_kept_and_its_own_replaced() {
        let q = ListQuery {
            filter: "mario".to_string(),
            ..Default::default()
        };
        assert_eq!(
            q.merged([("plan", "7"), ("q", "old"), ("row", "3")]),
            vec![
                ("plan".to_string(), "7".to_string()),
                ("q".to_string(), "mario".to_string()),
            ]
        );
    }

    #[test]
    fn a_scoped_list_keeps_its_state_under_its_own_keys() {
        let q = ListQuery {
            filter: "mario".to_string(),
            selected: Some("7".to_string()),
            ..Default::default()
        };
        let page = [("q", "zelda"), ("tab", "changes"), ("changes-row", "3")];
        assert_eq!(
            q.merged_in(Some("changes"), page),
            vec![
                ("q".to_string(), "zelda".to_string()),
                ("tab".to_string(), "changes".to_string()),
                ("changes-q".to_string(), "mario".to_string()),
                ("changes-row".to_string(), "7".to_string()),
            ]
        );
        let read = ListQuery::from_pairs_in(
            Some("changes"),
            [
                ("q", "zelda"),
                ("tab", "x"),
                ("changes-q", "mario"),
                ("changes-row", "7"),
            ],
        );
        assert_eq!(read, q);
    }

    #[test]
    fn a_scoped_key_made_at_run_time_is_kept_once() {
        assert_eq!(scoped(None, "kind"), "kind");
        let kind = scoped(Some("kept-7"), "kind");
        assert_eq!(kind, "kept-7-kind");
        assert!(std::ptr::eq(kind, scoped(Some("kept-7"), "kind")));
    }

    #[test]
    fn sorting_a_column_again_reverses_it() {
        let q = ListQuery::default().sorted_by("name");
        assert_eq!(q.sort.as_ref().map(|s| s.descending), Some(false));
        let q = q.sorted_by("name");
        assert_eq!(q.sort.as_ref().map(|s| s.descending), Some(true));
        let q = q.sorted_by("name");
        assert_eq!(q.sort.as_ref().map(|s| s.descending), Some(false));
        let q = q.sorted_by("size");
        assert_eq!(
            q.sort,
            Some(Sort {
                column: "size".to_string(),
                descending: false
            })
        );
    }

    #[test]
    fn query_strings_are_percent_encoded() {
        let pairs = vec![("q".to_string(), "Pokémon: Red & Blue/1".to_string())];
        assert_eq!(
            query_string(&pairs),
            "?q=Pok%C3%A9mon%3A%20Red%20%26%20Blue%2F1"
        );
    }

    #[test]
    fn checked_rows_survive_a_round_trip_whatever_their_keys() {
        let mut q = ListQuery::default();
        q.checked
            .set(["plain", "a,b", "back\\slash", "trailing\\"], true);
        let pairs = q.to_pairs();
        assert_eq!(
            ListQuery::from_pairs(pairs.iter().map(|(k, v)| (*k, v.as_str()))),
            q
        );
        let mut q = ListQuery::default();
        q.checked.select_matching();
        q.checked.toggle("left out");
        assert_eq!(
            q.to_pairs(),
            vec![("all", "1".to_string()), ("sel", "left out".to_string())]
        );
        assert_eq!(
            ListQuery::from_pairs(q.to_pairs().iter().map(|(k, v)| (*k, v.as_str()))),
            q
        );
    }
}
