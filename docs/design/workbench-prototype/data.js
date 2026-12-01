// Synthetic data for the prototype. System names are DAT names; every game title is invented. No real DAT or ROM
// was read to make this.
// The short code the collapsed panel shows for each system, in the order below. Authored, so no two collide.
const CODES = ["GB", "MD", "PCE", "DISC", "2600", "GBA", "GBC", "NES", "SNES", "N64", "NDS", "VB", "FDS", "MINI", "SMS", "GG", "SG1K", "32X", "5200", "7800",
  "LYNX", "JAG", "SGX", "NGP", "NGPC", "WS", "WSC", "COL", "INTV", "VEC", "ODY2", "CHF", "PSX", "SAT", "DC", "SCD", "PCCD", "3DO", "NGCD", "MAME"];
const SYSTEMS = [
  // provider, name, status, complete, incomplete, missing, library folders
  ["No-Intro", "Nintendo - Game Boy", "repair", 5, 0, 3, 2],
  ["No-Intro", "Sega - Mega Drive - Genesis", "review", 4, 1, 2, 0],
  ["No-Intro", "NEC - PC Engine - TurboGrafx-16", "unusable", 3, 0, 0, 0],
  ["Redump", "Test - Disc Console", "never", 0, 0, 0, 0],
  ["No-Intro", "Atari - 2600", "verified", 6, 0, 0, 5],
  ["No-Intro", "Nintendo - Game Boy Advance", "running", 3412, 12, 208, 2],
  ["No-Intro", "Nintendo - Game Boy Color", "stale", 1498, 0, 41, 1],
  ["No-Intro", "Nintendo - Nintendo Entertainment System", "repair", 2710, 6, 132, 2],
  ["No-Intro", "Nintendo - Super Nintendo Entertainment System", "verified", 3538, 0, 0, 3],
  ["No-Intro", "Nintendo - Nintendo 64", "verified", 1062, 0, 9, 1],
  ["No-Intro", "Nintendo - Nintendo DS", "claims", 6904, 0, 311, 1],
  ["No-Intro", "Nintendo - Virtual Boy", "verified", 28, 0, 0, 1],
  ["No-Intro", "Nintendo - Famicom Disk System", "review", 402, 3, 58, 0],
  ["No-Intro", "Nintendo - Pokemon Mini", "verified", 46, 0, 0, 1],
  ["No-Intro", "Sega - Master System - Mark III", "verified", 628, 0, 4, 1],
  ["No-Intro", "Sega - Game Gear", "verified", 548, 0, 0, 1],
  ["No-Intro", "Sega - SG-1000", "verified", 172, 0, 0, 1],
  ["No-Intro", "Sega - 32X", "verified", 62, 0, 0, 1],
  ["No-Intro", "Atari - 5200", "verified", 118, 0, 0, 1],
  ["No-Intro", "Atari - 7800", "verified", 140, 0, 2, 1],
  ["No-Intro", "Atari - Lynx", "stale", 104, 0, 0, 1],
  ["No-Intro", "Atari - Jaguar", "verified", 94, 0, 0, 1],
  ["No-Intro", "NEC - PC Engine SuperGrafx", "verified", 5, 0, 0, 1],
  ["No-Intro", "SNK - Neo Geo Pocket", "verified", 9, 0, 0, 1],
  ["No-Intro", "SNK - Neo Geo Pocket Color", "verified", 91, 0, 3, 1],
  ["No-Intro", "Bandai - WonderSwan", "verified", 113, 0, 0, 1],
  ["No-Intro", "Bandai - WonderSwan Color", "never", 0, 0, 0, 0],
  ["No-Intro", "Coleco - ColecoVision", "verified", 286, 0, 0, 1],
  ["No-Intro", "Mattel - Intellivision", "verified", 244, 0, 5, 1],
  ["No-Intro", "GCE - Vectrex", "verified", 56, 0, 0, 1],
  ["No-Intro", "Magnavox - Odyssey 2", "verified", 132, 0, 0, 0],
  ["No-Intro", "Fairchild - Channel F", "verified", 34, 0, 0, 0],
  ["Redump", "Sony - PlayStation", "running", 2861, 44, 7420, 1],
  ["Redump", "Sega - Saturn", "review", 610, 9, 2204, 1],
  ["Redump", "Sega - Dreamcast", "verified", 412, 0, 1109, 1],
  ["Redump", "Sega - Mega CD - Sega CD", "verified", 188, 0, 402, 1],
  ["Redump", "NEC - PC Engine CD - TurboGrafx-CD", "stale", 96, 2, 371, 0],
  ["Redump", "Panasonic - 3DO Interactive Multiplayer", "never", 0, 0, 0, 0],
  ["Redump", "SNK - Neo Geo CD", "verified", 97, 0, 61, 1],
  ["MAME", "MAME 0.271", "review", 9120, 212, 30484, 1],
].map(([provider, name, status, c, i, m, folders], at) => ({ provider, name, status, c, i, m, folders, code: CODES[at] }));

