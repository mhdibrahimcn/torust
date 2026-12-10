//! The Integration panel: the browser extension's connection per browser,
//! where the extension lives and how to load it, whether the inbox is
//! live, and the OS link handlers (magnet:, torust://, .torrent).
use super::*;
use iced::widget::column;
use torust::http::browser::{Browser, HostState};

fn section<'a>(ic: Icon, title: &'static str, side: Option<El<'a>>, body: El<'a>) -> El<'a> {
    let mut head = Row::new().spacing(10).align_y(Alignment::Center).push(icon_w(ic, 18.0, TAN, 2.0)).push(ts(title, 16.0, TEXT)).push(hfill());
    if let Some(sd) = side {
        head = head.push(sd);
    }
    container(column![head, body].spacing(18)).padding(24).width(FILL).style(theme::card).into()
}

fn state_chip<'a>(st: HostState) -> El<'a> {
    match st {
        HostState::Installed => chip("Connected", GOLD, Some(Icon::Check)),
        HostState::NotInstalled => chip("Not connected", TEXT2, None),
        HostState::LauncherMissing => chip("Launcher missing", RED_TEXT, Some(Icon::Alert)),
        HostState::OtherExtension => chip("Other extension id", TAN, Some(Icon::Alert)),
        HostState::Unreadable => chip("Broken manifest", RED_TEXT, Some(Icon::Alert)),
    }
}

