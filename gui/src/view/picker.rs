//! "Choose files": a torrent's file list with checkboxes and sizes, the
//! folder it saves to and the free space there, before anything downloads.
use super::*;
use iced::widget::column;
use torust::types::PreviewFile;

/// Dialog width (fits the 960 px minimum window with the sidebar folded).
const W: f32 = 620.0;
/// Indent per folder level in the tree.
const INDENT: f32 = 18.0;
/// The size column.
const SIZE_W: f32 = 76.0;
/// The chevron slot before a folder's checkbox (kept on file rows too).
const CARET_W: f32 = 18.0;
/// One tree row (a 19 px name line + 6 px padding above and below), and the gap between rows.
const ROW_H: f32 = 31.0;
const ROW_GAP: f32 = 1.0;
/// The tree's inner padding above and below the rows.
const TREE_PAD: f32 = 6.0;

/// The tallest tree that shows only whole rows in `max_h`.
fn snap_rows(max_h: f32) -> f32 {
    let rows = ((max_h - 2.0 * TREE_PAD + ROW_GAP) / (ROW_H + ROW_GAP)).floor().max(1.0);
    rows * (ROW_H + ROW_GAP) - ROW_GAP + 2.0 * TREE_PAD
}

/// Height left for the file tree in a window `win_h` tall: the rest of the
/// dialog (header, toolbar, folder card, footer, margins) takes about this.
fn tree_height(win_h: f32, extra: f32) -> f32 {
    (win_h - 372.0 - extra).clamp(96.0, 440.0)
}

