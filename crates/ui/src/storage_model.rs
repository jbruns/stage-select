//! The Storage Policy as it applies to one System: which settings apply to its Source Sets and to its Play Libraries,
//! the default each follows, the System's own override, and how the two compare. The system page's settings column
//! edits the override through it; Settings, which edits the defaults, can read the same pieces.

use stage_select_api::storage::{
    DiscLayout, ScopePolicy, SetLayout, StorageFormat, StoragePolicy, StorageScope, SystemStorage,
    has_set_layout, is_disc_system,
};

/// One setting of the Storage Policy, in the order the column shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Format,
    DeleteOriginals,
    /// Where a MAME System's Source Sets keep a family's shared ROMs.
    SetLayout,
    /// How a disc System's Play Libraries lay out its discs.
    DiscLayout,
    SingleCopy,
    /// Under Single Copy, whether a Game stored as CHD is placed too.
    PlaceConverted,
    /// Whether a disc System's Play Libraries put SBI files beside its discs: per System only, with no default.
    Sbi,
}

/// A setting's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Format(StorageFormat),
    On(bool),
    Disc(DiscLayout),
    Set(SetLayout),
}

/// The default `setting` follows for `system`'s folders of `scope`: the global value, but loose folders for a disc
/// System's Source Sets whatever the global format is. `None` for a setting that exists per System only, SBI.
pub fn default_of(
    policy: &StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
) -> Option<Value> {
    let global = policy.scope(scope);
    Some(match setting {
        Setting::Format if scope == StorageScope::SourceSets && is_disc_system(system) => {
            Value::Format(StorageFormat::LooseFolder)
        }
        Setting::Format => Value::Format(global.format),
        Setting::DeleteOriginals => Value::On(global.delete_originals),
        Setting::SetLayout => Value::Set(global.set_layout),
        Setting::DiscLayout => Value::Disc(global.layout),
        Setting::SingleCopy => Value::On(global.single_copy),
        Setting::PlaceConverted => Value::On(global.place_converted),
        Setting::Sbi => return None,
    })
}

/// The System's own value of `setting` for its folders of `scope`, if it overrides the default.
pub fn own_of(
    policy: &StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
) -> Option<Value> {
    let own = policy.scope(scope).systems.get(system)?;
    match setting {
        Setting::Format => own.format.map(Value::Format),
        Setting::DeleteOriginals => own.delete_originals.map(Value::On),
        Setting::SetLayout => own.set_layout.map(Value::Set),
        Setting::DiscLayout => own.layout.map(Value::Disc),
        Setting::SingleCopy => own.single_copy.map(Value::On),
        Setting::PlaceConverted => own.place_converted.map(Value::On),
        Setting::Sbi => own.sbi.map(Value::On),
    }
}

/// What `setting` is for `system`'s folders of `scope`: its override, else its default; SBI is off unless the System
/// turns it on.
pub fn value_of(
    policy: &StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
) -> Value {
    own_of(policy, scope, system, setting)
        .or_else(|| default_of(policy, scope, system, setting))
        .unwrap_or(Value::On(false))
}

/// How a setting compares with your default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Against {
    /// It is your default's value.
    Yours,
    /// The System keeps your default's value as its own: a later change of the default won't reach it.
    Kept,
    /// It differs from your default, whose value this is.
    Differs(Value),
    /// It has no default: it exists per System only.
    PerSystem,
}

/// How `setting` for `system`'s folders of `scope` compares with your default: an override that holds the default's
/// value is kept, not your default, as the default may change.
pub fn against(
    policy: &StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
) -> Against {
    match default_of(policy, scope, system, setting) {
        None => Against::PerSystem,
        Some(default) if value_of(policy, scope, system, setting) == default => {
            match own_of(policy, scope, system, setting) {
                Some(_) => Against::Kept,
                None => Against::Yours,
            }
        }
        Some(default) => Against::Differs(default),
    }
}

/// The label under a setting: "Your default", or "Differs from your default, …" naming its value; none for a setting
/// without a default.
pub fn against_line(against: Against, scope: StorageScope, system: &str) -> Option<String> {
    match against {
        Against::Yours => Some("Your default".to_string()),
        Against::Kept => Some("Your default's value, kept for this system".to_string()),
        Against::Differs(default) => Some(format!(
            "Differs from your default, {}",
            default.short(scope, system)
        )),
        Against::PerSystem => None,
    }
}

