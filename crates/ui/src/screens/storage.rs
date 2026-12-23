//! The storage policy's words, shared by Settings › Storage, which edits your defaults, and a system page's settings
//! column, which edits the System's own: the choices' labels and the notes on what each setting does.

use leptos::prelude::*;
use stage_select_api::storage::{
    DiscLayout, SetLayout, StorageFormat, StoragePolicy, StorageScope, is_disc_system,
};

use crate::parts::help::Help;

pub(crate) const DELETE_WARNING: &str = "With this on, a conversion deletes each original as soon as its converted file is verified, instead of keeping it in kept files. You can't get a deleted original back from Stage Select. An original that changed, or whose converted file doesn't verify, is always kept.";

pub(crate) const CHD_NOTE: &str = "As CHD, a build makes each disc's CHD with chdman, reads it back once and checks every track against the DAT before it puts it in place. A disc whose CHD doesn't give back the DAT's files is never put in place. A disc that isn't one .cue with its .bin tracks, or one .iso, stays TorrentZip, with every other disc of its game.";

pub(crate) const LAYOUT_NOTE: &str = "In the ES-DE layout, a disc stored as one file, a CHD or an ISO, goes directly in the system folder; a disc stored as a .cue with its tracks goes in a folder named exactly for its .cue; and a game on several discs goes in a folder named for its .m3u, which is named for the game without its disc number and lists each disc in order, with every file of every disc beside it. In the flat layout every file goes directly in the system folder, with no .m3u. A disc stored as TorrentZip is one ZIP in the system folder in either layout.";

pub(crate) const SBI_NOTE: &str = "With this on, a build puts each disc's SBI file, from the system's latest SBI pack, beside its .cue or .chd, named for it. Emulators read it to play discs whose copy protection they otherwise can't.";

pub(crate) const SINGLE_COPY_NOTE: &str = "With this on, a build places each selected game in the library folder that holds your source set's placed games instead of copying it there: each game is kept once, in your library folder, and taken out of your source set. Where your source set and that folder share a filesystem, a game is renamed into place; otherwise it is copied, read back and its original deleted. Its file in your library folder is then the game's only copy: deleting it by hand loses the game, and your own backups are the only other copy. Turning this off later makes the next plan return every placed game to your source set. For MAME's ListXML, it places a game's ZIP only from a non-merged source set: a split or merged ZIP holds more than one game's ROMs, so under those layouts every game is copied. A game whose ZIP doesn't yet hold every ROM it needs, or whose ZIP another game is written from, is copied too. A game's disks are always copied, never placed.";

pub(crate) const PLACE_CONVERTED_NOTE: &str = "With this and single copy on, a game your play library stores as CHD, a format your source set doesn't hold, is placed too, instead of copied. The CHD is then the game's only copy, so a full audit reads each track inside it to check it, which takes longer than reading a file. Stage Select keeps the disc's .cue sheet, exactly as the DAT lists it, and writes it back when the game returns to your source set.";

const DAMAGED_PLACED_NOTE: &str = "Because the CHD is your only copy, a damaged one can't be fixed where it is: a repair sets it aside in your source set's kept files, where you can delete it, and the game is missing. With a good copy in an ingest folder, the next repair after the audit that repair queues rebuilds it in your source set. A copy of a healthy disc found in an ingest folder while its CHD was placed counts as already held, so scan that folder again after the audit. A game of several discs is set aside whole, every disc's CHD with it, never one disc alone.";

/// What placing converted games means, with what a repair does with a damaged CHD, its only copy, folded beneath.
#[component]
pub(crate) fn PlaceConvertedNote() -> impl IntoView {
    view! {
        <p class="note small">{PLACE_CONVERTED_NOTE}</p>
        <DamagedPlacedHelp/>
    }
}

/// What happens to a placed game stored as CHD that is damaged, folded under its one-line summary.
#[component]
fn DamagedPlacedHelp() -> impl IntoView {
    view! {
        <Help summary="If a placed CHD is damaged">
            <p>{DAMAGED_PLACED_NOTE}</p>
        </Help>
    }
}

const SET_LAYOUT_SUMMARY: &str =
    "How each layout packs a family, and what a repair and a build do with it.";

const SET_LAYOUT_NOTE: &str = "Non-merged, the default, gives each game one ZIP holding everything it needs, its BIOS and device ROMs included: it takes the most space, and every ZIP can be copied alone. Split keeps what a clone shares with its parent in the parent's ZIP, and BIOS and device ROMs in their own ZIPs. Merged keeps a whole family in its parent's ZIP, and a clone has no ZIP of its own. An audit accepts any of them. The next repair proposes repacking each family into the layout you choose, and sets a ZIP aside only once every copy written from it is verified. Disks stay as a merged CHD set, in a folder named for the family's parent, whatever the layout. A build copies a non-merged ZIP as it is into your play library, and repacks a split or merged family into each selected game's own ZIP, with its disks copied into a folder named for it. It applies to arcade DATs, MAME's ListXML and FinalBurn Neo's arcade DAT, not to software lists.";

/// The Set Layout's one-line summary, with how each layout keeps a family, and what a Repair and a Build do with it,
/// folded beneath.
#[component]
pub(crate) fn SetLayoutHelp() -> impl IntoView {
    view! {
        <Help summary=SET_LAYOUT_SUMMARY>
            <p>{SET_LAYOUT_NOTE}</p>
        </Help>
    }
}

