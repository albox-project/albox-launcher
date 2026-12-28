//! The Quick access rule: which apps the row shows, from the four registry
//! settings, the favourites and the launch history.
use crate::navigation::COLUMNS;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Favorites,
    Recent,
    Frequent,
}

impl Source {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Favorites => "favorites",
            Self::Recent => "recent",
            Self::Frequent => "frequent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub show_favorites: bool,
    pub show_recent: bool,
    pub show_frequent: bool,
    /// As stored.
    pub order: String,
}

/// Defaults; `files/albox-ipc/launcher-preference.toml` declares the same values.
pub const DEFAULT_SHOW_FAVORITES: bool = true;
pub const DEFAULT_SHOW_RECENT: bool = true;
pub const DEFAULT_SHOW_FREQUENT: bool = false;
pub const DEFAULT_ORDER_TEXT: &str = "favorites,recent,frequent";
pub const DEFAULT_ORDER: [Source; 3] = [Source::Favorites, Source::Recent, Source::Frequent];
/// Shown when all three flags are false, in the configured order.
pub const ALL_OFF_SHOWS: [Source; 2] = [Source::Favorites, Source::Recent];
/// After the sources, the other catalogue apps fill Quick access.
pub const FILL_UP: bool = true;

impl Default for Config {
    fn default() -> Self {
        Self {
            show_favorites: DEFAULT_SHOW_FAVORITES,
            show_recent: DEFAULT_SHOW_RECENT,
            show_frequent: DEFAULT_SHOW_FREQUENT,
            order: DEFAULT_ORDER_TEXT.into(),
        }
    }
}

/// The three names once each, separated by `,`, spaces around them ignored;
/// anything else is `DEFAULT_ORDER`.
#[must_use]
pub fn parse_order(text: &str) -> [Source; 3] {
    let mut order = Vec::new();
    for part in text.split(',') {
        let source = DEFAULT_ORDER
            .into_iter()
            .find(|source| source.name() == part.trim_matches(' '));
        match source {
            Some(source) if !order.contains(&source) => order.push(source),
            _ => return DEFAULT_ORDER,
        }
    }
    order.try_into().unwrap_or(DEFAULT_ORDER)
}

/// The sources shown, in order.
#[must_use]
pub fn sources(config: &Config) -> Vec<Source> {
    let all_off = !(config.show_favorites || config.show_recent || config.show_frequent);
    parse_order(&config.order)
        .into_iter()
        .filter(|source| {
            if all_off {
                return ALL_OFF_SHOWS.contains(source);
            }
            match source {
                Source::Favorites => config.show_favorites,
                Source::Recent => config.show_recent,
                Source::Frequent => config.show_frequent,
            }
        })
        .collect()
}

/// Catalogue indices for Quick access, at most `COLUMNS`, no app twice; `fill`
/// appends the rest of the catalogue.
#[must_use]
pub fn quick_order_with(
    ids: &[&str],
    favorites: &HashSet<String>,
    recent: &[String],
    frequent: &[(String, u32)],
    config: &Config,
    fill: bool,
) -> Vec<usize> {
    let index = |id: &str| ids.iter().position(|&seen| seen == id);
    let mut wanted = Vec::new();
    for source in sources(config) {
        match source {
            Source::Favorites => {
                wanted.extend((0..ids.len()).filter(|&i| favorites.contains(ids[i])));
            }
            Source::Recent => wanted.extend(recent.iter().filter_map(|id| index(id))),
            Source::Frequent => {
                // Stable: the stored order breaks ties.
                let mut by_count: Vec<_> = frequent.iter().collect();
                by_count.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
                wanted.extend(by_count.iter().filter_map(|(id, _)| index(id)));
            }
        }
    }
    if fill {
        wanted.extend(0..ids.len());
    }
    let mut order = Vec::new();
    for i in wanted {
        if order.len() < COLUMNS && !order.contains(&i) {
            order.push(i);
        }
    }
    order
}

