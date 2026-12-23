//! The inspector's Files tab: every file of the torrent with its own bar.
use super::*;
use iced::widget::column;

/// The list scrolls inside the tab past this height.
const LIST_MAX_H: f32 = 340.0;
const FS: f32 = 12.5;

/// (dimmed folder part, name) of a torrent path fit to about `max` chars. The
/// name stays whole while it fits and the folders give way in the middle
/// ("Extras/Beh…/name.mkv"); a name too long alone loses its middle and
/// keeps its end (the extension).
pub fn fit_path(path: &str, max: usize) -> (String, String) {
    let (dir, name) = match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    let n = name.chars().count();
    if dir.chars().count() + n <= max {
        return (dir.to_string(), name.to_string());
    }
    if !dir.is_empty() && n + 2 <= max {
        let head: String = dir.chars().take(max - n - 2).collect();
        return (format!("{head}…/"), name.to_string());
    }
    let max = max.max(3);
    if n <= max {
        return (String::new(), name.to_string());
    }
    let tail = (max - 1) / 2;
    let head = max - 1 - tail;
    let chars: Vec<char> = name.chars().collect();
    let mid: String = chars[..head].iter().chain(std::iter::once(&'…')).chain(&chars[n - tail..]).collect();
    (String::new(), mid)
}

/// One file: its path and size, then its bar and percent ("Skipped" when it
/// was left out in the picker).
fn file_row<'a>(f: &FileProgress, fill: Color, glint: Option<f32>) -> El<'a> {
    let name_c = if f.selected { TEXT } else { TEXT3 };
    let path = f.path.clone();
    let label = container(responsive(move |avail| {
        // Inter's average advance, leaning wide (see `ell`)
        let max = ((avail.width / (FS * 0.56)).floor() as usize).max(8);
        let (dir, name) = fit_path(&path, max);
        El::from(rich_text([sp(dir, TEXT3, INTER), sp(name, name_c, INTER_MEDIUM)]).size(FS).wrapping(Wrapping::None))
    }))
    .width(FILL)
    .height((FS * 1.35).ceil())
    .clip(true);
    let top = row![label, one_line(size(f.size), 12.0, TEXT3, INTER)].spacing(10).align_y(Alignment::Center);
    let bottom: El<'a> = if f.selected {
        let frac = if f.size == 0 { 1.0 } else { f.done as f32 / f.size as f32 };
        let done = f.done >= f.size;
        let (fill, pct_c) = if done { (fill_color(BarFill::Done), GREEN) } else { (fill, TEXT2) };
        row![
            container(fx_bar(frac, fill, 3.0, glint.filter(|_| !done), None)).width(FILL),
            container(one_line(format!("{}%", (frac * 100.0).floor() as u32), 12.0, pct_c, INTER_MEDIUM)).width(38).align_x(Horizontal::Right),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    } else {
        one_line(torust::i18n::tr("Skipped"), 12.0, TEXT3, INTER).into()
    };
    column![top, bottom].spacing(6).padding([9, 0]).into()
}

/// The Files tab of `it`: a summary line, then every file (the first
/// `FILE_LIST_CAP`, then "+N more") in a list that scrolls on its own.
/// `fill` and `glint` are the torrent's own bar's; only files that got
/// bytes since the last read glint.
pub fn files_body<'a>(s: &'a State, it: &'a QueueItem, fill: Color, glint: Option<f32>) -> El<'a> {
    // the first read is still on its way
    let Some(tab) = s.files.as_ref().filter(|f| f.id == it.id) else { return picker::skeleton(None) };
    let Some(list) = &tab.list else {
        return t(torust::i18n::tr("The file list shows once the torrent's details arrive from peers."), 12.5, TEXT3).into();
    };
    let skipped = list.total.saturating_sub(it.files.map(|n| n as usize).unwrap_or(list.total));
    let head = match (list.total, skipped) {
        (1, _) => torust::i18n::tr("Single-file torrent").to_string(),
        (n, 0) => format!("{} files", thousands(n as u64)),
        (n, k) => format!("{} files · {} skipped", thousands(n as u64), thousands(k as u64)),
    };
    let mut col = Column::new();
    for (i, f) in list.files.iter().enumerate() {
        if i > 0 {
            col = col.push(hline());
        }
        let moving = tab.moving.get(i).copied().unwrap_or(false);
        col = col.push(file_row(f, fill, glint.filter(|_| moving)));
    }
    let more = list.total.saturating_sub(list.files.len());
    if more > 0 {
        col = col.push(hline()).push(container(t(torust::i18n::trf("+{} more", &[&(thousands(more as u64))]), 12.5, TEXT3)).padding([10, 0]));
    }
    column![
        t(head, 12.5, TEXT3),
        container(vscroll(container(col).padding(Padding { right: 12.0, ..Padding::ZERO }))).max_height(LIST_MAX_H),
    ]
    .spacing(6)
    .into()
}

#[cfg(test)]
mod tests {
    use super::fit_path;

    #[test]
    fn long_paths_give_way_in_the_middle() {
        let p = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(fit_path("a.mkv", 20), p("", "a.mkv"));
        assert_eq!(fit_path("Subs/en.srt", 20), p("Subs/", "en.srt"));
        // the folders shrink first, the name stays whole
        assert_eq!(fit_path("Extras/Behind the Scenes/Making of.mkv", 26), p("Extras/Behi…/", "Making of.mkv"));
        assert_eq!(fit_path("Extras/Behind/Making of.mkv", 15), p("…/", "Making of.mkv"));
        // a name too long alone keeps its start and its extension
        let (dir, name) = fit_path("Season 1/Big Buck Bunny 2160p 60fps x265.mkv", 16);
        assert_eq!(dir, "");
        assert_eq!(name, "Big Buck…265.mkv");
        assert_eq!(name.chars().count(), 16);
        let (_, name) = fit_path("ünïcödé-fïlé-nämé.mkv", 9);
        assert_eq!(name, "ünïc….mkv");
    }
}
