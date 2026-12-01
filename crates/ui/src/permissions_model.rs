//! The permission policy's form and the permissions view, as pure logic: what you typed read as a policy, and what a
//! check found said in words.

use std::collections::BTreeMap;

use stage_select_api::permissions::{
    Mode, PermissionCause, PermissionDifference, PermissionPolicy, PermissionSettings,
    PermissionsRestored, files_and_folders,
};

/// A policy as typed: a file mode, a folder mode and a group, each as text. All empty is no policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PolicyDraft {
    pub file_mode: String,
    pub folder_mode: String,
    pub group: String,
}

impl PolicyDraft {
    /// A saved policy as the form shows it; none is every field empty.
    pub fn of(policy: Option<PermissionPolicy>) -> PolicyDraft {
        match policy {
            None => PolicyDraft::default(),
            Some(p) => PolicyDraft {
                file_mode: p.file_mode.to_string(),
                folder_mode: p.folder_mode.to_string(),
                group: p.group.map(|g| g.to_string()).unwrap_or_default(),
            },
        }
    }

    /// The policy typed, none when every field is empty, or what is wrong with it; `what` names it in a sentence.
    pub fn read(&self, what: &str) -> Result<Option<PermissionPolicy>, String> {
        let (file, folder, group) = (
            self.file_mode.trim(),
            self.folder_mode.trim(),
            self.group.trim(),
        );
        if file.is_empty() && folder.is_empty() && group.is_empty() {
            return Ok(None);
        }
        let mode = |typed: &str, which: &str, example: &str| {
            Mode::parse(typed).ok_or_else(|| {
                format!("Give {what} a {which} mode of octal digits, such as {example}.")
            })
        };
        let file_mode = mode(file, "file", "0660")?;
        let folder_mode = mode(folder, "folder", "2770")?;
        let group = match group {
            "" => None,
            g => Some(g.parse::<u32>().map_err(|_| {
                format!("Give {what} a group by its number, as id -g shows it, or leave it empty.")
            })?),
        };
        Ok(Some(PermissionPolicy {
            file_mode,
            folder_mode,
            group,
        }))
    }
}

/// One of a [`PolicyDraft`]'s fields, as the form names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyField {
    FileMode,
    FolderMode,
    Group,
}

impl PolicyField {
    /// Its label, after what it sets: "file mode".
    pub fn label(self) -> &'static str {
        match self {
            PolicyField::FileMode => "file mode",
            PolicyField::FolderMode => "folder mode",
            PolicyField::Group => "group",
        }
    }

    /// What it shows while empty.
    pub fn placeholder(self) -> &'static str {
        match self {
            PolicyField::FileMode => "0660",
            PolicyField::FolderMode => "2770",
            PolicyField::Group => "none",
        }
    }

    /// Its text in `draft`.
    pub fn of(self, draft: &PolicyDraft) -> &String {
        match self {
            PolicyField::FileMode => &draft.file_mode,
            PolicyField::FolderMode => &draft.folder_mode,
            PolicyField::Group => &draft.group,
        }
    }

    /// Its text in `draft`, to type into.
    pub fn of_mut(self, draft: &mut PolicyDraft) -> &mut String {
        match self {
            PolicyField::FileMode => &mut draft.file_mode,
            PolicyField::FolderMode => &mut draft.folder_mode,
            PolicyField::Group => &mut draft.group,
        }
    }
}

/// The permission policy as typed: one for every root, and each root's own in its place. A root left empty uses every
/// root's. Two are equal when they say the same once read ([`PolicyDrafts::same_as`]).
#[derive(Debug, Clone, Default)]
pub struct PolicyDrafts {
    pub every: PolicyDraft,
    pub roots: BTreeMap<String, PolicyDraft>,
}

impl PolicyDrafts {
    /// The saved settings, as the form shows them.
    pub fn of(settings: &PermissionSettings) -> PolicyDrafts {
        PolicyDrafts {
            every: PolicyDraft::of(settings.global),
            roots: settings
                .roots
                .iter()
                .map(|(name, p)| (name.clone(), PolicyDraft::of(Some(*p))))
                .collect(),
        }
    }

    /// What Root `root` sets as typed; empty when it uses every root's.
    pub fn root(&self, root: &str) -> PolicyDraft {
        self.roots.get(root).cloned().unwrap_or_default()
    }

    /// What Root `root` sets, to type into.
    pub fn root_mut(&mut self, root: &str) -> &mut PolicyDraft {
        self.roots.entry(root.to_owned()).or_default()
    }

    /// Clears Root `root`'s own, so that it uses every root's.
    pub fn reset(&mut self, root: &str) {
        self.roots.remove(root);
    }

    /// The settings typed for every root and for each of `shown`, or what is wrong with them. A root's own policy
    /// that the page doesn't show, as one unregistered since it loaded, is never saved.
    pub fn read(&self, shown: &[String]) -> Result<PermissionSettings, String> {
        let mut roots = BTreeMap::new();
        for (name, draft) in self.roots.iter().filter(|(name, _)| shown.contains(name)) {
            if let Some(policy) = draft.read(name)? {
                roots.insert(name.clone(), policy);
            }
        }
        Ok(PermissionSettings {
            global: self.every.read("every root")?,
            roots,
        })
    }

