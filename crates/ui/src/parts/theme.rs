//! Light and dark themes. The page follows the system's setting through `prefers-color-scheme`; `ThemeToggle`
//! overrides it, and the override is remembered in local storage. `assets/boot.js` applies a remembered override
//! before the workbench loads, so the page doesn't flash the other theme.

use std::fmt;
use std::str::FromStr;

use codee::string::FromToStringCodec;
use leptos::prelude::*;
use leptos_use::storage::use_local_storage;

use super::icon::{Glyph, IconButton};

/// The local storage key holding your theme; `assets/boot.js` reads it too.
pub const THEME_KEY: &str = "stage-select.theme";

/// The theme you chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    /// The choice the toggle moves to next.
    pub fn next(self) -> Self {
        match self {
            ThemeChoice::System => ThemeChoice::Light,
            ThemeChoice::Light => ThemeChoice::Dark,
            ThemeChoice::Dark => ThemeChoice::System,
        }
    }

    /// The root element's `data-theme`, or `None` to follow the system.
    pub fn attribute(self) -> Option<&'static str> {
        match self {
            ThemeChoice::System => None,
            ThemeChoice::Light => Some("light"),
            ThemeChoice::Dark => Some("dark"),
        }
    }

    pub fn glyph(self) -> Glyph {
        match self {
            ThemeChoice::System => Glyph::Monitor,
            ThemeChoice::Light => Glyph::Sun,
            ThemeChoice::Dark => Glyph::Moon,
        }
    }

    /// The toggle's tooltip: the theme now, and what choosing it again does.
    pub fn label(self) -> String {
        let now = match self {
            ThemeChoice::System => "Theme follows your system",
            ThemeChoice::Light => "Light theme",
            ThemeChoice::Dark => "Dark theme",
        };
        let next = match self.next() {
            ThemeChoice::System => "follow your system",
            ThemeChoice::Light => "use the light theme",
            ThemeChoice::Dark => "use the dark theme",
        };
        format!("{now}. Choose to {next}")
    }
}

impl fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.attribute().unwrap_or("system"))
    }
}

impl FromStr for ThemeChoice {
    type Err = ();

    /// Anything unknown follows the system.
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        })
    }
}

/// The top bar's theme button: system, then light, then dark.
#[component]
pub fn ThemeToggle() -> impl IntoView {
    let (choice, set_choice, _) = use_local_storage::<ThemeChoice, FromToStringCodec>(THEME_KEY);
    Effect::new(move || {
        let Some(root) = document().document_element() else {
            return;
        };
        let _ = match choice.get().attribute() {
            Some(theme) => root.set_attribute("data-theme", theme),
            None => root.remove_attribute("data-theme"),
        };
    });
    move || {
        let now = choice.get();
        view! {
            <IconButton
                glyph=now.glyph()
                label=now.label()
                on_click=move |_| set_choice.set(choice.get_untracked().next())
            />
        }
    }
}

/// An sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// `#rrggbb` or `#rgb`.
    pub fn parse(hex: &str) -> Option<Rgb> {
        let h = hex.trim().strip_prefix('#')?;
        let digit = |s: &str| u8::from_str_radix(s, 16).ok();
        match h.len() {
            6 => Some(Rgb(digit(&h[0..2])?, digit(&h[2..4])?, digit(&h[4..6])?)),
            3 => {
                let one = |i: usize| digit(&h[i..=i]).map(|d| d * 17);
                Some(Rgb(one(0)?, one(1)?, one(2)?))
            }
            _ => None,
        }
    }

    /// Relative luminance, as WCAG 2 defines it.
    pub fn luminance(self) -> f64 {
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.0) + 0.7152 * channel(self.1) + 0.0722 * channel(self.2)
    }
}

