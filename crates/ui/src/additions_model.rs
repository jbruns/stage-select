//! The Additions lens of the Ingest page as a managed list: what retiring and restoring the checked additions does to
//! each, as a review of a direct action, what downloading needs, and the counts by state that filter the list.

use stage_select_api::additions::{Addition, AdditionState};

use crate::parts::icon::Glyph;
use crate::parts::plan_model::Does;
use crate::parts::review_model::DirectReview;
use crate::parts::status::Status;

/// The `state` URL value: the one state the list shows.
pub const STATE: &str = "state";

/// Why addition `a` can't be retired, or none when it can: only one in use can.
pub fn why_not_retired(a: &Addition) -> Option<String> {
    match a.state {
        AdditionState::Active => None,
        AdditionState::Pending => Some("it is still being published".into()),
        AdditionState::Retiring => Some("it is being retired already".into()),
        AdditionState::Retired => Some("it is retired already".into()),
        AdditionState::Restoring => {
            Some("it is being restored; retire it once that finishes".into())
        }
        AdditionState::Failed => {
            Some("it was never published, so there is nothing to retire".into())
        }
    }
}

/// Why addition `a` can't be restored, or none when it can: only a retired one can.
pub fn why_not_restored(a: &Addition) -> Option<String> {
    match a.state {
        AdditionState::Retired => None,
        AdditionState::Active | AdditionState::Pending => Some("it is in use, not retired".into()),
        AdditionState::Retiring => {
            Some("it is still being retired; restore it once that finishes".into())
        }
        AdditionState::Restoring => Some("it is being restored already".into()),
        AdditionState::Failed => {
            Some("it was never published, so there is nothing to restore".into())
        }
    }
}

/// Retiring or restoring additions: what the bar's action and its review are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Retire,
    Restore,
}

impl Change {
    pub fn does(self) -> Does {
        match self {
            Change::Retire => Does::new("Retires", "addition", "additions"),
            Change::Restore => Does::new("Restores", "addition", "additions"),
        }
    }

    /// The verb Approve is labelled with.
    pub fn act(self) -> &'static str {
        match self {
            Change::Retire => "retire",
            Change::Restore => "restore",
        }
    }

    /// The verb of a row's action, followed by what it acts on.
    pub fn verb(self) -> &'static str {
        match self {
            Change::Retire => "Retire",
            Change::Restore => "Restore",
        }
    }

    pub fn glyph(self) -> Glyph {
        match self {
            Change::Retire => Glyph::Archive,
            Change::Restore => Glyph::Undo2,
        }
    }

    /// The bar's label, which opens the review.
    pub fn label(self) -> &'static str {
        match self {
            Change::Retire => "Retire…",
            Change::Restore => "Restore…",
        }
    }

    /// The review's heading.
    pub fn heading(self) -> &'static str {
        match self {
            Change::Retire => "Retire additions",
            Change::Restore => "Restore additions",
        }
    }

    /// What it does that you should know before approving, beside Approve.
    pub fn note(self) -> &'static str {
        match self {
            Change::Retire => {
                "Builds stop reading a retired addition, and its file moves into the additions set's kept files, \
                 from where you can restore it."
            }
            Change::Restore => {
                "Its file moves back from the additions set's kept files, and builds that opt in read it again."
            }
        }
    }

    /// Why it can't be taken on `a`, if it can't.
    pub fn refusal(self, a: &Addition) -> Option<String> {
        match self {
            Change::Retire => why_not_retired(a),
            Change::Restore => why_not_restored(a),
        }
    }

    /// The bar's refusal: when none of the checked `rows` can take it, why.
    pub fn refused(self, rows: &[Addition]) -> Option<String> {
        if rows.iter().any(|a| self.refusal(a).is_none()) {
            return None;
        }
        Some(match self {
            Change::Retire => "None of these is in use".into(),
            Change::Restore => "None of these is retired".into(),
        })
    }

    /// The review of it over the checked `rows`, in their order, each refused with why where it can't be taken.
    pub fn review(self, rows: &[Addition]) -> DirectReview {
        DirectReview::new(
            self.does(),
            self.act(),
            rows.iter().map(|a| (a.id.to_string(), self.refusal(a))),
        )
    }

    /// The Service's path that takes it on addition `id`, under `/api/v1`.
    pub fn path(self, id: i64) -> String {
        match self {
            Change::Retire => format!("/additions/{id}/retirement"),
            Change::Restore => format!("/additions/{id}/restoration"),
        }
    }
}

