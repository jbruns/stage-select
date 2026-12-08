# chd-rs

Stage Select's CHD reader (`crates/chd/`, ADR 0035) expands each hunk with the codecs of
[chd-rs](https://github.com/SnowflakePowered/chd-rs), the `chd` crate, pinned at `=0.4.0` with its default features
off. The header, the hunk map, the CRCs and the SHA-1s are Stage Select's own; only the codecs are chd-rs's.

chd-rs is published under the BSD 3-Clause License, `LICENSE.md` here, copied unchanged from its repository at the
`v0.4.0` release. The image ships it as `/ui/licences/chd-rs.txt` for the workbench's About page.