pub fn picker_dialog<'a>(s: &'a State, p: &'a Picker, win_h: f32) -> El<'a> {
    let name = p.preview().map(|pv| pv.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| p.label.clone());
    let header = row![
        dialog_head(torust::i18n::tr("Choose files"), ell(crate::links::display_safe(&name), 13.0, TEXT3, INTER)),
        icon_button(Icon::X, Message::PickerCancel, false),
    ]
    .spacing(16)
    .align_y(Alignment::Start);

    let offers_default = p.dir != s.prefs.download_dir && p.dir_check == DirCheck::Ok;
    let existing = p.preview().and_then(|pv| pv.existing.clone()).filter(|e| !matches!(e.as_str(), "failed" | "seeding" | "seed-paused" | "seed-missing" | "completed"));
    let extra = (if offers_default { 30.0 } else { 0.0 })
        + (if existing.is_some() { 26.0 } else { 0.0 })
        + (if p.only_files().is_some() { 40.0 } else { 0.0 }); // the hint, up to two lines

    let mut col = Column::new().spacing(16).push(header);
    col = col.push(match &p.stage {
        PickStage::Loading => loading_body(s, p),
        PickStage::Failed(e) => failed_body(p, e),
        PickStage::Ready(pv) => tree_body(p, pv, tree_height(win_h, extra)),
    });
    if let Some(st) = existing {
        col = col.push(
            row![
                icon_w(Icon::Alert, 14.0, TEXT2, 2.0),
                ell(torust::i18n::trf("Already in your list ({st}). Its folder and files stay as they are.", &[&st]), 13.0, TEXT2, INTER)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    col = col.push(folder_card(s, p, offers_default));
    col = col.push(footer(s, p));
    container(col).padding(24).width(W).style(theme::modal).into()
}

/// A small plain spinner (the loading state and the folder check).
pub fn spinner<'a>(phase: f32, d: f32, color: Color) -> El<'a> {
    canvas(crate::graph::Spinner { phase, color, width: (d / 9.0).max(1.8) }).width(d).height(d).into()
}

/// Grey placeholders where the file rows will be: (indented, name width in %).
const SKELETON: [(bool, u16); 5] = [(false, 46), (true, 58), (true, 40), (true, 50), (true, 34)];

/// `phase`: the shine's position (None = still, motion off).
pub fn skeleton<'a>(phase: Option<f32>) -> El<'a> {
    let bar = |w: Length, h: f32| canvas(crate::graph::Skeleton { phase }).width(w).height(h);
    let rows = SKELETON.iter().map(|&(sub, pct)| {
        El::from(
            row![
                space().width(if sub { INDENT + 18.0 } else { 0.0 }),
                container(space()).width(18).height(18).style(theme::skeleton_box),
                row![bar(Length::FillPortion(pct), 10.0), space().width(Length::FillPortion(100 - pct))].width(FILL),
                bar(Length::Fixed(52.0), 10.0),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
    });
    container(Column::with_children(rows).spacing(16)).padding([14, 16]).width(FILL).style(theme::well(R_MD)).into()
}

fn loading_body<'a>(s: &'a State, p: &'a Picker) -> El<'a> {
    let what = match (&p.source, p.sent) {
        (_, false) => torust::i18n::tr("Waiting for the torrent engine to start…"),
        (PickSource::File(_), _) => torust::i18n::tr("Reading the .torrent file…"),
        (PickSource::Link(_), _) => torust::i18n::tr("Downloading the .torrent file…"),
        (PickSource::Result(r), _) if r.magnet.is_empty() => torust::i18n::tr("Downloading the .torrent file…"),
        _ => torust::i18n::tr("Getting the file list from peers…"),
    };
    let hint = if p.slow {
        torust::i18n::tr("Still looking for peers. Magnets with few seeds can take a minute.")
    } else if p.source.has_magnet() {
        torust::i18n::tr("Nothing downloads until you pick the files.")
    } else {
        torust::i18n::tr("Nothing downloads until you confirm.")
    };
    let status = row![
        spinner(p.phase, 22.0, TEXT2),
        column![t(what, 14.0, TEXT), t(hint, 13.0, if p.slow { TEXT2 } else { TEXT3 })].spacing(4).width(FILL),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let mut c = column![status].spacing(14);
    if p.slow && p.source.has_magnet() {
        let can = p.dir_check == DirCheck::Ok && s.engine != EngineState::Demo;
        c = c.push(
            row![
                pill_sm(Some(Icon::Down), torust::i18n::tr("Add without choosing"), can.then_some(Message::PickerAddAll), theme::tonal, TEXT),
                t(torust::i18n::tr("Downloads every file"), 13.0, TEXT3)
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    let phase = s.motion().then(|| crate::motion::shimmer(s.now.saturating_duration_since(p.since).as_secs_f32()));
    c.push(skeleton(phase)).padding([4, 2]).into()
}

fn failed_body<'a>(p: &'a Picker, e: &'a str) -> El<'a> {
    let mut actions = row![pill_sm(Some(Icon::Refresh), torust::i18n::tr("Try again"), Some(Message::PickerRetry), theme::tonal, TEXT)].spacing(8).align_y(Alignment::Center);
    if p.source.has_magnet() {
        let can = p.dir_check == DirCheck::Ok;
        actions = actions.push(pill_sm(None, torust::i18n::tr("Add without choosing"), can.then_some(Message::PickerAddAll), theme::ghost, TEXT2));
    }
    container(
        column![
            row![icon_w(Icon::Alert, 18.0, RED_TEXT, 2.0), container(t(e, 13.5, TEXT)).width(FILL)].spacing(10).align_y(Alignment::Center),
            actions
        ]
        .spacing(14),
    )
    .padding(18)
    .width(FILL)
    .style(theme::well(R_MD))
    .into()
}

/// Files grouped by folder ("a/b/c.mkv" -> a > b > c.mkv), in torrent order.
#[derive(Default)]
struct Node {
    name: String,
    /// "a/b" for folder b in a.
    prefix: String,
    dirs: Vec<Node>,
    /// Positions in the preview's file list.
    files: Vec<usize>,
    bytes: u64,
}

fn build_tree(files: &[PreviewFile]) -> Node {
    let mut root = Node::default();
    for (i, f) in files.iter().enumerate() {
        let parts: Vec<&str> = f.path.split('/').filter(|x| !x.is_empty()).collect();
        let mut n = &mut root;
        n.bytes += f.size;
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            let prefix = if n.prefix.is_empty() { part.to_string() } else { format!("{}/{part}", n.prefix) };
            let pos = match n.dirs.iter().position(|d| d.name == *part) {
                Some(p) => p,
                None => {
                    n.dirs.push(Node { name: part.to_string(), prefix, ..Default::default() });
                    n.dirs.len() - 1
                }
            };
            n = &mut n.dirs[pos];
            n.bytes += f.size;
        }
        n.files.push(i);
    }
    root
}

/// The last part of a "/" path.
fn base(path: &str) -> &str {
    path.rsplit('/').find(|x| !x.is_empty()).unwrap_or(path)
}

pub fn file_icon(name: &str) -> Icon {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mkv" | "mp4" | "avi" | "mov" | "webm" | "m4v" | "ts" | "wmv" | "mpg" | "mpeg" | "flv" => Icon::Film,
        "iso" | "img" | "dmg" | "vhd" | "vmdk" | "qcow2" => Icon::Disc,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" => Icon::Archive,
        _ => Icon::File,
    }
}

fn tree_rows<'a>(p: &'a Picker, pv: &'a TorrentPreview, n: &Node, depth: usize, carets: bool, out: &mut Vec<El<'a>>) {
    let pad = |d: usize| space().width(d as f32 * INDENT);
    for d in &n.dirs {
        let open = !p.collapsed.contains(&d.prefix);
        let state = p.folder_state(&d.prefix);
        let caret = icon_w(if open { Icon::Caret } else { Icon::CaretRight }, 12.0, TEXT2, 2.2);
        let fg = if state == Tri::Off { TEXT3 } else { TEXT };
        out.push(
            row![
                pad(depth),
                button(center(caret)).width(CARET_W).height(ROW_H).padding(0).style(theme::link_btn).on_press(Message::PickerCollapse(d.prefix.clone())),
                button(check_tri(state)).padding([6, 4]).style(theme::link_btn).on_press(Message::PickerToggleFolder(d.prefix.clone())),
                button(
                    row![
                        icon_w(Icon::Folder, 15.0, TEXT3, 1.9),
                        ell(d.name.clone(), 13.5, fg, INTER_MEDIUM),
                        one_line(size(d.bytes), 12.5, TEXT2, INTER).width(SIZE_W).align_x(Horizontal::Right),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .width(FILL)
                .style(theme::tree_row)
                .on_press(Message::PickerCollapse(d.prefix.clone())),
            ]
            .align_y(Alignment::Center)
            .into(),
        );
        if open {
            tree_rows(p, pv, d, depth + 1, true, out);
        }
    }
    for &i in &n.files {
        let f = &pv.files[i];
        let on = p.checked.get(i).copied().unwrap_or(false);
        let name = base(&f.path).to_string();
        // the same x positions as a folder row: indent, caret slot (when the
        // tree has folders), the check button's 4 px, the name button's 8 px
        let r = row![
            pad(depth),
            space().width(if carets { CARET_W } else { 0.0 }),
            space().width(4),
            check_box(on),
            space().width(4.0 + 8.0),
            row![
                icon_w(file_icon(&name), 15.0, if on { TEXT2 } else { TEXT3 }, 2.0),
                ell(crate::links::display_safe(&name), 13.5, if on { TEXT } else { TEXT3 }, INTER),
                one_line(size(f.size), 12.5, if on { TEXT2 } else { TEXT3 }, INTER).width(SIZE_W).align_x(Horizontal::Right),
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        ]
        .align_y(Alignment::Center);
        let pad_r = Padding { top: 6.0, right: 8.0, bottom: 6.0, left: 0.0 };
        out.push(button(r).padding(pad_r).width(FILL).style(theme::tree_row).on_press(Message::PickerToggle(i)).into());
    }
}

fn tree_body<'a>(p: &'a Picker, pv: &'a TorrentPreview, max_h: f32) -> El<'a> {
    let (n, m) = (p.selected_count(), pv.files.len());
    let summary = format!("{n} of {m} file{} · {}", if m == 1 { "" } else { "s" }, size(p.selected_bytes()));
    let link = |label: &'static str, msg: Message| button(one_line(label, 13.0, TEXT2, INTER_MEDIUM)).padding([4, 6]).style(theme::link_btn).on_press(msg);
    let toolbar = row![
        link(torust::i18n::tr("Select all"), Message::PickerAll(true)),
        link(torust::i18n::tr("Select none"), Message::PickerAll(false)),
        hfill(),
        one_line(summary, 13.0, TEXT2, INTER_MEDIUM),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let tree = build_tree(&pv.files);
    let mut rows = Vec::new();
    tree_rows(p, pv, &tree, 0, !tree.dirs.is_empty(), &mut rows);
    // the padding sits outside the scroll viewport, so rows are clipped
    // above the well's rounded edge, and the height is whole rows
    let list = container(
        vscroll(container(Column::with_children(rows).spacing(ROW_GAP)).padding(Padding { top: 0.0, right: 14.0, bottom: 0.0, left: 6.0 })).height(Length::Shrink),
    )
    .padding([TREE_PAD, 0.0])
    .max_height(snap_rows(max_h))
    .width(FILL)
    .style(theme::well(R_MD));
    let mut c = column![toolbar, list].spacing(8);
    if p.only_files().is_some() {
        // torrents cut data into pieces that can span two files
        c = c.push(t(torust::i18n::tr("Unticked files are skipped (one sharing a piece with a ticked file may be partly saved)."), 12.5, TEXT3));
    }
    c.into()
}

fn folder_card<'a>(s: &'a State, p: &'a Picker, offers_default: bool) -> El<'a> {
    let free = p.disk.map(|(f, _)| f);
    let status: El<'a> = match &p.dir_check {
        DirCheck::Err(e) => t(e.clone(), 12.5, RED_TEXT).into(),
        DirCheck::Checking => ell(torust::i18n::tr("Checking the folder…").into(), 12.5, TEXT3, INTER),
        DirCheck::Ok if p.short_of_space() => ell(
            torust::i18n::trf("Not enough space: {} selected, {} free", &[&(size(p.selected_bytes())), &(size(free.unwrap_or(0)))]),
            12.0,
            RED_TEXT,
            INTER_MEDIUM,
        ),
        DirCheck::Ok => ell(free.map(|f| format!("{} free", size(f))).unwrap_or_else(|| torust::i18n::tr("Free space unknown").into()), 12.5, TEXT3, INTER),
    };
    let mut c = column![row![
        icon_w(Icon::Folder, 18.0, TEXT3, 1.9),
        column![ell(short_dir(&p.dir.to_string_lossy()), 14.0, TEXT, INTER), status].spacing(3).width(FILL),
        pill_sm(None, torust::i18n::tr("Change…"), Some(Message::PickerChangeDir), theme::tonal, TEXT),
    ]
    .spacing(12)
    .align_y(Alignment::Center)]
    .spacing(8);
    if offers_default {
        c = c.push(
            button(
                row![check_box(p.make_default), t(torust::i18n::trf("Use this folder from now on (instead of {})", &[&(short_dir(&s.prefs.download_dir.to_string_lossy()))]), 12.5, TEXT2)]
                    .spacing(10)
                    .align_y(Alignment::Center),
            )
            .padding([4, 0])
            .style(theme::link_btn)
            .on_press(Message::PickerMakeDefault(!p.make_default)),
        );
    }
    container(c).padding(Padding { top: 10.0, right: 10.0, bottom: 10.0, left: 16.0 }).width(FILL).style(theme::well(R_MD)).into()
}

fn footer<'a>(s: &'a State, p: &'a Picker) -> El<'a> {
    let mut r = Row::new().spacing(8).align_y(Alignment::Center);
    // links opened from outside that wait behind this one
    let more = if p.from_link { s.incoming.len() } else { 0 };
    if more > 0 {
        r = r.push(t(format!("{more} more waiting"), 13.0, TEXT3));
    }
    let label = match p.only_files() {
        Some(_) => torust::i18n::tr("Download selected"),
        None => torust::i18n::tr("Download"),
    };
    let go: El<'a> = if p.dir_check == DirCheck::Checking && p.preview().is_some() {
        // the folder is still being checked: wait for it, show that
        // (no on_press: drawn with the neutral Disabled style, so grey ink like pill())
        button(row![spinner(p.phase, 15.0, TEXT3), one_line(torust::i18n::tr("Checking folder…"), 14.0, TEXT3, INTER_SEMIBOLD)].spacing(8).align_y(Alignment::Center))
            .padding([11, 16])
            .style(theme::primary)
            .into()
    } else {
        pill(Some(Icon::Down), label, p.can_download().then_some(Message::PickerConfirm), theme::primary, ON_ACCENT).into()
    };
    r.push(hfill()).push(pill(None, torust::i18n::tr("Cancel"), Some(Message::PickerCancel), theme::ghost, TEXT2)).push(go).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(index: usize, path: &str, size: u64) -> PreviewFile {
        PreviewFile { index, path: path.into(), size }
    }

    #[test]
    fn tree_groups_by_folder_in_order() {
        let t = build_tree(&[f(0, "S01/e1.mkv", 10), f(2, "S01/Subs/en.srt", 1), f(3, "info.nfo", 2), f(4, "S01/e2.mkv", 10)]);
        assert_eq!(t.files, vec![2]);
        assert_eq!(t.dirs.len(), 1);
        let s01 = &t.dirs[0];
        assert_eq!((s01.name.as_str(), s01.prefix.as_str(), s01.bytes), ("S01", "S01", 21));
        assert_eq!(s01.files, vec![0, 3]);
        assert_eq!(s01.dirs[0].prefix, "S01/Subs");
        assert_eq!(base("S01/Subs/en.srt"), "en.srt");
        assert_eq!(file_icon("a.MKV"), Icon::Film);
        assert_eq!(file_icon("readme"), Icon::File);
        assert_eq!(tree_height(620.0, 0.0), 248.0);
        assert_eq!(tree_height(300.0, 0.0), 96.0);
        // 7 whole rows (7 * 32 - 1 + 12) in 248 px
        assert_eq!(snap_rows(248.0), 235.0);
    }
}