/// Where addition `id`'s own file downloads from, under `/api/v1`.
pub fn file_path(id: i64) -> String {
    format!("/additions/{id}/file")
}

/// Why addition `a`'s file can't be downloaded now, if it can't: only an addition in use or retired has a file in
/// place.
pub fn why_no_download(a: &Addition) -> Option<String> {
    match a.state {
        AdditionState::Active | AdditionState::Retired => None,
        AdditionState::Pending => Some("its file is still being published".into()),
        AdditionState::Retiring | AdditionState::Restoring => {
            Some("its file is being moved; download it once that finishes".into())
        }
        AdditionState::Failed => Some("it was never published, so it has no file".into()),
    }
}

/// The bar's refusal of downloading the checked `rows`: the browser saves one file per click, so one at a time.
pub fn download_refused(rows: &[Addition]) -> Option<String> {
    match rows {
        [one] => why_no_download(one).map(|why| format!("Can't download {}: {why}", one.name)),
        _ => Some("Check one addition to download its file".into()),
    }
}

/// How many of `additions` are in each state, in the legend's order; states none is in are left out.
pub fn state_counts(additions: &[Addition]) -> Vec<(AdditionState, usize)> {
    AdditionState::ALL
        .iter()
        .filter_map(|&s| {
            let n = additions.iter().filter(|a| a.state == s).count();
            (n > 0).then_some((s, n))
        })
        .collect()
}

/// The lens's head: how many additions are listed, and their size in all as far as it is known.
pub fn head(additions: &[Addition]) -> String {
    let count = match additions.len() {
        0 => return "No additions".into(),
        1 => "1 addition".to_string(),
        n => format!("{n} additions"),
    };
    let sizes: Vec<Option<u64>> = additions
        .iter()
        .map(|a| a.rom.as_ref().map(|r| r.size))
        .collect();
    let total: u64 = sizes.iter().flatten().sum();
    match (total, sizes.iter().all(Option::is_some)) {
        (0, _) => count,
        (total, true) => format!("{count}, {} in all", crate::ingest_model::size(total)),
        (total, false) => format!(
            "{count}, at least {} in all",
            crate::ingest_model::size(total)
        ),
    }
}