/// One scope of the policy, to change.
pub fn scope_mut(policy: &mut StoragePolicy, scope: StorageScope) -> &mut ScopePolicy {
    match scope {
        StorageScope::SourceSets => &mut policy.source_sets,
        StorageScope::PlayLibraries => &mut policy.play_libraries,
    }
}

/// What a saved change of `setting` for `scope` says, or with `reset` its reset to your default.
pub fn saved_line(scope: StorageScope, setting: Setting, reset: bool) -> String {
    let whose = match scope {
        StorageScope::SourceSets => "its source sets",
        StorageScope::PlayLibraries => "its play libraries",
    };
    let name = lowercase_first(setting.label());
    if reset {
        format!("Reset {name} to your default for {whose}.")
    } else {
        format!("Saved {name} for {whose}.")
    }
}

/// `text` with its first letter lowercase, as a name reads mid-sentence; acronyms keep their case.
fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_lowercase().chain(chars).collect())
}

/// Sets `system`'s own value of `setting` for its folders of `scope`, or with `None` resets it to the default; a
/// System left overriding nothing leaves the policy.
pub fn set_own(
    policy: &mut StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
    value: Option<Value>,
) {
    let systems = &mut scope_mut(policy, scope).systems;
    let own = systems.entry(system.to_owned()).or_default();
    let on = |v: Option<Value>| match v {
        Some(Value::On(on)) => Some(on),
        _ => None,
    };
    match setting {
        Setting::Format => {
            own.format = match value {
                Some(Value::Format(f)) => Some(f),
                _ => None,
            }
        }
        Setting::DeleteOriginals => own.delete_originals = on(value),
        Setting::SetLayout => {
            own.set_layout = match value {
                Some(Value::Set(l)) => Some(l),
                _ => None,
            }
        }
        Setting::DiscLayout => {
            own.layout = match value {
                Some(Value::Disc(l)) => Some(l),
                _ => None,
            }
        }
        Setting::SingleCopy => own.single_copy = on(value),
        Setting::PlaceConverted => own.place_converted = on(value),
        // Off is no override: only a System turns SBI on.
        Setting::Sbi => own.sbi = on(value).filter(|on| *on),
    }
    if systems.get(system).is_some_and(SystemStorage::is_empty) {
        systems.remove(system);
    }
}

/// Every setting of the Storage Policy.
pub const ALL: [Setting; 7] = [
    Setting::Format,
    Setting::DeleteOriginals,
    Setting::SetLayout,
    Setting::DiscLayout,
    Setting::SingleCopy,
    Setting::PlaceConverted,
    Setting::Sbi,
];

/// Whether `draft` gives `setting` of `scope` another default than `saved`. SBI has none.
pub fn default_changed(
    saved: &StoragePolicy,
    draft: &StoragePolicy,
    scope: StorageScope,
    setting: Setting,
) -> bool {
    let (s, d) = (saved.scope(scope), draft.scope(scope));
    match setting {
        Setting::Format => s.format != d.format,
        Setting::DeleteOriginals => s.delete_originals != d.delete_originals,
        Setting::SetLayout => s.set_layout != d.set_layout,
        Setting::DiscLayout => s.layout != d.layout,
        Setting::SingleCopy => s.single_copy != d.single_copy,
        Setting::PlaceConverted => s.place_converted != d.place_converted,
        Setting::Sbi => false,
    }
}

/// The Systems whose own value of `setting` for `scope` `saved` holds and `draft` has reset.
pub fn resets(
    saved: &StoragePolicy,
    draft: &StoragePolicy,
    scope: StorageScope,
    setting: Setting,
) -> Vec<String> {
    saved
        .scope(scope)
        .systems
        .keys()
        .filter(|system| {
            own_of(saved, scope, system, setting).is_some()
                && own_of(draft, scope, system, setting).is_none()
        })
        .cloned()
        .collect()
}

