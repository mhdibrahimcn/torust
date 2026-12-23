//! Direct (HTTP/HTTPS) downloads in the Downloads list and inspector, and
//! the "Add download?" sheet for links opened from outside.
use super::*;
use iced::widget::column;
use crate::links::Link;
use torust::http::{HttpItem, HttpStatus};

/// "Chrome", "Firefox", "Link", "CLI" or "HTTP" (added by hand).
pub fn source_tag(it: &HttpItem) -> String {
    match it.request.source.as_deref() {
        Some(s) => match torust::http::browser::Browser::from_flag(&s.to_ascii_lowercase()) {
            Some(b) => b.label().to_string(),
            None if s.eq_ignore_ascii_case("cli") => "CLI".into(),
            None if s.eq_ignore_ascii_case("link") => "Link".into(),
            None => clip(s, 12),
        },
        None => "HTTP".into(),
    }
}

/// "Chrome", "Link", "HTTP" for the meta line (plain text, no tag).
fn source_words(it: &HttpItem) -> String {
    source_tag(it)
}

fn done_text(it: &HttpItem) -> String {
    match it.total {
        Some(t) if t > 0 => of_size(it.downloaded, t),
        _ if it.downloaded > 0 => format!("{} so far", size(it.downloaded)),
        _ => torust::i18n::tr("Connecting…").into(),
    }
}

fn connections(n: usize) -> String {
    format!("{n} conn")
}

pub fn http_card<'a>(s: &'a State, it: &'a HttpItem) -> El<'a> {
    let st = http_status(it.status);
    let selected = s.selected.as_deref() == Some(&it.id);
    let failed = st == DownloadStatus::Failed;
    let running = it.status == HttpStatus::Running;
    let lv = live(s, &it.id, running, it.speed);
    let frac = it.fraction().map(|f| (s.shown_frac(it) as f64).min(f));
    let pct = frac.map(|f| format!("{}%", (f * 100.0).floor() as u32));
    let src = source_words(it);

    let meta = match it.status {
        HttpStatus::Failed => {
            let msg = match it.error.as_deref() {
                Some("cancelled") => torust::i18n::tr("Cancelled").to_string(),
                Some(e) if it.link_expired() => {
                    let code = e.find("HTTP ").map(|i| e[i..].chars().take(8).collect::<String>()).unwrap_or_default();
                    format!("{code}: paste a new link")
                }
                Some(e) => clip(e, 40),
                None => torust::i18n::tr("Failed").into(),
            };
            meta_line(Some((msg, RED_TEXT)), vec![done_text(it), src], TEXT3)
        }
        HttpStatus::Queued => {
            meta_line(None, vec![it.total.map(size).unwrap_or_else(|| torust::i18n::tr("Size unknown").into()), torust::i18n::tr("starts when a slot frees up").into(), src], TEXT3)
        }
        HttpStatus::Paused => {
            let mut segs = vec![done_text(it)];
            if !(it.resumable || it.downloaded == 0) {
                segs.push(torust::i18n::tr("starts over (no resume)").into());
            }
            segs.push(src);
            meta_line(pct.clone().map(|p| (p, TEXT2)), segs, TEXT3)
        }
        HttpStatus::Completed => meta_line(None, vec![size(it.total.unwrap_or(it.downloaded)), src], TEXT3),
        HttpStatus::Running if lv.connecting => meta_line(Some((torust::i18n::tr("Connecting").into(), TEXT2)), vec![connections(it.connections), src], TEXT3),
        HttpStatus::Running => meta_line(pct.clone().map(|p| (p, TEXT2)), vec![done_text(it), connections(it.connections), src], TEXT3),
    };

    let right: El<'a> = match it.status {
        _ if lv.finish.is_some() => finish_mark(lv.finish.unwrap_or(0.0)),
        HttpStatus::Running if lv.connecting => connecting_glyph(s, it.connections),
        HttpStatus::Running => container(speed_block(s.shown_speed(&it.id, it.speed), format_eta_short(s.shown_eta(&it.id, it.eta_secs)), false))
            .width(110)
            .align_x(Horizontal::Right)
            .into(),
        HttpStatus::Queued => state_word(torust::i18n::tr("Queued"), TEXT2, Mark::Ring),
        HttpStatus::Paused => state_word(torust::i18n::tr("Paused"), TEXT2, Mark::Icon(Icon::Pause)),
        HttpStatus::Completed => state_word(torust::i18n::tr("Done"), GREEN, Mark::Dot),
        // a failed row keeps its fixes in view, hovered or not
        // an expired link needs a new one, not a retry
        HttpStatus::Failed if it.link_expired() => row![
            state_word(torust::i18n::tr("Link expired"), RED_TEXT, Mark::Dot),
            pill_sm(Some(Icon::Link), torust::i18n::tr("Refresh link"), Some(Message::AskRefreshLink(it.id.clone())), theme::tonal, TEXT),
            icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
        HttpStatus::Failed => row![
            state_word(torust::i18n::tr("Failed"), RED_TEXT, Mark::Dot),
            pill_sm(Some(Icon::Refresh), torust::i18n::tr("Retry"), Some(Message::Retry(it.id.clone())), theme::tonal, TEXT),
            icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
    };

    let trail = if failed || lv.finish.is_some() {
        right
    } else {
        let mut acts: Vec<El<'a>> = Vec::new();
        match it.status {
            HttpStatus::Running | HttpStatus::Queued => acts.push(icon_button(Icon::Pause, Message::Pause(it.id.clone()), false)),
            HttpStatus::Paused => acts.push(icon_button(Icon::Play, Message::Resume(it.id.clone()), false)),
            HttpStatus::Completed => acts.push(icon_button(Icon::Folder, Message::OpenFolder(it.dir.to_string_lossy().into_owned()), false)),
            HttpStatus::Failed => {}
        }
        acts.push(icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false));
        trailing(s.hovered.as_deref() == Some(&it.id), right, acts, TRAIL_DL)
    };
    let (progress, tint) = match lv.finish {
        Some(age) => (Some(fx_bar(s.shown_frac(it), GREEN, 4.0, None, None)), crate::motion::flash(age)),
        None => {
            let bar = (it.status != HttpStatus::Completed).then(|| fx_bar(s.shown_frac(it), fill_color(status_fill(st, selected)), 4.0, lv.glint, lv.sweep));
            (bar, 0.0)
        }
    };
    list_row(&it.id, selected, Icon::Link, http_name(it), meta, trail, progress, tint)
}

