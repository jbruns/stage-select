//! The pure logic of reviewing an action the Service performs directly, with no plan of its own: the checked rows,
//! which of them the action refuses and why, then, once you approve, what became of each. `parts::review` shows it in
//! the plan shape, through `PlanReview`; no plan kind is added for it.

use super::plan_model::{Does, PlanBlocker, plan_line};
use super::status::{DirectKind, ItemOutcome};

/// One checked row in the review: refused with its reason, or going ahead and, once approved, what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectItem {
    pub key: String,
    /// Why the action can't be taken on it: it is left as it is.
    pub refused: Option<String>,
    pub outcome: Option<ItemOutcome>,
    /// Why it failed, as the Service said.
    pub error: Option<String>,
}

impl DirectItem {
    pub fn kind(&self) -> DirectKind {
        if self.refused.is_some() {
            DirectKind::Refused
        } else {
            DirectKind::Goes
        }
    }
}

/// Why the Service didn't act on a row: it refused, changing nothing (`409`), or it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectError {
    Refused(String),
    Failed(String),
}

impl From<String> for DirectError {
    fn from(error: String) -> Self {
        DirectError::Failed(error)
    }
}

/// A review of a direct action over the checked rows, in their order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectReview {
    pub does: Does,
    /// The verb Approve is labelled with, lowercase: "delete".
    pub act: &'static str,
    pub items: Vec<DirectItem>,
    pub approved: bool,
}

impl DirectReview {
    /// The review of `does` over `rows`, each its key and the reason the action refuses it, if it does; `act` is the
    /// verb Approve is labelled with ("delete").
    pub fn new(
        does: Does,
        act: &'static str,
        rows: impl IntoIterator<Item = (String, Option<String>)>,
    ) -> Self {
        DirectReview {
            does,
            act,
            items: rows
                .into_iter()
                .map(|(key, refused)| DirectItem {
                    key,
                    refused,
                    outcome: None,
                    error: None,
                })
                .collect(),
            approved: false,
        }
    }

    /// The keys the action goes ahead on, in order: what approving runs.
    pub fn going(&self) -> Vec<String> {
        (self.items.iter())
            .filter(|i| i.refused.is_none())
            .map(|i| i.key.clone())
            .collect()
    }

    fn refused(&self) -> usize {
        self.items.iter().filter(|i| i.refused.is_some()).count()
    }

    /// The one line the review leads with, in numbers: what it does, and how many rows it refuses; once every row has
    /// its outcome, what was done, what failed or wasn't done, and how many were refused.
    pub fn summary(&self) -> String {
        if self.finished() {
            return self.outcome_summary();
        }
        let going = plan_line([(self.does, self.going().len())], "Changes nothing.");
        let going = going.trim_end_matches('.');
        match self.refused() {
            0 => format!("{going}."),
            1 => format!("{going}. 1 is refused and stays as it is."),
            n => format!("{going}. {n} are refused and stay as they are."),
        }
    }

    fn outcome_summary(&self) -> String {
        let tried = || self.items.iter().filter(|i| i.refused.is_none());
        let count = |o: ItemOutcome| tried().filter(|i| i.outcome == Some(o)).count();
        let total = self.items.len();
        let noun = if total == 1 {
            self.does.one
        } else {
            self.does.many
        };
        let mut line = format!("{} of {total} {noun} done.", count(ItemOutcome::Done));
        for (outcome, said) in [
            (ItemOutcome::Failed, "failed"),
            (ItemOutcome::Uncertain, "uncertain"),
            (ItemOutcome::NotDone, "not done"),
        ] {
            let n = count(outcome);
            if n > 0 {
                line.push_str(&format!(" {n} {said}."));
            }
        }
        match self.refused() {
            0 => {}
            1 => line.push_str(" 1 was refused and stays as it is."),
            n => line.push_str(&format!(" {n} were refused and stay as they are.")),
        }
        line
    }

    /// The approve button's label, counting what it does: "Approve and delete 3 DAT revisions".
    pub fn approve_label(&self) -> String {
        let n = self.going().len();
        let noun = if n == 1 {
            self.does.one
        } else {
            self.does.many
        };
        format!("Approve and {} {n} {noun}", self.act)
    }

    /// What blocks approving: every checked row is refused.
    pub fn blockers(&self) -> Vec<PlanBlocker> {
        if !self.items.is_empty() && self.going().is_empty() {
            vec![PlanBlocker {
                what: "Nothing to do".to_string(),
                item: None,
                why: "every row you checked is refused, and each says why".to_string(),
                fix: "Go back and check rows it can act on.".to_string(),
                link: None,
            }]
        } else {
            Vec::new()
        }
    }

    /// Approving starts: every row going ahead waits on its outcome, and every refused row is never tried, so it ends
    /// not done, keeping its reason.
    pub fn approve(&mut self) {
        self.approved = true;
        for item in self.items.iter_mut().filter(|i| i.refused.is_some()) {
            item.outcome = Some(ItemOutcome::NotDone);
        }
    }

    /// The Service refused the row `key` as it was approved, saying `why`, and changed nothing: it ends refused, not
    /// done.
    pub fn refuse(&mut self, key: &str, why: String) {
        if let Some(item) = self.items.iter_mut().find(|i| i.key == key) {
            item.refused = Some(why);
            item.outcome = Some(ItemOutcome::NotDone);
        }
    }