/// Your changes in `draft`, made over `saved`, put onto `now`, the policy as the Service has it as you save: each
/// default `draft` changed, and each System's own value `draft` reset. A System's value set since, on its page, stays.
pub fn rebase(saved: &StoragePolicy, draft: &StoragePolicy, now: &StoragePolicy) -> StoragePolicy {
    let mut next = now.clone();
    for scope in [StorageScope::SourceSets, StorageScope::PlayLibraries] {
        let (d, n) = (draft.scope(scope).clone(), scope_mut(&mut next, scope));
        let s = saved.scope(scope);
        if s.format != d.format {
            n.format = d.format;
        }
        if s.delete_originals != d.delete_originals {
            n.delete_originals = d.delete_originals;
        }
        if s.set_layout != d.set_layout {
            n.set_layout = d.set_layout;
        }
        if s.layout != d.layout {
            n.layout = d.layout;
        }
        if s.single_copy != d.single_copy {
            n.single_copy = d.single_copy;
        }
        if s.place_converted != d.place_converted {
            n.place_converted = d.place_converted;
        }
        for setting in ALL {
            for system in resets(saved, draft, scope, setting) {
                set_own(&mut next, scope, &system, setting, None);
            }
        }
    }
    next
}

/// The settings that apply to `system`'s folders of `scope`, in order. `arcade` says its Source Sets have a set
/// layout: an arcade DAT's, or any System that has one set, so that you can clear it.
pub fn settings(scope: StorageScope, system: &str, arcade: bool) -> Vec<Setting> {
    let disc = is_disc_system(system);
    let mut all = vec![Setting::Format, Setting::DeleteOriginals];
    match scope {
        StorageScope::SourceSets if arcade => all.push(Setting::SetLayout),
        StorageScope::SourceSets => {}
        StorageScope::PlayLibraries if disc => all.extend([
            Setting::DiscLayout,
            Setting::SingleCopy,
            Setting::PlaceConverted,
            Setting::Sbi,
        ]),
        StorageScope::PlayLibraries => all.push(Setting::SingleCopy),
    }
    all
}

/// Whether `system`'s Source Sets have a set layout: its DAT, `arcade_dat` says, is an Arcade DAT, and the system
/// takes one.
pub fn is_arcade(system: &str, arcade_dat: bool) -> bool {
    arcade_dat && has_set_layout(system)
}

/// The values you can choose for `setting` of `system`'s folders of `scope`: only a disc System's Play Libraries
/// store a disc's loose files or CHD, so only they offer CHD.
pub fn choices(setting: Setting, scope: StorageScope, system: &str) -> Vec<Value> {
    match setting {
        Setting::Format => {
            let mut formats = vec![StorageFormat::TorrentZip, StorageFormat::Loose];
            let disc_libraries = scope == StorageScope::PlayLibraries && is_disc_system(system);
            if scope == StorageScope::SourceSets || disc_libraries {
                formats.push(StorageFormat::LooseFolder);
            }
            if disc_libraries {
                formats.push(StorageFormat::Chd);
            }
            formats.into_iter().map(Value::Format).collect()
        }
        Setting::SetLayout => SetLayout::ALL.into_iter().map(Value::Set).collect(),
        Setting::DiscLayout => [DiscLayout::EsDe, DiscLayout::Flat]
            .into_iter()
            .map(Value::Disc)
            .collect(),
        Setting::DeleteOriginals | Setting::SingleCopy | Setting::PlaceConverted | Setting::Sbi => {
            vec![Value::On(false), Value::On(true)]
        }
    }
}

/// The first option of a setting's select, which follows the default: "Your default: TorrentZip". None for a setting
/// without a default.
pub fn default_option(
    policy: &StoragePolicy,
    scope: StorageScope,
    system: &str,
    setting: Setting,
) -> Option<String> {
    let default = default_of(policy, scope, system, setting)?;
    let short = default.short(scope, system);
    let mut chars = short.chars();
    let first = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect::<String>());
    Some(format!("Your default: {}", first.unwrap_or_default()))
}

/// The key of a setting's select option that follows the default.
pub const DEFAULT_KEY: &str = "default";