pub fn http_inspector<'a>(s: &'a State, it: &'a HttpItem) -> El<'a> {
    let st = http_status(it.status);
    let running = it.status == HttpStatus::Running;
    let lv = live(s, &it.id, running, it.speed);
    let frac = if it.status == HttpStatus::Completed { Some(1.0) } else { it.fraction().map(|f| (s.shown_frac(it) as f64).min(f)) };
    let pct = frac.map(|f| format!("{}%", (f * 100.0).floor() as u32)).unwrap_or_else(|| "—".into());
    let eta = format_eta_short(s.shown_eta(&it.id, it.eta_secs));
    let mut of = done_text(it);
    if running && !eta.is_empty() {
        of = format!("{of} · {eta} left");
    }

    let dir = it.dir.to_string_lossy().into_owned();
    // Pause, Open folder and two round icons fit the panel on one row
    let mut buttons = Row::new().spacing(6);
    match it.status {
        HttpStatus::Running | HttpStatus::Queued => {
            buttons = buttons.push(pill_sm(Some(Icon::Pause), torust::i18n::tr("Pause"), Some(Message::Pause(it.id.clone())), theme::tonal, TEXT));
        }
        HttpStatus::Paused => {
            buttons = buttons.push(pill_sm(Some(Icon::Play), torust::i18n::tr("Resume"), Some(Message::Resume(it.id.clone())), theme::tonal, TEXT));
        }
        HttpStatus::Failed => buttons = buttons.push(pill_sm(Some(Icon::Refresh), torust::i18n::tr("Retry"), Some(Message::Retry(it.id.clone())), theme::tonal, TEXT)),
        HttpStatus::Completed => {}
    }
    if matches!(it.status, HttpStatus::Failed | HttpStatus::Paused) {
        buttons = buttons.push(pill_sm(Some(Icon::Link), torust::i18n::tr("Refresh link"), Some(Message::AskRefreshLink(it.id.clone())), theme::tonal, TEXT));
    }
    buttons = buttons
        .push(pill_sm(Some(Icon::Folder), torust::i18n::tr("Open folder"), Some(Message::OpenFolder(dir.clone())), theme::tonal, TEXT))
        .push(icon_button_sized(Icon::Copy, Message::CopyLink(it.url().to_string()), false, 30.0));
    // Cancel is an icon like Copy (one row of actions, as in the torrent inspector)
    if matches!(it.status, HttpStatus::Running | HttpStatus::Queued | HttpStatus::Paused) {
        let tip = container(t(torust::i18n::tr("Cancel download"), 12.5, TEXT)).padding([6, 10]).style(theme::raised_box(R_SM));
        buttons = buttons.push(iced::widget::tooltip(icon_button_sized(Icon::X, Message::Cancel(it.id.clone()), false, 30.0), tip, iced::widget::tooltip::Position::Bottom));
    }

    let url = it.url().split('?').next().unwrap_or("").to_string();
    let body = column![
        row![status_word(st), hfill(), icon_button(Icon::X, Message::CloseInspector, false)].align_y(Alignment::Center),
        column![
            t(http_name(it), 17.0, TEXT).font(INTER_SEMIBOLD).wrapping(Wrapping::WordOrGlyph),
            row![ts(pct, 28.0, TEXT), t(of, 13.0, TEXT2)].spacing(10).align_y(Alignment::End),
            fx_bar(s.shown_frac(it), fill_color(status_fill(st, true)), 6.0, lv.glint, lv.sweep),
        ]
        .spacing(12),
        buttons.align_y(Alignment::Center).wrap().vertical_spacing(8.0),
        speed_chart(s, &it.id, s.shown_speed(&it.id, it.speed)),
        kv_list(vec![
            kv(torust::i18n::tr("Download"), kv_text(rate(s.shown_speed(&it.id, it.speed)))),
            kv(torust::i18n::tr("Connections"), kv_text(it.connections.to_string())),
            kv(torust::i18n::tr("Size"), kv_text(it.total.map(size).unwrap_or_else(|| "—".into()))),
            kv(torust::i18n::tr("From"), kv_text(source_tag(it))),
            kv("Host", kv_text(clip(&crate::links::url_host(it.url()), 26))),
            kv(torust::i18n::tr("Resumable"), kv_text(if it.resumable { torust::i18n::tr("Yes") } else { "No" })),
            kv(torust::i18n::tr("Saved to"), kv_text(clip(&short_dir(&dir), 26))),
        ]),
        container(one_line(clip(&url, 44), 11.5, TEXT2, MONO)).padding([10, 12]).width(FILL).style(theme::well(R_SM)),
    ]
    .spacing(18);
    side_panel(body.into(), INSPECTOR_W)
}

