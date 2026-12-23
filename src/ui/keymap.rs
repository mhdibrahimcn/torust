//! Help sheet groups, footer hints and the help card layout (ports
//! ui/keymap.ts and ui/helpLayout.ts).
use super::state::{DownloadFocus, Region, Section, SeedFocus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hint {
    pub keys: &'static str,
    pub label: &'static str,
}

const fn h(keys: &'static str, label: &'static str) -> Hint {
    Hint { keys, label }
}

pub struct HelpGroup {
    pub title: &'static str,
    pub hints: &'static [Hint],
}

pub const HELP_GROUPS: [HelpGroup; 4] = [
    HelpGroup {
        title: "Navigate",
        hints: &[
            h("↑↓←→ / hjkl", "Navigate panes and lists"),
            h("↵", "Open"),
            h("tab", "Switch pane"),
            h("esc", "Back"),
            h("o", "Default download folder"),
            h("t", "Extra trackers"),
            h("q", "Quit"),
        ],
    },
    HelpGroup {
        title: "Search",
        hints: &[
            h("/", "Edit search"),
            h("f", "Filter list"),
            h("␣", "Mark for batch"),
            h("d", "Download (shift+d: folder)"),
            h("s", "Sort results"),
            h("z", "Hide dead torrents"),
            h("y", "Copy magnet"),
            h("↵", "Open details"),
            h("e", "Export as .torrent"),
            h("m", "Paste magnet or .torrent"),
        ],
    },
    HelpGroup {
        title: "Downloads",
        hints: &[
            h("p", "Pause/resume"),
            h("c", "Cancel or remove (shift+c: all)"),
            h("f", "Retry failed"),
            h("d", "Download again"),
            h("e", "Open folder"),
            h("s", "Export torrent file"),
        ],
    },
    HelpGroup {
        title: "Seeding",
        hints: &[h("p", "Pause/resume"), h("c", "Remove (shift+c: all)"), h("e", "Open folder")],
    },
];

const NAVIGATE: Hint = h("↑↓←→", "Move");
const ALWAYS: Hint = h("?", "Keys");
const SWITCH: Hint = h("tab", "Switch");
const FOLDER: Hint = h("e", "Folder");
const TORRENT: Hint = h("s", "Export");
const EXPORT: Hint = h("e", "Export");

pub fn footer_hints(
    region: Region,
    section: Section,
    download_focus: Option<DownloadFocus>,
    seed_focus: Option<SeedFocus>,
    detail: bool,
) -> Vec<Hint> {
    if region == Region::Sidebar {
        return vec![NAVIGATE, h("↵", crate::i18n::tr("Open")), SWITCH, ALWAYS, h("q", crate::i18n::tr("Quit"))];
    }
    match section {
        Section::Seeding => {
            let label = match seed_focus {
                Some(SeedFocus::Seeding) => crate::i18n::tr("Pause"),
                Some(SeedFocus::Missing) => crate::i18n::tr("Retry"),
                _ => crate::i18n::tr("Resume"),
            };
            vec![h("p", label), h("c", crate::i18n::tr("Remove from list")), FOLDER, SWITCH, ALWAYS]
        }
        Section::Downloads => match download_focus {
            Some(DownloadFocus::Paused) => vec![h("p", crate::i18n::tr("Resume")), h("c", crate::i18n::tr("Cancel")), FOLDER, TORRENT, SWITCH, ALWAYS],
            Some(DownloadFocus::Failed) => vec![h("f", crate::i18n::tr("Retry")), h("c", crate::i18n::tr("Remove")), FOLDER, TORRENT, SWITCH, ALWAYS],
            Some(DownloadFocus::Recent) => {
                vec![h("d", crate::i18n::tr("Redownload")), h("c", crate::i18n::tr("Remove from list")), FOLDER, TORRENT, SWITCH, ALWAYS]
            }
            _ => vec![h("p", crate::i18n::tr("Pause")), h("c", crate::i18n::tr("Cancel")), FOLDER, TORRENT, SWITCH, ALWAYS],
        },
        _ => vec![
            NAVIGATE,
            h("d", crate::i18n::tr("Download")),
            h("y", crate::i18n::tr("Copy")),
            if detail { EXPORT } else { h("s", crate::i18n::tr("Sort")) },
            h("/", crate::i18n::tr("Search")),
            h("f", crate::i18n::tr("Filter")),
            SWITCH,
            ALWAYS,
        ],
    }
}

// --- help layout -----------------------------------------------------------
pub const KEY_GAP: usize = 2;
pub const COL_GAP: usize = 2;
pub const FRAME: usize = 4;

fn w(s: &str) -> usize {
    s.chars().count()
}

pub fn key_w(gi: usize) -> usize {
    HELP_GROUPS[gi].hints.iter().map(|h| w(h.keys)).max().unwrap_or(0) + KEY_GAP
}
fn col_w(gi: usize) -> usize {
    key_w(gi) + HELP_GROUPS[gi].hints.iter().map(|h| w(h.label)).max().unwrap_or(0)
}
fn rows_per_group(gi: usize) -> usize {
    HELP_GROUPS[gi].hints.len() + 1
}

#[derive(Debug, Clone)]
pub struct HelpLayout {
    pub layout: Vec<Vec<usize>>,
    pub col_widths: Vec<usize>,
    pub width: usize,
    pub grid_h: usize,
}

fn measured() -> Vec<HelpLayout> {
    let layouts: Vec<Vec<Vec<usize>>> = vec![
        vec![vec![0], vec![1], vec![2], vec![3]],
        vec![vec![0], vec![1, 3], vec![2]],
        vec![vec![0, 1], vec![2, 3]],
        vec![vec![0, 1, 2, 3]],
    ];
    layouts
        .into_iter()
        .map(|layout| {
            let col_widths: Vec<usize> = layout.iter().map(|c| c.iter().map(|g| col_w(*g)).max().unwrap_or(0)).collect();
            let width = col_widths.iter().sum::<usize>() + (layout.len() - 1) * COL_GAP + FRAME;
            let grid_h = layout
                .iter()
                .map(|c| c.iter().map(|g| rows_per_group(*g)).sum::<usize>() + c.len() - 1)
                .max()
                .unwrap_or(0);
            HelpLayout { layout, col_widths, width, grid_h }
        })
        .collect()
}

pub fn pick_layout(cols: usize) -> HelpLayout {
    let all = measured();
    all.iter().find(|m| m.width + 2 <= cols).cloned().unwrap_or_else(|| all.last().unwrap().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_shrink_with_width() {
        assert_eq!(pick_layout(200).layout.len(), 4);
        assert_eq!(pick_layout(20).layout.len(), 1);
        let hints = footer_hints(Region::Content, Section::All, None, None, false);
        assert_eq!(hints[1].keys, "d");
        let dl = footer_hints(Region::Content, Section::Downloads, Some(DownloadFocus::Recent), None, false);
        assert_eq!(dl[0].label, "Redownload");
    }
}