impl Setting {
    /// A name for its element ids.
    pub fn key(self) -> &'static str {
        match self {
            Setting::Format => "format",
            Setting::DeleteOriginals => "delete-originals",
            Setting::SetLayout => "set-layout",
            Setting::DiscLayout => "disc-layout",
            Setting::SingleCopy => "single-copy",
            Setting::PlaceConverted => "place-converted",
            Setting::Sbi => "sbi",
        }
    }

    /// What the setting is called.
    pub fn label(self) -> &'static str {
        match self {
            Setting::Format => "Format",
            Setting::DeleteOriginals => "Delete originals after conversion",
            Setting::SetLayout => "Set layout",
            Setting::DiscLayout => "Disc layout",
            Setting::SingleCopy => "Single copy",
            Setting::PlaceConverted => "Place converted games",
            Setting::Sbi => "Put SBI files beside discs",
        }
    }

    /// The value a select's option `key` names; `None` for the option that follows the default.
    pub fn parse(self, key: &str) -> Option<Value> {
        match self {
            Setting::Format => StorageFormat::parse(key).map(Value::Format),
            Setting::SetLayout => SetLayout::parse(key).map(Value::Set),
            Setting::DiscLayout => DiscLayout::parse(key).map(Value::Disc),
            Setting::DeleteOriginals
            | Setting::SingleCopy
            | Setting::PlaceConverted
            | Setting::Sbi => match key {
                "on" => Some(Value::On(true)),
                "off" => Some(Value::On(false)),
                _ => None,
            },
        }
    }

    /// Whether it is on or off, a checkbox, rather than a choice of several.
    pub fn is_toggle(self) -> bool {
        matches!(
            self,
            Setting::DeleteOriginals | Setting::SingleCopy | Setting::PlaceConverted | Setting::Sbi
        )
    }
}