// The source set statuses, in the order the panel lists them: what waits on you first.
const STATUS = {
  running: { label: "Running", tone: "active", icon: "loader", group: "Running" },
  unusable: { label: "Folder unusable", tone: "failed", icon: "squareX", group: "Waiting on you" },
  repair: { label: "Repair open", tone: "review", icon: "wrench", group: "Waiting on you" },
  review: { label: "Needs review", tone: "review", icon: "triangle", group: "Waiting on you" },
  stale: { label: "Stale", tone: "review", icon: "clock", group: "Waiting on you" },
  claims: { label: "On claims", tone: "review", icon: "help", group: "Waiting on you" },
  never: { label: "Never audited", tone: "neutral", icon: "circleMinus", group: "Not started" },
  verified: { label: "Verified", tone: "good", icon: "shield", group: "Verified" },
};
const STATUS_ORDER = Object.keys(STATUS);

// The one system with authored detail.
const GAME_BOY = {
  games: [
    ["Pocket Ranger (Japan)", "complete", "Matched", "", "In your source set"],
    ["Tile Tumbler (World)", "complete", "Misnamed", "Repair #1 renames it", "In your source set"],
    ["Moss Garden (Europe) (En,Fr,De)", "complete", "Matched", "", "In your source set"],
    ["Signal Tower (USA) (Rev 1)", "complete", "Matched", "", "In your source set"],
    ["Signal Tower (USA)", "complete", "Matched", "", "In your source set"],
    ["Deep Current (Japan)", "missing", "Mismatched", "Repair #1 sets its file aside", ""],
    ["Lantern Keep (USA, Europe)", "missing", "", "In ingest folder drop: fills it", ""],
    ["Harbor Lights (Europe)", "missing", "", "No source", ""],
  ],
  repair: [
    ["repack", "Pocket Ranger (Japan).zip", "Pocket Ranger (Japan).zip", "ZIP to TorrentZip"],
    ["rename", "Tile Tumbler (W) [!].zip", "Tile Tumbler (World).zip", "The DAT's name"],
    ["repack", "Moss Garden (Europe) (En,Fr,De).zip", "Moss Garden (Europe) (En,Fr,De).zip", "ZIP to TorrentZip"],
    ["repack", "Signal Tower (USA) (Rev 1).zip", "Signal Tower (USA) (Rev 1).zip", "ZIP to TorrentZip"],
    ["repack", "Signal Tower (USA).zip", "Signal Tower (USA).zip", "ZIP to TorrentZip"],
    ["aside", "Deep Current (Japan).zip", "kept files", "Mismatched: matches no ROM"],
    ["aside", "readme.txt", "kept files", "No game needs it"],
  ],
  groups: [
    ["pocket ranger", "chosen", "Pocket Ranger (Japan)", 1, "complete", "Only version"],
    ["tile tumbler", "chosen", "Tile Tumbler (World)", 1, "complete", "Only version"],
    ["moss garden", "chosen", "Moss Garden (Europe) (En,Fr,De)", 1, "complete", "Only version"],
    ["signal tower", "chosen", "Signal Tower (USA) (Rev 1)", 2, "complete", "Newest revision"],
    ["deep current", "chosen", "Deep Current (Japan)", 1, "missing", "Only version"],
    ["lantern keep", "chosen", "Lantern Keep (USA, Europe)", 1, "missing", "Only version"],
    ["harbor lights", "chosen", "Harbor Lights (Europe)", 1, "missing", "Only version"],
    ["tide chart", "leftout", "Tide Chart (USA) (Demo)", 1, "missing", "Demos, kiosks and samples"],
  ],
  folders: [
    ["play: game-boy", "plan", "Build plan #3 waits for you", "Writes 5 games", "Not built yet"],
    ["play: game-boy-built", "current", "Current", "5 games · 1.1 MiB", "Built 2026-11-30 03:52 UTC"],
  ],
};

// Invented titles for every other system's lists.
const TITLE_A = ["Amber", "Brass", "Cinder", "Drift", "Ember", "Fable", "Glass", "Hollow", "Iron", "Juniper", "Kite", "Lumen", "Marrow", "Nettle", "Opal", "Pewter", "Quill", "Rook", "Salt", "Tin", "Umber", "Vesper", "Willow", "Yarrow"];
const TITLE_B = ["Harbor", "Circuit", "Garden", "Courier", "Orchard", "Relay", "Lantern", "Quarry", "Signal", "Tower", "Market", "Glider", "Patrol", "Engine", "Atlas", "Voyage", "Canyon", "Kingdom", "Derby", "Foundry"];
const REGIONS = ["(USA)", "(Europe)", "(Japan)", "(World)", "(USA, Europe)", "(Europe) (En,Fr,De)", "(Japan) (Rev 1)", "(USA) (Rev 1)"];