    /// Whether it says the same as `other` once read: an empty root's draft and none are the same.
    pub fn same_as(&self, other: &PolicyDrafts) -> bool {
        let filled = |d: &PolicyDrafts| -> BTreeMap<String, PolicyDraft> {
            d.roots
                .iter()
                .filter(|(_, p)| **p != PolicyDraft::default())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        self.every == other.every && filled(self) == filled(other)
    }
}

impl PartialEq for PolicyDrafts {
    fn eq(&self, other: &Self) -> bool {
        self.same_as(other)
    }
}

impl Eq for PolicyDrafts {}

/// A policy in words: "0660 files, 2770 folders, group 1000".
pub fn policy_line(policy: &PermissionPolicy) -> String {
    let mut line = format!("{} files, {} folders", policy.file_mode, policy.folder_mode);
    if let Some(group) = policy.group {
        line.push_str(&format!(", group {group}"));
    }
    line
}

/// A file's mode and group, as a cell shows it: "0644, group 20".
pub fn shown(mode: Mode, group: Option<u32>) -> String {
    match group {
        Some(g) => format!("{mode}, group {g}"),
        None => mode.to_string(),
    }
}

/// What a difference is now and what the policy gives it, each as [`shown`] says, the group only when the policy
/// sets one.
pub fn change(d: &PermissionDifference) -> (String, String) {
    let group = d.expected_group.map(|_| d.gid);
    (
        shown(d.mode, group),
        shown(d.expected_mode, d.expected_group),
    )
}

/// The differences the plan restores: those Stage Select owns.
pub fn restorable(
    differences: &[PermissionDifference],
) -> impl Iterator<Item = &PermissionDifference> {
    differences
        .iter()
        .filter(|d| d.cause == PermissionCause::Restorable)
}

/// The plan's line: what it restores, in numbers.
pub fn plan_line(differences: &[PermissionDifference]) -> Option<String> {
    let (mut files, mut folders) = (0, 0);
    for d in restorable(differences) {
        if d.folder {
            folders += 1;
        } else {
            files += 1;
        }
    }
    (files + folders > 0).then(|| {
        format!(
            "Restores the permissions of {}.",
            files_and_folders(files, folders)
        )
    })
}

/// What approving the plan says on its button.
pub fn approve_label(differences: &[PermissionDifference]) -> String {
    format!("Approve and restore {}", restorable(differences).count())
}

/// The last restore you approved: the differences it was to restore, and what it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastRestore {
    pub planned: Vec<PermissionDifference>,
    pub restored: PermissionsRestored,
}

impl LastRestore {
    /// Whether the restore failed for `d`: by its path, or for the folder itself, by the folder's whole path.
    pub fn failed(&self, d: &PermissionDifference) -> bool {
        self.restored
            .failed
            .iter()
            .any(|f| f.path == d.path || (d.path.is_empty() && f.path.starts_with('/')))
    }

    /// Whether `d` was among the differences it was to restore.
    pub fn planned(&self, d: &PermissionDifference) -> bool {
        self.planned.iter().any(|p| p.path == d.path)
    }
}

/// What the list shows: what the check found, and after a restore, what it restored besides, which the check no
/// longer holds; each with whether the restore failed for it (`Some(false)` restored, `Some(true)` failed).
pub fn listed(
    found: &[PermissionDifference],
    last: Option<&LastRestore>,
) -> Vec<(PermissionDifference, Option<bool>)> {
    let Some(last) = last else {
        return found.iter().cloned().map(|d| (d, None)).collect();
    };
    let mut rows: Vec<_> = found
        .iter()
        .cloned()
        .map(|d| {
            let failed = (last.planned(&d) || last.failed(&d)).then(|| last.failed(&d));
            (d, failed)
        })
        .collect();
    rows.extend(
        last.planned
            .iter()
            .filter(|p| !found.iter().any(|d| d.path == p.path) && !last.failed(p))
            .cloned()
            .map(|d| (d, Some(false))),
    );
    rows
}