pub(crate) fn set_layout_label(layout: SetLayout) -> &'static str {
    match layout {
        SetLayout::NonMerged => "Non-merged: each ZIP holds everything its game needs",
        SetLayout::Split => "Split: a clone's ZIP holds only what it doesn't share",
        SetLayout::Merged => "Merged: a family in its parent's ZIP",
    }
}

pub(crate) const LAYOUTS: [DiscLayout; 2] = [DiscLayout::EsDe, DiscLayout::Flat];

pub(crate) fn layout_label(layout: DiscLayout) -> &'static str {
    match layout {
        DiscLayout::EsDe => "ES-DE: .cue and .m3u folders",
        DiscLayout::Flat => "Flat: every file in the system folder",
    }
}

pub(crate) fn format_label(format: StorageFormat) -> &'static str {
    match format {
        StorageFormat::TorrentZip => "TorrentZip",
        StorageFormat::Loose => "Loose, for games with one ROM",
        StorageFormat::LooseFolder => "Loose folder: a folder per game",
        StorageFormat::Chd => "CHD: one per disc",
    }
}

/// The formats you can choose for folders of `scope`, globally or for `system`: only a disc system's play libraries
/// store a disc's loose files, laid out as their disc layout says, or CHD.
pub(crate) fn formats(scope: StorageScope, system: Option<&str>) -> &'static [StorageFormat] {
    match scope {
        StorageScope::SourceSets => &[
            StorageFormat::TorrentZip,
            StorageFormat::Loose,
            StorageFormat::LooseFolder,
        ],
        StorageScope::PlayLibraries if system.is_some_and(is_disc_system) => &[
            StorageFormat::TorrentZip,
            StorageFormat::Loose,
            StorageFormat::LooseFolder,
            StorageFormat::Chd,
        ],
        StorageScope::PlayLibraries => &[StorageFormat::TorrentZip, StorageFormat::Loose],
    }
}

/// Why single copy places nothing for MAME `system`'s play libraries under `policy`: its source sets use the split or
/// merged set layout, whose ZIPs each hold more than one game's ROMs. None where it can place games.
pub(crate) fn single_copy_unavailable(policy: &StoragePolicy, system: &str) -> Option<String> {
    let layout = policy
        .of(StorageScope::SourceSets, system)
        .set_layout
        .filter(|l| !l.is_self_contained())?;
    Some(format!(
        "Single copy has no effect for this system: its source sets use the {} set layout, whose ZIPs each hold more \
         than one game's ROMs, so every game is copied. Choose non-merged for its source sets to place its games.",
        layout.label()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Set Layout help keeps one line in view and names each layout as the Operator chooses it, says when a Repair
    /// sets a ZIP aside, and calls Disks a merged CHD set, beneath it.
    #[test]
    fn the_set_layout_help_names_each_layout_and_when_a_zip_is_set_aside() {
        assert!(
            SET_LAYOUT_SUMMARY.len() <= 100,
            "one line: {SET_LAYOUT_SUMMARY}"
        );
        for said in [
            "merged CHD set",
            "Non-merged, the default",
            "Split keeps",
            "Merged keeps",
            "An audit accepts any of them",
            "sets a ZIP aside only once every copy written from it is verified",
            "not to software lists",
        ] {
            assert!(SET_LAYOUT_NOTE.contains(said), "{said}");
        }
        for layout in SetLayout::ALL {
            let label = set_layout_label(layout).to_lowercase();
            assert!(label.starts_with(layout.label()), "{label}");
        }
    }

    /// Single copy says which MAME source sets it places games from, and that disks are always copied.
    #[test]
    fn the_single_copy_note_says_it_places_mame_games_only_from_a_non_merged_source_set() {
        for said in [
            "only from a non-merged source set",
            "under those layouts every game is copied",
            "disks are always copied, never placed",
        ] {
            assert!(SINGLE_COPY_NOTE.contains(said), "{said}");
        }
    }

    /// A MAME system's single copy has no effect, and says why, while its source sets aren't non-merged.
    #[test]
    fn single_copy_has_no_effect_for_mame_unless_its_source_sets_are_non_merged() {
        let mut policy = StoragePolicy::default();
        assert_eq!(single_copy_unavailable(&policy, "MAME/MAME"), None);
        policy.source_sets.set_layout = SetLayout::Merged;
        let why = single_copy_unavailable(&policy, "MAME/MAME").unwrap();
        assert!(why.contains("use the merged set layout"), "{why}");
        assert_eq!(
            single_copy_unavailable(&policy, "No-Intro/Atari - Atari 2600"),
            None
        );
    }

    /// Placing converted games makes a CHD the only copy: the note says what a repair does with a damaged one.
    #[test]
    fn the_place_converted_note_states_the_only_copy_risk() {
        for said in [
            "the game's only copy",
            "a damaged one can't be fixed where it is",
            "sets it aside in your source set's kept files",
            "With a good copy in an ingest folder, the next repair after the audit that repair queues rebuilds it",
            "every disc's CHD with it",
            "scan that folder again after the audit",
        ] {
            assert!(
                PLACE_CONVERTED_NOTE.contains(said) || DAMAGED_PLACED_NOTE.contains(said),
                "{said}"
            );
        }
    }
}
