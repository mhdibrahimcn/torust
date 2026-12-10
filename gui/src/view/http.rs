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

/// The small outlined tag that stands where torrents show peers.
fn tag<'a>(label: String, from_browser: bool) -> El<'a> {
    let r = row![icon_w(if from_browser { Icon::Globe } else { Icon::Link }, 11.0, TAN, 2.2), one_line(label.to_uppercase(), 10.5, TAN, INTER_SEMIBOLD)]
        .spacing(5)
        .align_y(Alignment::Center);
    container(r).padding([2, 8]).style(theme::outline_chip(TAN, RAISED)).into()
}

fn from_browser(it: &HttpItem) -> bool {
    it.request.source.as_deref().is_some_and(|s| torust::http::browser::Browser::from_flag(&s.to_ascii_lowercase()).is_some())
}

fn done_text(it: &HttpItem) -> String {
    match it.total {
        Some(t) if t > 0 => of_size(it.downloaded, t),
        _ if it.downloaded > 0 => format!("{} so far", size(it.downloaded)),
        _ => "Connecting…".into(),
    }
}

pub fn http_card<'a>(s: &'a State, it: &'a HttpItem) -> El<'a> {
    let st = http_status(it.status);
    let selected = s.selected.as_deref() == Some(&it.id);
    let failed = st == DownloadStatus::Failed;
    let name = http_name(it);
    let frac = it.fraction();
    let pct = frac.map(|f| format!("{}%", (f * 100.0).floor() as u32)).unwrap_or_else(|| "—".into());
    let tile_i = if failed { Icon::Alert } else { Icon::Globe };
    let tile = container(center(icon(tile_i, 22.0, if failed { RED_TEXT } else { TAN }))).width(48).height(48);
    let tile = if failed { tile.style(theme::tile(RED)) } else { tile.style(theme::raised_box(R_TILE)) };

    let dot = || container(space()).width(3).height(3).style(theme::dot(TEXT3));
    let src = source_tag(it);
    let mut meta = Row::new().spacing(8).align_y(Alignment::Center);
    match it.status {
        HttpStatus::Failed => {
            let msg = match it.error.as_deref() {
                Some("cancelled") => "Cancelled".to_string(),
                Some(e) => e.to_string(),
                None => "Failed".into(),
            };
            meta = meta.push(ell(msg, 12.5, RED_TEXT, INTER));
        }
        HttpStatus::Queued => {
            meta = meta.push(ell(format!("{}  ·  Starts when a slot frees up", it.total.map(size).unwrap_or_else(|| "Size unknown".into())), 12.5, TEXT2, INTER));
        }
        HttpStatus::Paused => {
            let resume = if it.resumable || it.downloaded == 0 { "Paused" } else { "Paused · starts over (no resume)" };
            meta = meta.push(ell(format!("{}  ·  {resume}", done_text(it)), 12.5, TEXT2, INTER));
        }
        HttpStatus::Completed => {
            meta = meta.push(tag(src, from_browser(it))).push(one_line(size(it.total.unwrap_or(it.downloaded)), 12.5, TEXT2, INTER));
        }
        HttpStatus::Running => {
            // The tag leads and always stays; the numbers after it fold into
            // one "…" line when the card is too narrow for all of them.
            let done = done_text(it);
            let conn = format!("{} conn", it.connections);
            let need = est_w(&done, 12.5) + 3.0 + 13.0 + est_w(&conn, 12.5) + 3.0 * 8.0;
            let compact = format!("{done}  ·  {conn}");
            meta = meta.push(tag(src, from_browser(it))).push(adapt(
                need,
                18.0,
                move || {
                    row![
                        one_line(done.clone(), 12.5, TEXT2, INTER),
                        dot(),
                        icon_w(Icon::Link, 13.0, TEXT2, 2.0),
                        one_line(conn.clone(), 12.5, TEXT2, INTER)
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                },
                move || ell(compact.clone(), 12.5, TEXT2, INTER),
            ));
        }
    }
    let meta = fit(meta);

    let right: El<'a> = match it.status {
        HttpStatus::Running => {
            let (n, u) = rate_parts(it.speed);
            let eta = format_eta_short(it.eta_secs);
            column![
                row![icon_w(Icon::Down, 15.0, ORANGE_TEXT, 2.2), one_line(n, 17.0, ORANGE_TEXT, INTER_SEMIBOLD), one_line(u, 11.5, TEXT2, INTER_MEDIUM)]
                    .spacing(4)
                    .align_y(Alignment::Center),
                one_line(if eta.is_empty() { "—".to_string() } else { format!("{eta} left") }, 12.0, TEXT2, INTER),
            ]
            .spacing(3)
            .align_x(Alignment::End)
            .into()
        }
        HttpStatus::Queued => chip("Queued", TAN, None),
        HttpStatus::Paused => chip("Paused", TAN, Some(Icon::Pause)),
        HttpStatus::Completed => chip("Done", GOLD, Some(Icon::Check)),
        HttpStatus::Failed => pill(Some(Icon::Refresh), "Retry", Some(Message::Retry(it.id.clone())), theme::tonal, TEXT).into(),
    };

    let show_actions = selected || s.hovered.as_deref() == Some(&it.id);
    let mut actions = Row::new().spacing(6);
    match it.status {
        HttpStatus::Running | HttpStatus::Queued => actions = actions.push(icon_button(Icon::Pause, Message::Pause(it.id.clone()), false)),
        HttpStatus::Paused => actions = actions.push(icon_button(Icon::Play, Message::Resume(it.id.clone()), false)),
        HttpStatus::Completed => actions = actions.push(icon_button(Icon::Folder, Message::OpenFolder(it.dir.to_string_lossy().into_owned()), false)),
        HttpStatus::Failed => {}
    }
    actions = actions.push(icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false));
    let actions: El<'a> = container(if show_actions || failed { El::from(actions) } else { El::from(space()) }).width(74).align_x(Horizontal::Right).into();

    let top = row![
        tile,
        column![ell(name, 14.0, TEXT, INTER_MEDIUM), meta].spacing(6).width(FILL),
        container(right).width(if failed { Length::Shrink } else { Length::Fixed(112.0) }).align_x(Horizontal::Right),
        actions,
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let pct_color = match st {
        DownloadStatus::Failed => RED_TEXT,
        DownloadStatus::Queued => TEXT3,
        DownloadStatus::Paused => TEXT2,
        _ => TEXT,
    };
    let shown = if it.status == HttpStatus::Completed { 1.0 } else { frac.unwrap_or(0.0) as f32 };
    let prog = row![
        bar(shown, status_fill(st), 10.0),
        container(one_line(pct, 13.5, pct_color, INTER_SEMIBOLD)).width(46).align_x(Horizontal::Right),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let card = button(column![top, container(prog).padding(Padding { left: 64.0, ..Padding::ZERO })].spacing(12))
        .padding([16, 18])
        .width(FILL)
        .style(theme::card_btn(selected, failed))
        .on_press(Message::Select(it.id.clone()));
    mouse_area(card).on_enter(Message::Hover(it.id.clone())).on_exit(Message::Unhover(it.id.clone())).into()
}

pub fn http_inspector<'a>(s: &'a State, it: &'a HttpItem) -> El<'a> {
    let st = http_status(it.status);
    let frac = if it.status == HttpStatus::Completed { Some(1.0) } else { it.fraction() };
    let pct = frac.map(|f| format!("{}%", (f * 100.0).floor() as u32)).unwrap_or_else(|| "—".into());
    let eta = format_eta_short(it.eta_secs);
    let mut of = done_text(it);
    if it.status == HttpStatus::Running && !eta.is_empty() {
        of = format!("{of} · {eta} left");
    }
    let samples = s.graph(&it.id);
    let g = SpeedGraph { samples: samples.clone(), span: s.range.samples() };
    let max = g.max();
    let ranges = segmented_sized(
        [GraphRange::M1, GraphRange::M10, GraphRange::H1].iter().map(|r| (*r, r.label().to_string(), None, s.range == *r)).collect(),
        Message::Range,
        true,
    );
    let graph = container(
        column![
            row![container(space()).width(12).height(3).style(theme::dot(ORANGE_TEXT)), t("Down", 12.0, TEXT2), hfill(), ranges]
                .spacing(6)
                .align_y(Alignment::Center),
            canvas(g).width(FILL).height(104),
            row![
                t(match s.range { GraphRange::M1 => "1 min ago", GraphRange::M10 => "10 min ago", GraphRange::H1 => "1 hr ago" }, 11.5, TEXT3),
                hfill(),
                t(format!("{} max", rate(max as u64)), 11.5, TEXT3),
                hfill(),
                t("now", 11.5, TEXT3)
            ],
        ]
        .spacing(10),
    )
    .padding(14)
    .style(theme::card_r(20.0));

    let dir = it.dir.to_string_lossy().into_owned();
    let mut buttons = Row::new().spacing(8);
    match it.status {
        HttpStatus::Running | HttpStatus::Queued | HttpStatus::Paused => {
            buttons = buttons.push(pill(Some(Icon::X), "Cancel", Some(Message::Cancel(it.id.clone())), theme::tonal, TEXT));
        }
        HttpStatus::Failed => buttons = buttons.push(pill(Some(Icon::Refresh), "Retry", Some(Message::Retry(it.id.clone())), theme::tonal, TEXT)),
        HttpStatus::Completed => {}
    }
    buttons = buttons.push(pill(Some(Icon::Folder), "Open folder", Some(Message::OpenFolder(dir.clone())), theme::tonal, TEXT));

    let url = it.url().split('?').next().unwrap_or("").to_string();
    let body = column![
        row![status_chip(st), hfill(), icon_button(Icon::X, Message::CloseInspector, false)].align_y(Alignment::Center),
        t(http_name(it), 17.0, TEXT).font(INTER_SEMIBOLD).wrapping(Wrapping::WordOrGlyph),
        column![row![ts(pct, 36.0, TEXT), t(of, 12.5, TEXT2)].spacing(10).align_y(Alignment::End), bar(frac.unwrap_or(0.0) as f32, status_fill(st), 12.0),].spacing(12),
        row![
            stat("Download", row![icon_w(Icon::Down, 14.0, ORANGE_TEXT, 2.2), ts(rate(it.speed), 14.5, ORANGE_TEXT)].spacing(5).align_y(Alignment::Center).into()),
            stat("Connections", ts(it.connections.to_string(), 14.5, TEXT).into()),
        ]
        .spacing(8),
        row![
            stat("Size", ts(it.total.map(size).unwrap_or_else(|| "—".into()), 14.5, TEXT).into()),
            stat("ETA", ts(if eta.is_empty() { "—".into() } else { eta.clone() }, 14.5, TEXT).into()),
        ]
        .spacing(8),
        graph,
        column![
            kv("From", row![tag(source_tag(it), from_browser(it))].into()),
            hline(),
            kv("Host", one_line(clip(&crate::links::url_host(it.url()), 26), 12.5, TEXT, INTER).into()),
            hline(),
            kv("Resumable", t(if it.resumable { "Yes" } else { "No" }, 12.5, TEXT).into()),
            hline(),
            kv("Saved to", one_line(clip(&short_dir(&dir), 26), 12.5, TEXT, INTER).into()),
        ],
        container(one_line(clip(&url, 44), 11.5, TEXT2, MONO)).padding([10, 12]).width(FILL).style(theme::card_r(14.0)),
        row![pill(Some(Icon::Copy), "Copy link", Some(Message::CopyLink(it.url().to_string())), theme::tonal, TEXT), buttons].spacing(8).wrap(),
    ]
    .spacing(16);

    container(vscroll(container(body).padding(Padding { bottom: 24.0, right: 14.0, ..Padding::ZERO })))
        .padding(Padding { top: 24.0, right: 8.0, bottom: 0.0, left: 22.0 })
        .width(344)
        .height(FILL)
        .style(theme::inspector)
        .into()
}

/// "Add download?" for a link opened from outside (a web page, Finder, a
/// second launch). Nothing starts without this.
pub fn incoming_sheet<'a>(s: &'a State, i: &'a crate::state::Incoming) -> El<'a> {
    let link = &i.link;
    let ic = match link {
        Link::Magnet(_) => Icon::Magnet,
        Link::TorrentFile(_) | Link::TorrentUrl(_) => Icon::File,
        Link::Http(_) => Icon::Globe,
    };
    let origin_label = match link {
        Link::Magnet(_) => "Info hash",
        Link::TorrentFile(_) => "Folder",
        Link::TorrentUrl(_) | Link::Http(_) => "From",
    };
    let origin = link.origin();
    let origin_el: El<'a> = match link {
        Link::Magnet(_) => one_line(clip(&origin, 30), 12.0, TEXT, MONO).into(),
        _ => one_line(clip(&short_dir(&origin), 40), 12.5, TEXT, INTER_MEDIUM).into(),
    };
    let engine = match link {
        Link::Http(_) => format!("{} connections", s.prefs.http_connections),
        _ => "BitTorrent".to_string(),
    };
    let more = s.incoming.len() - 1;
    let mut actions = Row::new().spacing(8).align_y(Alignment::Center);
    if more > 0 {
        actions = actions.push(t(format!("{more} more waiting"), 12.5, TEXT3));
    }
    actions = actions.push(hfill()).push(pill(None, "Skip", Some(Message::IncomingSkip), theme::ghost, TEXT2));
    if more > 0 {
        actions = actions.push(pill(None, "Add all", Some(Message::IncomingAddAll), theme::tonal, TEXT));
    }
    actions = actions.push(pill(Some(Icon::Down), "Add", Some(Message::IncomingAdd), theme::primary, Color::WHITE));
    container(
        column![
            row![
                container(icon(ic, 22.0, ORANGE_TEXT)).padding(12).style(theme::tile(ORANGE)),
                column![ts("Add download?", 22.0, TEXT), t("A link asked torust to download this. Check it before it starts.", 13.0, TEXT2)].spacing(4).width(FILL),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            container(
                column![
                    ell(link.title(), 15.0, TEXT, INTER_SEMIBOLD),
                    hline(),
                    kv("Kind", t(link.kind(), 12.5, TEXT).into()),
                    kv(origin_label, origin_el),
                    kv("Engine", t(engine, 12.5, TEXT).into()),
                    kv("Saves to", one_line(clip(&short_dir(&s.prefs.download_dir.to_string_lossy()), 36), 12.5, TEXT, INTER).into()),
                ]
                .spacing(2)
            )
            .padding([14, 18])
            .style(theme::card_r(18.0)),
            actions,
        ]
        .spacing(18),
    )
    .padding(28)
    .width(540)
    .style(theme::modal)
    .into()
}