/// WCAG 2's contrast ratio between two colours, from 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::parts::status::Tone;

    #[test]
    fn the_toggle_cycles_through_every_choice_and_remembers_it_as_text() {
        let mut c = ThemeChoice::System;
        for _ in 0..3 {
            assert_eq!(c.to_string().parse::<ThemeChoice>(), Ok(c));
            c = c.next();
        }
        assert_eq!(c, ThemeChoice::System);
        assert_eq!("".parse::<ThemeChoice>(), Ok(ThemeChoice::System));
        assert_eq!(ThemeChoice::System.attribute(), None);
        assert_eq!(ThemeChoice::Dark.attribute(), Some("dark"));
    }

    #[test]
    fn contrast_matches_wcag() {
        let black = Rgb(0, 0, 0);
        let white = Rgb::parse("#fff").unwrap();
        assert!((contrast(black, white) - 21.0).abs() < 1e-9);
        assert!((contrast(white, white) - 1.0).abs() < 1e-9);
        // WCAG's own example: #767676 on white is just over 4.5.
        let grey = Rgb::parse("#767676").unwrap();
        assert!((contrast(grey, white) - 4.54).abs() < 0.01);
    }

    /// Every custom property the tokens and the workbench's stylesheet declare, the stylesheet's winning.
    fn properties() -> HashMap<String, String> {
        let tokens = include_str!("../../assets/stage-select-tokens.css");
        let main = include_str!("../../style/main.css");
        let mut map = HashMap::new();
        for css in [tokens, main] {
            let mut css = css.to_string();
            while let Some(start) = css.find("/*") {
                let end = css[start..].find("*/").expect("comments close") + start + 2;
                css.replace_range(start..end, "");
            }
            for decl in css.split([';', '{', '}']) {
                if let Some((name, value)) = decl.trim().split_once(':')
                    && let Some(name) = name.trim().strip_prefix("--")
                {
                    map.insert(format!("--{name}"), value.trim().to_string());
                }
            }
        }
        map
    }

    /// The colour `name` has in the light (`dark == false`) or dark theme.
    fn resolve(map: &HashMap<String, String>, value: &str, dark: bool) -> Rgb {
        let value = value.trim();
        if let Some(inner) = value
            .strip_prefix("light-dark(")
            .and_then(|v| v.strip_suffix(')'))
        {
            let mut depth = 0;
            let split = inner
                .char_indices()
                .find(|(_, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        ',' if depth == 0 => return true,
                        _ => {}
                    }
                    false
                })
                .map(|(i, _)| i)
                .expect("light-dark has two values");
            let (light, rest) = inner.split_at(split);
            return resolve(map, if dark { &rest[1..] } else { light }, dark);
        }
        if let Some(name) = value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
            let next = map
                .get(name.trim())
                .unwrap_or_else(|| panic!("{name} is declared"));
            return resolve(map, next, dark);
        }
        Rgb::parse(value).unwrap_or_else(|| panic!("{value} is a hex colour"))
    }

    /// Every surface a row can show: the canvas and surface it sits on, and the hovered and checked surfaces, each
    /// checked on its own. No other state changes a row's surface.
    const LIST_SURFACES: [&str; 4] = [
        "--color-canvas",
        "--color-surface",
        "--color-hover",
        "--color-checked",
    ];

    /// Status colours are text as well as icons, so they meet text contrast (4.5:1), above the 3:1 icons need, on
    /// every background a list shows them on, in both themes.
    #[test]
    fn status_and_text_colours_meet_contrast_in_both_themes() {
        let map = properties();
        let get = |name: &str, dark: bool| resolve(&map, &map[name], dark);
        let mut foregrounds: Vec<&str> = Tone::ALL.iter().map(|t| t.token()).collect();
        foregrounds.extend(["--color-text", "--color-text-secondary", "--color-action"]);
        for dark in [false, true] {
            for bg in LIST_SURFACES {
                for fg in &foregrounds {
                    let ratio = contrast(get(fg, dark), get(bg, dark));
                    assert!(
                        ratio >= 4.5,
                        "{fg} on {bg} is {ratio:.2}:1 in the {} theme",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    /// The marks that tell the other states apart (the cursor's brackets, the open and current edges, the focus
    /// outline, and the ring a checked row shows under the pointer) meet the 3:1 a control's edge needs on every
    /// surface a row can show, in both themes.
    #[test]
    fn state_marks_meet_non_text_contrast_in_both_themes() {
        let map = properties();
        let get = |name: &str, dark: bool| resolve(&map, &map[name], dark);
        for dark in [false, true] {
            for bg in LIST_SURFACES {
                for mark in [
                    "--color-cursor",
                    "--color-open-edge",
                    "--color-current-edge",
                    "--color-focus",
                    "--color-control-border",
                ] {
                    let ratio = contrast(get(mark, dark), get(bg, dark));
                    assert!(
                        ratio >= 3.0,
                        "{mark} on {bg} is {ratio:.2}:1 in the {} theme",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    /// The shell's surfaces, navy in both themes: the top bar and the panel (night), a system at rest (deck) and
    /// under the pointer or pressed (deck raised).
    const SHELL_SURFACES: [&str; 3] = ["--shell-night", "--shell-deck", "--shell-deck-raised"];

    /// The shell's text, its secondary text, its status tones and the badges' sky meet text contrast (4.5:1) on
    /// every shell surface, in both themes: a tone on the shell is its light-on-dark value, never the light theme's.
    #[test]
    fn shell_text_and_tones_meet_contrast_in_both_themes() {
        let map = properties();
        let get = |name: &str, dark: bool| resolve(&map, &map[name], dark);
        for dark in [false, true] {
            for bg in SHELL_SURFACES {
                for fg in [
                    "--shell-text",
                    "--shell-dim",
                    "--shell-on-fill",
                    "--shell-cursor",
                    "--shell-good",
                    "--shell-review",
                    "--shell-failed",
                    "--shell-active",
                    "--shell-neutral",
                ] {
                    let ratio = contrast(get(fg, dark), get(bg, dark));
                    assert!(
                        ratio >= 4.5,
                        "{fg} on {bg} is {ratio:.2}:1 in the {} theme",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    /// The shell's state marks meet the 3:1 a control's edge needs: the sky brackets, focus ring and pressed
    /// underline on every shell surface, and the cobalt of the open system's border and the meter's complete
    /// segments on the night and on a system at rest.
    #[test]
    fn shell_state_marks_meet_non_text_contrast_in_both_themes() {
        let map = properties();
        let get = |name: &str, dark: bool| resolve(&map, &map[name], dark);
        let marks = [
            ("--shell-cursor", &SHELL_SURFACES[..]),
            ("--shell-cobalt", &SHELL_SURFACES[..2]),
        ];
        for dark in [false, true] {
            for (mark, surfaces) in marks {
                for bg in surfaces {
                    let ratio = contrast(get(mark, dark), get(bg, dark));
                    assert!(
                        ratio >= 3.0,
                        "{mark} on {bg} is {ratio:.2}:1 in the {} theme",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    /// The shell is navy in both themes: its surfaces stay dark whatever the work area does.
    #[test]
    fn the_shell_is_navy_in_both_themes() {
        let map = properties();
        for dark in [false, true] {
            for bg in SHELL_SURFACES {
                let colour = resolve(&map, &map[bg], dark);
                assert!(
                    colour.luminance() < 0.05,
                    "{bg} is {colour:?} in the {} theme",
                    if dark { "dark" } else { "light" }
                );
            }
        }
    }

    /// The declarations of the stylesheet's rule for `selector`.
    fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
        let start = css
            .find(&format!("\n{selector} {{"))
            .unwrap_or_else(|| panic!("{selector} has a rule"));
        let body = &css[start..];
        &body[body.find('{').unwrap() + 1..body.find('}').unwrap()]
    }

    /// A primary button's label meets 4.5:1 on its fill, and under the pointer it moves to the fill's hover step,
    /// which it meets too: it stays the same button rather than turning to the text colour.
    #[test]
    fn a_primary_button_keeps_its_hue_and_label_under_the_pointer() {
        let map = properties();
        let main = include_str!("../../style/main.css");
        let background = |selector: &str| {
            rule(main, selector)
                .split(';')
                .find_map(|d| d.trim().strip_prefix("background:"))
                .unwrap_or_else(|| panic!("{selector} sets a background"))
                .trim()
                .to_string()
        };
        for dark in [false, true] {
            let label = resolve(&map, "var(--color-on-action)", dark);
            for (selector, token) in [
                ("button.primary", "--color-action-fill"),
                ("button.primary:hover", "--color-action-fill-hover"),
            ] {
                let fill = resolve(&map, &background(selector), dark);
                assert_eq!(
                    fill,
                    resolve(&map, &map[token], dark),
                    "{selector} is {token}"
                );
                let ratio = contrast(label, fill);
                assert!(
                    ratio >= 4.5,
                    "{selector}'s label is {ratio:.2}:1 in the {} theme",
                    if dark { "dark" } else { "light" }
                );
            }
        }
    }

    /// `DESIGN.md`'s front matter: the YAML between its first two `---` lines.
    fn design() -> &'static str {
        let design = include_str!("../../../../DESIGN.md");
        let front = design
            .strip_prefix("---\n")
            .expect("DESIGN.md opens with front matter");
        &front[..front.find("\n---\n").expect("its front matter closes")]
    }

    /// The `key: value` lines of `block`, a top-level key of `DESIGN.md`'s front matter, quotes dropped. A nested
    /// entry's lines come under its name, as `display.fontSize`. It reads the front matter as `DESIGN.md` writes it:
    /// top-level keys unindented, their entries two spaces in, a nested entry's lines four, and `#` comments.
    fn entries(block: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let mut inside = false;
        let mut entry = String::new();
        for line in design().lines() {
            if !line.starts_with(' ') {
                inside = line == format!("{block}:");
                continue;
            }
            let trimmed = line.trim();
            if !inside || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, value)) = trimmed.split_once(':') else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            if line.starts_with("    ") {
                map.insert(format!("{entry}.{key}"), value.to_string());
            } else if value.is_empty() {
                entry = key.to_string();
            } else {
                map.insert(key.to_string(), value.to_string());
            }
        }
        map
    }

    /// Every colour `DESIGN.md` names is the colour its token has in the shipped tokens: each work-area colour in
    /// the light theme, its `-dark` form in the dark theme, and each shell colour in both themes but the night,
    /// which the dark theme deepens.
    #[test]
    fn the_tokens_are_the_colours_design_md_names() {
        let map = properties();
        let colours = entries("colors");
        let work = [
            ("canvas", "--color-canvas"),
            ("surface", "--color-surface"),
            ("subtle", "--color-surface-subtle"),
            ("text", "--color-text"),
            ("dim", "--color-text-secondary"),
            ("line", "--color-divider"),
            ("control", "--color-control-border"),
            ("action", "--color-action"),
            ("action-fill", "--color-action-fill"),
            ("action-hover", "--color-action-fill-hover"),
            ("hover", "--color-hover"),
            ("checked", "--color-checked"),
            ("cursor", "--color-cursor"),
            ("good", "--tone-good"),
            ("review", "--tone-review"),
            ("failed", "--tone-failed"),
            ("active", "--tone-active"),
            ("neutral", "--tone-neutral"),
        ];
        let shell = [
            ("deck", "--shell-deck"),
            ("deck-raised", "--shell-deck-raised"),
            ("cell-line", "--shell-cell-line"),
            ("cobalt", "--shell-cobalt"),
            ("sky", "--shell-cursor"),
            ("yellow", "--shell-marker"),
            ("shell-text", "--shell-text"),
            ("shell-dim", "--shell-dim"),
            ("shell-line", "--shell-line"),
            // White on a fill: the shell's and the primary button's label alike.
            ("on-fill", "--shell-on-fill"),
            ("on-fill", "--color-on-action"),
            ("shell-good", "--shell-good"),
            ("shell-review", "--shell-review"),
            ("shell-failed", "--shell-failed"),
            ("shell-active", "--shell-active"),
            ("shell-neutral", "--shell-neutral"),
        ];
        let mut expected: Vec<(String, &str, bool)> = Vec::new();
        for (name, token) in work {
            expected.push((name.to_string(), token, false));
            expected.push((format!("{name}-dark"), token, true));
        }
        for (name, token) in shell {
            expected.push((name.to_string(), token, false));
            expected.push((name.to_string(), token, true));
        }
        expected.push(("night".into(), "--shell-night", false));
        expected.push(("night-dark".into(), "--shell-night", true));
        for (name, token, dark) in expected {
            let design = colours
                .get(&name)
                .unwrap_or_else(|| panic!("DESIGN.md names {name}"));
            let design = Rgb::parse(design).unwrap_or_else(|| panic!("{name} is a hex colour"));
            let shipped = resolve(&map, &map[token], dark);
            assert_eq!(
                shipped,
                design,
                "{token} in the {} theme is DESIGN.md's {name}",
                if dark { "dark" } else { "light" }
            );
        }
    }

    /// The type steps the tokens ship are `DESIGN.md`'s, in rem of 16px: a page's title its display, a pane's its
    /// headline, the body its body, and the meta line its label.
    #[test]
    fn the_type_steps_are_design_mds() {
        let map = properties();
        let type_steps = entries("typography");
        let px = |rem: &str| -> f64 {
            16.0 * rem
                .strip_suffix("rem")
                .and_then(|n| n.parse::<f64>().ok())
                .unwrap_or_else(|| panic!("{rem} is in rem"))
        };
        for (step, size, line) in [
            ("display", "--type-page", "--line-page"),
            ("headline", "--type-section", "--line-section"),
            ("body", "--type-body", "--line-body"),
            ("label", "--type-meta", "--line-meta"),
        ] {
            for (key, token) in [("fontSize", size), ("lineHeight", line)] {
                let design = &type_steps[&format!("{step}.{key}")];
                assert_eq!(
                    format!("{}px", px(&map[token])),
                    *design,
                    "{token} is DESIGN.md's {step} {key}"
                );
            }
        }
    }
}