impl Value {
    /// The key of its select option.
    pub fn key(self) -> &'static str {
        match self {
            Value::Format(f) => f.as_str(),
            Value::On(true) => "on",
            Value::On(false) => "off",
            Value::Disc(l) => l.as_str(),
            Value::Set(l) => l.as_str(),
        }
    }

    /// The value in a sentence, lowercase: "loose folder", "on", "ES-DE".
    pub fn short(self, scope: StorageScope, system: &str) -> &'static str {
        match self {
            Value::Format(StorageFormat::TorrentZip) => "TorrentZip",
            Value::Format(StorageFormat::Loose) => "loose",
            Value::Format(StorageFormat::LooseFolder)
                if scope == StorageScope::PlayLibraries && is_disc_system(system) =>
            {
                "loose files"
            }
            Value::Format(StorageFormat::LooseFolder) => "loose folder",
            Value::Format(StorageFormat::Chd) => "CHD",
            Value::On(true) => "on",
            Value::On(false) => "off",
            Value::Disc(DiscLayout::EsDe) => "ES-DE",
            Value::Disc(DiscLayout::Flat) => "flat",
            Value::Set(SetLayout::NonMerged) => "non-merged",
            Value::Set(SetLayout::Split) => "split",
            Value::Set(SetLayout::Merged) => "merged",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISC: &str = "Redump/Sony - PlayStation";
    const CART: &str = "No-Intro/Nintendo - Game Boy";

    /// A disc System's Source Sets default to loose folders whatever the global format is; its Play Libraries, and
    /// every other System's folders, follow the global format.
    #[test]
    fn a_disc_systems_source_sets_default_to_loose_folders_whatever_the_global_format() {
        let mut policy = StoragePolicy::default();
        policy.source_sets.format = StorageFormat::Loose;
        policy.play_libraries.format = StorageFormat::Loose;
        assert_eq!(
            default_of(&policy, StorageScope::SourceSets, DISC, Setting::Format),
            Some(Value::Format(StorageFormat::LooseFolder))
        );
        assert_eq!(
            default_of(&policy, StorageScope::SourceSets, CART, Setting::Format),
            Some(Value::Format(StorageFormat::Loose))
        );
        assert_eq!(
            default_of(&policy, StorageScope::PlayLibraries, DISC, Setting::Format),
            Some(Value::Format(StorageFormat::Loose))
        );
    }

    /// A setting the System doesn't override is "Your default"; one it overrides with another value differs, says
    /// the default's value, and resets to it; resetting the last override drops the System from the policy.
    #[test]
    fn an_override_differs_from_your_default_naming_it_and_resets_to_it() {
        let mut policy = StoragePolicy::default();
        let scope = StorageScope::SourceSets;
        assert_eq!(
            against(&policy, scope, DISC, Setting::Format),
            Against::Yours
        );
        assert_eq!(
            against_line(Against::Yours, scope, DISC).as_deref(),
            Some("Your default")
        );

        set_own(
            &mut policy,
            scope,
            DISC,
            Setting::Format,
            Some(Value::Format(StorageFormat::TorrentZip)),
        );
        let differs = against(&policy, scope, DISC, Setting::Format);
        assert_eq!(
            differs,
            Against::Differs(Value::Format(StorageFormat::LooseFolder))
        );
        assert_eq!(
            against_line(differs, scope, DISC).as_deref(),
            Some("Differs from your default, loose folder")
        );
        assert_eq!(
            value_of(&policy, scope, DISC, Setting::Format),
            Value::Format(StorageFormat::TorrentZip)
        );

        set_own(&mut policy, scope, DISC, Setting::Format, None);
        assert_eq!(
            against(&policy, scope, DISC, Setting::Format),
            Against::Yours
        );
        assert!(policy.source_sets.systems.is_empty(), "{policy:?}");
    }

    #[test]
    fn finalburn_neos_arcade_system_has_a_set_layout_and_its_console_systems_dont() {
        let fbneo = "FinalBurn Neo/FinalBurn Neo - Arcade Games";
        assert!(is_arcade(fbneo, true));
        assert!(is_arcade("MAME/MAME", true));
        assert!(!is_arcade("FinalBurn Neo/FinalBurn Neo - NES Games", false));
        assert!(!is_arcade("MAME/MAME", false), "a Logiqx DAT named MAME");
    }

    /// Each scope shows the settings that apply to the System: set layout for an arcade System's Source Sets; disc
    /// layout, placing converted games and SBI for a disc System's Play Libraries; single copy for Play Libraries.
    #[test]
    fn each_scope_shows_only_the_settings_that_apply_to_the_system() {
        use Setting::*;
        let (sets, libraries) = (StorageScope::SourceSets, StorageScope::PlayLibraries);
        assert_eq!(settings(sets, CART, false), [Format, DeleteOriginals]);
        assert_eq!(
            settings(sets, "MAME/MAME", true),
            [Format, DeleteOriginals, SetLayout]
        );
        assert_eq!(
            settings(libraries, CART, false),
            [Format, DeleteOriginals, SingleCopy]
        );
        assert_eq!(
            settings(libraries, DISC, false),
            [
                Format,
                DeleteOriginals,
                DiscLayout,
                SingleCopy,
                PlaceConverted,
                Sbi
            ]
        );
    }

    /// SBI has no default, so it carries no default label and its select names none; CHD is a format only a disc
    /// System's Play Libraries can choose, never a default, so choosing it differs from the default format.
    #[test]
    fn sbi_and_chd_exist_per_system_only() {
        let mut policy = StoragePolicy::default();
        let scope = StorageScope::PlayLibraries;
        assert_eq!(
            against(&policy, scope, DISC, Setting::Sbi),
            Against::PerSystem
        );
        assert_eq!(against_line(Against::PerSystem, scope, DISC), None);
        assert_eq!(default_option(&policy, scope, DISC, Setting::Sbi), None);
        set_own(
            &mut policy,
            scope,
            DISC,
            Setting::Sbi,
            Some(Value::On(true)),
        );
        assert_eq!(
            against(&policy, scope, DISC, Setting::Sbi),
            Against::PerSystem
        );
        assert_eq!(
            value_of(&policy, scope, DISC, Setting::Sbi),
            Value::On(true)
        );

        let chd = Value::Format(StorageFormat::Chd);
        assert!(choices(Setting::Format, scope, DISC).contains(&chd));
        assert!(!choices(Setting::Format, scope, CART).contains(&chd));
        assert!(!choices(Setting::Format, StorageScope::SourceSets, DISC).contains(&chd));
        set_own(&mut policy, scope, DISC, Setting::Format, Some(chd));
        assert_eq!(
            against(&policy, scope, DISC, Setting::Format),
            Against::Differs(Value::Format(StorageFormat::TorrentZip))
        );
        assert_eq!(
            default_option(&policy, scope, DISC, Setting::Format).as_deref(),
            Some("Your default: TorrentZip")
        );
    }

    /// Every choice reads back as itself from its key, as a select hands it.
    #[test]
    fn every_choice_reads_back_from_its_key() {
        for scope in [StorageScope::SourceSets, StorageScope::PlayLibraries] {
            for setting in settings(scope, DISC, true) {
                for value in choices(setting, scope, DISC) {
                    assert_eq!(setting.parse(value.key()), Some(value), "{setting:?}");
                }
            }
        }
        assert_eq!(Setting::Format.parse("default"), None);
    }

    /// An override that holds the default's value says so: it is kept for this System, so a later change of the
    /// default won't reach it, and it resets like any override.
    #[test]
    fn an_override_equal_to_the_default_says_it_is_kept_for_this_system() {
        let mut policy = StoragePolicy::default();
        let scope = StorageScope::PlayLibraries;
        set_own(
            &mut policy,
            scope,
            CART,
            Setting::DeleteOriginals,
            Some(Value::On(false)),
        );
        let kept = against(&policy, scope, CART, Setting::DeleteOriginals);
        assert_eq!(kept, Against::Kept);
        assert_eq!(
            against_line(kept, scope, CART).as_deref(),
            Some("Your default's value, kept for this system")
        );
        policy.play_libraries.delete_originals = true;
        let differs = against(&policy, scope, CART, Setting::DeleteOriginals);
        assert_eq!(differs, Against::Differs(Value::On(true)));
        assert_eq!(
            against_line(differs, scope, CART).as_deref(),
            Some("Differs from your default, on")
        );
    }

    /// A saved change names the setting as it reads, its acronyms kept.
    #[test]
    fn a_saved_change_keeps_its_acronyms() {
        assert_eq!(
            saved_line(StorageScope::PlayLibraries, Setting::Sbi, false),
            "Saved put SBI files beside discs for its play libraries."
        );
        assert_eq!(
            saved_line(StorageScope::SourceSets, Setting::Format, true),
            "Reset format to your default for its source sets."
        );
    }

    /// Your changes go onto the policy as the Service has it when you save: a changed default and a reset override
    /// apply, and a System's value set meanwhile on its page stays, as does a default you didn't change.
    #[test]
    fn saving_puts_your_defaults_and_resets_onto_the_policy_as_it_is_now() {
        let scope = StorageScope::PlayLibraries;
        let mut saved = StoragePolicy::default();
        set_own(
            &mut saved,
            scope,
            CART,
            Setting::SingleCopy,
            Some(Value::On(true)),
        );
        set_own(
            &mut saved,
            scope,
            DISC,
            Setting::Format,
            Some(Value::Format(StorageFormat::Chd)),
        );
        let mut draft = saved.clone();
        draft.play_libraries.format = StorageFormat::Loose;
        set_own(&mut draft, scope, CART, Setting::SingleCopy, None);
        assert!(default_changed(&saved, &draft, scope, Setting::Format));
        assert!(!default_changed(
            &saved,
            &draft,
            StorageScope::SourceSets,
            Setting::Format
        ));
        assert_eq!(resets(&saved, &draft, scope, Setting::SingleCopy), [CART]);
        assert!(resets(&saved, &draft, scope, Setting::Format).is_empty());

        let mut now = saved.clone();
        set_own(
            &mut now,
            scope,
            "No-Intro/Nintendo - NES",
            Setting::DeleteOriginals,
            Some(Value::On(true)),
        );
        now.source_sets.delete_originals = true;
        let next = rebase(&saved, &draft, &now);
        assert_eq!(next.play_libraries.format, StorageFormat::Loose);
        assert!(
            next.source_sets.delete_originals,
            "a default you didn't change stays as it is now"
        );
        assert_eq!(own_of(&next, scope, CART, Setting::SingleCopy), None);
        assert!(!next.play_libraries.systems.contains_key(CART));
        assert_eq!(
            own_of(&next, scope, DISC, Setting::Format),
            Some(Value::Format(StorageFormat::Chd))
        );
        assert_eq!(
            own_of(
                &next,
                scope,
                "No-Intro/Nintendo - NES",
                Setting::DeleteOriginals
            ),
            Some(Value::On(true))
        );
    }
}