    /// What the Service answered for the row `key`.
    pub fn record(&mut self, key: &str, result: Result<(), String>) {
        if let Some(item) = self.items.iter_mut().find(|i| i.key == key) {
            match result {
                Ok(()) => item.outcome = Some(ItemOutcome::Done),
                Err(error) => {
                    item.outcome = Some(ItemOutcome::Failed);
                    item.error = Some(error);
                }
            }
        }
    }

    /// The run stopped: a row going ahead that has no answer was not done.
    pub fn stopped(&mut self) {
        for item in self.items.iter_mut() {
            item.outcome.get_or_insert(ItemOutcome::NotDone);
        }
    }

    /// Whether every row has its outcome.
    pub fn finished(&self) -> bool {
        self.approved && self.items.iter().all(|i| i.outcome.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELETE: Does = Does::new("Deletes", "DAT revision", "DAT revisions");

    fn review() -> DirectReview {
        DirectReview::new(
            DELETE,
            "delete",
            [
                ("a".to_string(), None),
                ("b".to_string(), Some("a source set uses it".to_string())),
                ("c".to_string(), None),
            ],
        )
    }

    #[test]
    fn a_direct_review_says_what_it_does_and_what_it_refuses_before_you_approve() {
        let r = review();
        assert_eq!(r.going(), ["a", "c"]);
        assert_eq!(
            r.summary(),
            "Deletes 2 DAT revisions. 1 is refused and stays as it is."
        );
        assert_eq!(r.approve_label(), "Approve and delete 2 DAT revisions");
        let kinds: Vec<_> = r.items.iter().map(DirectItem::kind).collect();
        assert_eq!(
            kinds,
            [DirectKind::Goes, DirectKind::Refused, DirectKind::Goes]
        );
        assert!(r.blockers().is_empty());
        assert!(!r.finished());

        let one = DirectReview::new(DELETE, "delete", [("a".to_string(), None)]);
        assert_eq!(one.summary(), "Deletes 1 DAT revision.");
        assert_eq!(one.approve_label(), "Approve and delete 1 DAT revision");
    }

    #[test]
    fn a_review_whose_every_row_is_refused_cant_be_approved_and_says_why() {
        let r = DirectReview::new(
            DELETE,
            "delete",
            [
                ("a".to_string(), Some("in use".to_string())),
                ("b".to_string(), Some("in use".to_string())),
            ],
        );
        assert_eq!(
            r.summary(),
            "Changes nothing. 2 are refused and stay as they are."
        );
        let blockers = r.blockers();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].what, "Nothing to do");
    }

    #[test]
    fn once_approved_each_row_has_its_outcome_and_a_failure_keeps_its_reason() {
        let mut r = review();
        r.approve();
        r.record("a", Ok(()));
        assert!(!r.finished(), "c has no answer yet");
        r.record("c", Err("the file is in use".to_string()));
        assert!(r.finished());
        let shown: Vec<_> = (r.items.iter())
            .map(|i| (i.outcome, i.error.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                (Some(ItemOutcome::Done), None),
                (Some(ItemOutcome::NotDone), None),
                (Some(ItemOutcome::Failed), Some("the file is in use")),
            ],
            "a refused row is never tried: it ends not done, keeping its reason"
        );
        assert_eq!(r.items[1].refused.as_deref(), Some("a source set uses it"));
        assert_eq!(
            r.summary(),
            "1 of 3 DAT revisions done. 1 failed. 1 was refused and stays as it is."
        );
    }

    #[test]
    fn a_row_the_service_refuses_at_approval_ends_refused_with_its_reason_and_is_counted() {
        let mut r = review();
        r.approve();
        r.record("a", Ok(()));
        r.refuse("c", "a repair plan refers to it".to_string());
        assert!(r.finished());
        assert_eq!(r.items[2].kind(), DirectKind::Refused);
        assert_eq!(r.items[2].outcome, Some(ItemOutcome::NotDone));
        assert_eq!(
            r.items[2].refused.as_deref(),
            Some("a repair plan refers to it")
        );
        assert_eq!(r.items[2].error, None);
        assert_eq!(
            r.summary(),
            "1 of 3 DAT revisions done. 2 were refused and stay as they are."
        );
    }

    #[test]
    fn while_it_runs_the_review_still_says_what_it_does() {
        let mut r = review();
        r.approve();
        r.record("a", Ok(()));
        assert_eq!(
            r.summary(),
            "Deletes 2 DAT revisions. 1 is refused and stays as it is."
        );
    }

    #[test]
    fn a_run_that_stops_leaves_the_rows_it_didnt_reach_not_done() {
        let mut r = review();
        r.approve();
        r.record("a", Ok(()));
        r.stopped();
        assert!(r.finished());
        assert_eq!(r.items[2].outcome, Some(ItemOutcome::NotDone));
        assert_eq!(r.items[0].outcome, Some(ItemOutcome::Done));
        assert_eq!(r.items[1].outcome, Some(ItemOutcome::NotDone));
        assert_eq!(
            r.summary(),
            "1 of 3 DAT revisions done. 1 not done. 1 was refused and stays as it is."
        );
    }
}