/// What a restore did, in a sentence.
pub fn restored_line(restored: &PermissionsRestored) -> String {
    let done = restored.restored;
    match restored.failed.len() {
        0 => format!("Restored the permissions of {done}."),
        failed => format!(
            "Restored the permissions of {done}; {failed} couldn't be restored: {}.",
            restored
                .failed
                .iter()
                .map(|f| format!("{} ({})", f.path, f.reason))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

/// The line over what a check found: how many differ of how many compared.
pub fn found_line(differing: usize, compared: u64) -> String {
    if differing == 0 {
        format!("All {compared} files and folders checked match your permission policy.")
    } else {
        format!(
            "{differing} of the {compared} files and folders checked differ from your permission policy."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::permissions::PermissionFailure;

    /// A root's own policy is saved only for a root the page shows, and resetting it leaves every root's in its
    /// place; an emptied root's draft is the same as none.
    #[test]
    fn a_roots_own_policy_is_saved_only_for_a_root_shown_and_resets_to_every_roots() {
        let policy = PermissionPolicy {
            file_mode: Mode(0o660),
            folder_mode: Mode(0o2770),
            group: None,
        };
        let saved = PermissionSettings {
            global: None,
            roots: [("gone".to_owned(), policy), ("sets".to_owned(), policy)].into(),
        };
        let mut drafts = PolicyDrafts::of(&saved);
        let read = drafts.read(&["sets".to_owned()]).unwrap();
        assert_eq!(read.roots.keys().collect::<Vec<_>>(), ["sets"]);

        drafts.reset("sets");
        assert_eq!(drafts.root("sets"), PolicyDraft::default());
        assert!(drafts.read(&["sets".to_owned()]).unwrap().roots.is_empty());

        let mut typed = PolicyDrafts::of(&PermissionSettings::default());
        typed.root_mut("play");
        assert!(typed.same_as(&PolicyDrafts::default()));
        typed.root_mut("play").file_mode = "0644".into();
        assert!(!typed.same_as(&PolicyDrafts::default()));
    }

    #[test]
    fn after_a_restore_the_list_shows_what_it_restored_and_what_failed() {
        let d = |path: &str, cause| PermissionDifference {
            path: path.into(),
            folder: path.is_empty(),
            mode: Mode(0o644),
            uid: 1,
            gid: 20,
            expected_mode: Mode(0o660),
            expected_group: None,
            cause,
        };
        let planned = vec![
            d("", PermissionCause::Restorable),
            d("a", PermissionCause::Restorable),
            d("b", PermissionCause::Restorable),
        ];
        let last = LastRestore {
            planned: planned.clone(),
            restored: PermissionsRestored {
                restored: 1,
                failed: vec![
                    PermissionFailure {
                        path: "/sets/NES".into(),
                        reason: "gone".into(),
                    },
                    PermissionFailure {
                        path: "b".into(),
                        reason: "gone".into(),
                    },
                ],
            },
        };
        let found = [
            d("", PermissionCause::Restorable),
            d("b", PermissionCause::Restorable),
            d("c", PermissionCause::OtherOwner),
        ];
        let shown: Vec<_> = listed(&found, Some(&last))
            .into_iter()
            .map(|(d, failed)| (d.path, failed))
            .collect();
        assert_eq!(
            shown,
            [
                ("".to_owned(), Some(true)),
                ("b".to_owned(), Some(true)),
                ("c".to_owned(), None),
                ("a".to_owned(), Some(false)),
            ]
        );
        assert!(
            listed(&found, None)
                .iter()
                .all(|(_, failed)| failed.is_none())
        );
    }

    #[test]
    fn a_draft_reads_as_a_policy_none_or_what_is_wrong() {
        let draft = PolicyDraft {
            file_mode: "660".into(),
            folder_mode: " 2770 ".into(),
            group: "1000".into(),
        };
        let policy = draft.read("every root").unwrap().unwrap();
        assert_eq!(policy.file_mode, Mode(0o660));
        assert_eq!(policy.group, Some(1000));
        assert_eq!(PolicyDraft::of(Some(policy)).file_mode, "0660");
        assert_eq!(PolicyDraft::default().read("every root"), Ok(None));
        assert_eq!(
            PolicyDraft {
                file_mode: "rw".into(),
                ..draft.clone()
            }
            .read("every root"),
            Err("Give every root a file mode of octal digits, such as 0660.".into())
        );
        assert!(
            PolicyDraft {
                group: "gaming".into(),
                ..draft
            }
            .read("play")
            .unwrap_err()
            .contains("by its number")
        );
    }

    #[test]
    fn what_a_check_found_is_said_in_numbers() {
        let d = |folder, cause| PermissionDifference {
            path: "a".into(),
            folder,
            mode: Mode(0o644),
            uid: 1,
            gid: 20,
            expected_mode: Mode(0o660),
            expected_group: Some(100),
            cause,
        };
        let found = [
            d(false, PermissionCause::Restorable),
            d(true, PermissionCause::Restorable),
            d(false, PermissionCause::OtherOwner),
        ];
        assert_eq!(
            plan_line(&found).as_deref(),
            Some("Restores the permissions of 1 file and 1 folder.")
        );
        assert_eq!(approve_label(&found), "Approve and restore 2");
        assert_eq!(
            change(&found[0]),
            ("0644, group 20".into(), "0660, group 100".into())
        );
        assert_eq!(plan_line(&found[2..]), None);
        assert_eq!(
            restored_line(&PermissionsRestored {
                restored: 1,
                failed: vec![PermissionFailure {
                    path: "b".into(),
                    reason: "it can't be found".into()
                }],
            }),
            "Restored the permissions of 1; 1 couldn't be restored: b (it can't be found)."
        );
        assert_eq!(
            found_line(0, 4),
            "All 4 files and folders checked match your permission policy."
        );
    }
}