fn browser_row<'a>(s: &'a State, b: Browser, st: HostState) -> El<'a> {
    let busy = s.integration_busy;
    let action: El<'a> = match st {
        HostState::Installed => pill(None, "Remove", (!busy).then(|| Message::RemoveBrowser(Some(b))), theme::ghost, TEXT2).into(),
        HostState::NotInstalled => pill(Some(Icon::Plus), "Install", (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
        _ => pill(Some(Icon::Refresh), "Repair", (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
    };
    row![
        container(center(icon(Icon::Globe, 16.0, TAN))).width(34).height(34).style(theme::raised_box(12.0)),
        fit(one_line(b.label(), 14.0, TEXT, INTER_MEDIUM)),
        state_chip(st),
        container(action).width(Length::Fixed(112.0)).align_x(Horizontal::Right),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .padding([6, 0])
    .into()
}

fn live_badge<'a>(live: bool) -> El<'a> {
    let (c, label) = if live { (GOLD, "Inbox live") } else { (TEXT3, "Inbox idle") };
    container(
        row![container(space()).width(7).height(7).style(theme::dot(c)), one_line(label, 12.0, if live { TEXT } else { TEXT2 }, INTER_MEDIUM)]
            .spacing(7)
            .align_y(Alignment::Center),
    )
    .padding([4, 12])
    .style(theme::outline_chip(c, if live { alpha(GOLD, 0.08) } else { Color::TRANSPARENT }))
    .into()
}

fn step<'a>(n: &'a str, body: El<'a>) -> El<'a> {
    row![container(center(one_line(n, 11.5, ORANGE_TEXT, INTER_SEMIBOLD))).width(22).height(22).style(theme::dot(alpha(ORANGE, 0.16))), body]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

fn code<'a>(s: String) -> El<'a> {
    container(one_line(s, 11.5, TEXT, MONO)).padding([3, 8]).style(theme::kbd).into()
}

pub fn integration_view(s: &State) -> El<'_> {
    let i = &s.integration;
    let all_installed = i.loaded && i.browsers.iter().all(|(_, st)| *st == HostState::Installed);
    let install_all: El<'_> = if all_installed {
        pill(None, "Remove all", (!s.integration_busy).then_some(Message::RemoveBrowser(None)), theme::ghost, TEXT2).into()
    } else {
        pill(Some(Icon::Plus), "Install all", (!s.integration_busy).then_some(Message::InstallBrowser(None)), theme::primary, Color::WHITE).into()
    };

    let mut rows = Column::new();
    if !i.loaded {
        rows = rows.push(t("Checking your browsers…", 13.0, TEXT2));
    }
    for (n, (b, st)) in i.browsers.iter().enumerate() {
        if n > 0 {
            rows = rows.push(hline());
        }
        rows = rows.push(browser_row(s, *b, *st));
    }
    let how = t(
        "The extension catches a download in your browser and hands its link, file name and that site's cookies to torust through a small native host. The app picks it up from its inbox and downloads it with many connections.",
        13.0,
        TEXT2,
    );
    let browsers = section(
        Icon::Globe,
        "Browser extension",
        Some(row![live_badge(i.inbox_live), install_all].spacing(10).align_y(Alignment::Center).into()),
        column![how, container(rows).padding([4, 16]).style(theme::card_r(18.0))].spacing(16).into(),
    );

    let dir_text = i.extension_dir.as_ref().map(|d| short_dir(&d.to_string_lossy())).unwrap_or_else(|| "extension/ in the torust source".into());
    let reveal: Option<Message> = i.extension_dir.clone().map(|d| Message::OpenFolder(d.to_string_lossy().into_owned()));
    let build: El<'_> = if i.extension_ready {
        step("1", t("Ready to load: this folder holds the chrome and firefox builds.", 12.5, TEXT2).into())
    } else {
        step("1", row![t("Build it once:", 12.5, TEXT2), code("sh extension/build.sh".into())].spacing(8).align_y(Alignment::Center).wrap().into())
    };
    let load = column![
        row![
            icon(Icon::Folder, 15.0, TEXT2),
            fit(one_line(clip(&dir_text, 56), 12.5, TEXT, MONO)),
            pill(Some(Icon::Folder), "Reveal", reveal, theme::tonal, TEXT),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        build,
        step(
            "2",
            row![t("Chrome, Edge, Brave: open", 12.5, TEXT2), code("chrome://extensions".into()), t("turn on Developer mode, Load unpacked, pick", 12.5, TEXT2), code("chrome".into())]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .into()
        ),
        step(
            "3",
            row![t("Firefox: open", 12.5, TEXT2), code("about:debugging".into()), t("This Firefox, Load Temporary Add-on, pick", 12.5, TEXT2), code("firefox/manifest.json".into())]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .into()
        ),
        row![
            t("Extension id", 12.0, TEXT3),
            one_line(i.extension_id.clone(), 11.5, TEXT2, MONO),
            hfill(),
            button(one_line("Copy chrome://extensions", 12.0, TEXT2, INTER_MEDIUM))
                .padding([4, 8])
                .style(theme::link_btn)
                .on_press(Message::CopyLink("chrome://extensions".into())),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(12);
    let extension = section(Icon::File, "Load the extension", None, load.into());

    let kinds = row![code("magnet:".into()), code(".torrent".into()), code("torust://add?url=…".into())].spacing(8).wrap();
    let handler_note = if cfg!(target_os = "macos") {
        "torust.app declares these. Make it the default to open them from your browser and Finder."
    } else if cfg!(windows) {
        "Registers torust for your account, then opens Default apps so you can pick it."
    } else {
        "Writes torust.desktop to ~/.local/share/applications and sets it as the default with xdg-mime."
    };
    let handlers = section(
        Icon::Link,
        "Links and files",
        Some(pill(Some(Icon::Check), "Make torust the default", Some(Message::RegisterHandlers), theme::tonal, TEXT).into()),
        column![
            kinds,
            t(handler_note, 13.0, TEXT2),
            row![icon_w(Icon::Shield, 14.0, TAN, 2.0), t("Opened links never start on their own: torust asks first and shows where the file comes from.", 12.5, TEXT2)]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(14)
        .into(),
    );

    let col = column![
        header("Integration", t("Browser extension, links and file types", 13.0, TEXT2).into(), None),
        browsers,
        extension,
        handlers,
    ]
    .spacing(16)
    .max_width(760);
    vscroll(container(col).padding(Padding { top: 30.0, right: 24.0, bottom: 32.0, left: 32.0 })).height(FILL).into()
}

/// Settings: connections per direct download and the shared speed cap.
pub fn http_settings<'a>(s: &'a State, field: fn(&'static str, &'static str, El<'a>) -> El<'a>) -> El<'a> {
    let inp = |ph: &'static str, v: &str, f: fn(String) -> Message| -> El<'static> {
        text_input(ph, v).on_input(f).on_submit(Message::SaveSettings).padding([11, 16]).size(14).font(INTER).style(theme::input).into()
    };
    row![
        field(
            "Connections per download",
            "1-32. More connections split a file into more parts. New downloads use it.",
            container(inp("16", &s.form.http_connections, Message::FormHttpConnections)).width(140).into()
        ),
        field(
            "Speed limit",
            "For direct downloads, shared by all of them. Empty = no limit. e.g. 5MB.",
            container(inp("No limit", &s.form.http_speed_limit, Message::FormHttpLimit)).width(160).into()
        ),
    ]
    .spacing(24)
    .into()
}