/// Whether the list shows an addition in `state` with `only` chosen.
pub fn shown(only: Option<AdditionState>, state: AdditionState) -> bool {
    only.is_none_or(|only| only == state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::status::{DirectKind, ItemOutcome};

    fn addition(id: i64, state: AdditionState) -> Addition {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "system": "No-Intro/Atari - 2600",
            "name": format!("Hack {id}"),
            "file_name": format!("Hack {id}.zip"),
            "source": "ingest",
            "origin": format!("hack {id}.a26"),
            "state": state,
            "approved_by": "Operator",
            "created_at": "2026-11-30T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn retiring_checked_additions_goes_ahead_on_those_in_use_and_refuses_the_rest_saying_why() {
        let rows = [
            addition(1, AdditionState::Active),
            addition(2, AdditionState::Retired),
            addition(3, AdditionState::Active),
            addition(4, AdditionState::Pending),
        ];
        let mut review = Change::Retire.review(&rows);
        assert_eq!(review.going(), ["1", "3"]);
        let refused: Vec<_> = (review.items.iter())
            .map(|i| (i.kind(), i.refused.as_deref()))
            .collect();
        assert_eq!(
            refused,
            [
                (DirectKind::Goes, None),
                (DirectKind::Refused, Some("it is retired already")),
                (DirectKind::Goes, None),
                (DirectKind::Refused, Some("it is still being published")),
            ]
        );
        assert_eq!(
            review.summary(),
            "Retires 2 additions. 2 are refused and stay as they are."
        );
        assert_eq!(review.approve_label(), "Approve and retire 2 additions");

        review.approve();
        review.record("1", Ok(()));
        review.record("3", Err("addition 3 is being restored".into()));
        review.stopped();
        let outcomes: Vec<_> = review.items.iter().map(|i| i.outcome).collect();
        assert_eq!(
            outcomes,
            [
                Some(ItemOutcome::Done),
                Some(ItemOutcome::NotDone),
                Some(ItemOutcome::Failed),
                Some(ItemOutcome::NotDone),
            ],
            "every row ends with an outcome, a refused one not done"
        );
        assert_eq!(
            review.summary(),
            "1 of 4 additions done. 1 failed. 2 were refused and stay as they are."
        );
    }

    #[test]
    fn restoring_checked_additions_goes_ahead_only_on_retired_ones() {
        let rows = [
            addition(1, AdditionState::Active),
            addition(2, AdditionState::Retired),
            addition(3, AdditionState::Retiring),
        ];
        let review = Change::Restore.review(&rows);
        assert_eq!(review.going(), ["2"]);
        assert_eq!(
            review.summary(),
            "Restores 1 addition. 2 are refused and stay as they are."
        );
        assert_eq!(
            review.items[0].refused.as_deref(),
            Some("it is in use, not retired")
        );
        assert_eq!(Change::Restore.path(2), "/additions/2/restoration");
        assert_eq!(Change::Retire.path(2), "/additions/2/retirement");
    }

    #[test]
    fn the_bar_refuses_a_change_none_of_the_checked_additions_can_take() {
        let active = addition(1, AdditionState::Active);
        let retired = addition(2, AdditionState::Retired);
        assert_eq!(
            Change::Retire
                .refused(std::slice::from_ref(&retired))
                .as_deref(),
            Some("None of these is in use")
        );
        assert_eq!(
            Change::Retire.refused(&[retired.clone(), active.clone()]),
            None
        );
        assert_eq!(
            Change::Restore
                .refused(std::slice::from_ref(&active))
                .as_deref(),
            Some("None of these is retired")
        );
    }

    #[test]
    fn one_addition_with_its_file_in_place_downloads() {
        assert_eq!(
            download_refused(&[addition(1, AdditionState::Active)]),
            None
        );
        assert_eq!(
            download_refused(&[addition(1, AdditionState::Retired)]),
            None
        );
        assert_eq!(
            download_refused(&[addition(1, AdditionState::Retiring)]).as_deref(),
            Some("Can't download Hack 1: its file is being moved; download it once that finishes")
        );
        assert_eq!(
            download_refused(&[
                addition(1, AdditionState::Active),
                addition(2, AdditionState::Active)
            ])
            .as_deref(),
            Some("Check one addition to download its file")
        );
        assert_eq!(file_path(7), "/additions/7/file");
    }

    #[test]
    fn additions_are_counted_by_state_and_each_count_filters() {
        let rows = [
            addition(1, AdditionState::Retired),
            addition(2, AdditionState::Active),
            addition(3, AdditionState::Active),
        ];
        assert_eq!(
            state_counts(&rows),
            [(AdditionState::Active, 2), (AdditionState::Retired, 1)]
        );
        assert!(shown(None, AdditionState::Retired));
        assert!(!shown(Some(AdditionState::Active), AdditionState::Retired));
    }

    #[test]
    fn the_lens_head_counts_the_additions_listed_and_their_size_in_all() {
        let mut big = addition(1, AdditionState::Active);
        big.rom = Some(
            serde_json::from_value(serde_json::json!({"name": "Hack 1.a26", "size": 3_000_000}))
                .unwrap(),
        );
        let mut small = addition(2, AdditionState::Retired);
        small.rom = Some(
            serde_json::from_value(serde_json::json!({"name": "Hack 2.a26", "size": 500_000}))
                .unwrap(),
        );
        assert_eq!(
            head(&[big.clone(), small]),
            format!(
                "2 additions, {} in all",
                crate::ingest_model::size(3_500_000)
            )
        );
        assert_eq!(
            head(&[big, addition(3, AdditionState::Failed)]),
            format!(
                "2 additions, at least {} in all",
                crate::ingest_model::size(3_000_000)
            ),
            "an addition whose size isn't known makes the total a floor"
        );
        assert_eq!(head(&[addition(3, AdditionState::Failed)]), "1 addition");
        assert_eq!(head(&[]), "No additions");
    }
}