/// Quick access as the launcher shows it.
#[must_use]
pub fn quick_order(
    ids: &[&str],
    favorites: &HashSet<String>,
    recent: &[String],
    frequent: &[(String, u32)],
    config: &Config,
) -> Vec<usize> {
    quick_order_with(ids, favorites, recent, frequent, config, FILL_UP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Source::{Favorites as F, Frequent as Q, Recent as R};

    /// show favorites, recent, frequent.
    type Flags = (bool, bool, bool);

    fn config(flags: Flags, order: &str) -> Config {
        Config {
            show_favorites: flags.0,
            show_recent: flags.1,
            show_frequent: flags.2,
            order: order.into(),
        }
    }

    #[test]
    fn sources_follow_flags_and_order() {
        let (t, f) = (true, false);
        let std = "favorites,recent,frequent";
        let cases: [(Flags, &str, &[Source]); 13] = [
            ((t, t, f), std, &[F, R]),
            ((t, t, t), "frequent,favorites,recent", &[Q, F, R]),
            ((f, f, t), std, &[Q]),
            ((f, f, f), std, &[F, R]),
            ((f, f, f), "recent,frequent,favorites", &[R, F]),
            ((f, f, f), "garbage", &[F, R]),
            ((f, t, f), "x,y,z", &[R]),
            ((f, t, t), "favorites,recent", &[R, Q]),
            ((t, f, t), "favorites,favorites,recent", &[F, Q]),
            ((t, t, t), " recent, frequent ,favorites", &[R, Q, F]),
            ((t, t, t), "Recent,Frequent,Favorites", &[F, R, Q]),
            ((t, t, t), "", &[F, R, Q]),
            ((t, t, t), "recent,frequent,favorites,recent", &[F, R, Q]),
        ];
        for (flags, order, want) in cases {
            assert_eq!(sources(&config(flags, order)), want, "{flags:?} {order:?}");
        }
    }

    #[test]
    fn quick_order_merges_sources() {
        let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let favorites: HashSet<String> = ["c", "g"].map(String::from).into();
        let recent = ["e", "gone", "c", "a"].map(String::from);
        let frequent = [("e".into(), 3), ("b".into(), 5)];
        let all = config((true, true, true), DEFAULT_ORDER_TEXT);
        let order = |fill| quick_order_with(&ids, &favorites, &recent, &frequent, &all, fill);
        assert_eq!(order(true), [2, 6, 4, 0, 1, 3]);
        assert_eq!(order(false), [2, 6, 4, 0, 1]);
        let new_box = quick_order(&ids, &HashSet::new(), &[], &[], &Config::default());
        assert_eq!(new_box, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn declaration_defaults_match() {
        let text = include_str!("../files/albox-ipc/launcher-preference.toml");
        let table = |name: &str| {
            let head = format!("[\"{name}\"]\n");
            let rest = text.split_once(&head).expect(name).1;
            rest.split("\n[")
                .next()
                .unwrap()
                .lines()
                .collect::<Vec<_>>()
        };
        let launcher = "[\"com.albox.app.launcher\"]";
        let quoted = format!("\"{DEFAULT_ORDER_TEXT}\"");
        for (name, default, write) in [
            (
                "quick_access.show_favorites",
                DEFAULT_SHOW_FAVORITES.to_string(),
                "[]",
            ),
            (
                "quick_access.show_recent",
                DEFAULT_SHOW_RECENT.to_string(),
                "[]",
            ),
            (
                "quick_access.show_frequent",
                DEFAULT_SHOW_FREQUENT.to_string(),
                "[]",
            ),
            ("quick_access.order", quoted, "[]"),
            ("apps.favorites", "\"\"".into(), launcher),
            ("apps.recent", "\"\"".into(), launcher),
            ("apps.frequent", "\"\"".into(), launcher),
        ] {
            let lines = table(name);
            for line in [
                format!("default = {default}"),
                format!("write = {write}"),
                format!("read_access = {launcher}"),
                "read = \"private\"".into(),
                "persistence = \"persistent\"".into(),
            ] {
                assert!(lines.contains(&line.as_str()), "{name}: {line}");
            }
        }
        assert!(!table("quick_access.order")
            .iter()
            .any(|line| line.starts_with("allowed")));
    }

    #[test]
    fn frequent_is_ordered_by_count() {
        let only = config((false, false, true), DEFAULT_ORDER_TEXT);
        let frequent = [("a".into(), 1), ("c".into(), 4), ("b".into(), 4)];
        let got = quick_order_with(
            &["a", "b", "c"],
            &HashSet::new(),
            &[],
            &frequent,
            &only,
            false,
        );
        assert_eq!(got, [2, 1, 0]);
    }
}