/// "Add download?" for a link opened from outside (a web page, Finder, a
/// second launch). Nothing starts without this.
pub fn incoming_sheet<'a>(s: &'a State, i: &'a crate::state::Incoming) -> El<'a> {
    let link = &i.link;
    let origin_label = match link {
        Link::Magnet(_) => "Info hash",
        Link::TorrentFile(_) => torust::i18n::tr("Folder"),
        Link::TorrentUrl(_) | Link::Http(_) => torust::i18n::tr("From"),
    };
    let origin = link.origin();
    let origin_el: El<'a> = match link {
        Link::Magnet(_) => one_line(clip(&origin, 30), 12.0, TEXT, MONO).into(),
        _ => kv_text(clip(&short_dir(&origin), 40)),
    };
    let engine = match link {
        Link::Http(_) => format!("{} connections", s.prefs.http_connections),
        _ => "BitTorrent".to_string(),
    };
    let more = s.incoming.len() - 1;
    let mut actions = Row::new().spacing(8).align_y(Alignment::Center);
    if more > 0 {
        actions = actions.push(t(format!("{more} more waiting"), 13.0, TEXT3));
    }
    actions = actions.push(hfill()).push(pill(None, torust::i18n::tr("Skip"), Some(Message::IncomingSkip), theme::ghost, TEXT2));
    if more > 0 {
        actions = actions.push(pill(None, torust::i18n::tr("Add all"), Some(Message::IncomingAddAll), theme::tonal, TEXT));
    }
    actions = actions.push(pill(Some(Icon::Down), torust::i18n::tr("Add"), Some(Message::IncomingAdd), theme::primary, ON_ACCENT));
    container(
        column![
            dialog_head(torust::i18n::tr("Add download?"), t(torust::i18n::tr("A link asked torust to download this. Check it before it starts."), 13.0, TEXT3).into()),
            container(
                column![
                    container(ell(link.title(), 15.0, TEXT, INTER_SEMIBOLD)).padding(Padding { bottom: 6.0, ..Padding::ZERO }),
                    kv_list(vec![
                        kv(torust::i18n::tr("Kind"), kv_text(link.kind())),
                        kv(origin_label, origin_el),
                        kv(torust::i18n::tr("Engine"), kv_text(engine)),
                        kv(torust::i18n::tr("Saves to"), kv_text(clip(&short_dir(&s.prefs.download_dir.to_string_lossy()), 36))),
                    ]),
                ]
            )
            .padding([14, 16])
            .style(theme::well(R_MD)),
            actions,
        ]
        .spacing(18),
    )
    .padding(24)
    .width(540)
    .style(theme::modal)
    .into()
}
