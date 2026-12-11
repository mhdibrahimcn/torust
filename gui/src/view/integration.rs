//! The Integration panel: the browser extension's connection per browser,
//! where the extension lives and how to load it, whether the inbox is
//! live, and the OS link handlers (magnet:, torust://, .torrent).
use super::*;
use iced::widget::column;
use torust::http::browser::{Browser, HostState};

/// Connection state as a dot and a word.
fn state_text<'a>(st: HostState) -> El<'a> {
    match st {
        HostState::Installed => state_word("Connected", GREEN, Mark::Dot),
        HostState::NotInstalled => state_word("Not connected", TEXT3, Mark::Ring),
        HostState::LauncherMissing => state_word("Launcher missing", RED_TEXT, Mark::Dot),
        HostState::OtherExtension => state_word("Other extension id", TEXT2, Mark::Icon(Icon::Alert)),
        HostState::Unreadable => state_word("Broken manifest", RED_TEXT, Mark::Dot),
    }
}

fn browser_row<'a>(s: &'a State, b: Browser, st: HostState) -> El<'a> {
    let busy = s.integration_busy;
    let action: El<'a> = match st {
        HostState::Installed => pill_sm(Some(Icon::X), "Remove", (!busy).then(|| Message::RemoveBrowser(Some(b))), theme::tonal, TEXT).into(),
        HostState::NotInstalled => pill_sm(Some(Icon::Plus), "Install", (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
        _ => pill_sm(Some(Icon::Refresh), "Repair", (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
    };
    row![
        fit(one_line(b.label(), 14.5, TEXT, INTER_MEDIUM)),
        container(state_text(st)).width(170),
        container(action).width(Length::Fixed(100.0)).align_x(Horizontal::Right),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .padding([10, 12])
    .into()
}

fn live_badge<'a>(live: bool) -> El<'a> {
    if live {
        state_word("Inbox live", GREEN, Mark::Dot)
    } else {
        state_word("Inbox idle", TEXT3, Mark::Ring)
    }
}

/// A numbered step: a plain "1." numeral, no badge.
fn step<'a>(n: &'a str, body: El<'a>) -> El<'a> {
    row![container(one_line(format!("{n}."), 13.0, TEXT3, INTER_MEDIUM)).width(18), body].spacing(8).align_y(Alignment::Center).into()
}

fn code<'a>(s: String) -> El<'a> {
    container(one_line(s, 11.5, TEXT, MONO)).padding([3, 8]).style(theme::kbd).into()
}

pub fn integration_view(s: &State) -> El<'_> {
    let i = &s.integration;
    let all_installed = i.loaded && i.browsers.iter().all(|(_, st)| *st == HostState::Installed);
    let install_all: El<'_> = if all_installed {
        pill_sm(Some(Icon::X), "Remove all", (!s.integration_busy).then_some(Message::RemoveBrowser(None)), theme::tonal, TEXT).into()
    } else {
        pill_sm(Some(Icon::Plus), "Install all", (!s.integration_busy).then_some(Message::InstallBrowser(None)), theme::tonal, TEXT).into()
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
        "Browser extension",
        Some(row![live_badge(i.inbox_live), install_all].spacing(16).align_y(Alignment::Center).into()),
        column![how, container(rows).padding(4).style(theme::well(R_MD))].spacing(16).into(),
    );

    let dir_text = i.extension_dir.as_ref().map(|d| short_dir(&d.to_string_lossy())).unwrap_or_else(|| "extension/ in the torust source".into());
    let reveal: Option<Message> = i.extension_dir.clone().map(|d| Message::OpenFolder(d.to_string_lossy().into_owned()));
    let build: El<'_> = if i.extension_ready {
        step("1", t("Ready to load: this folder holds the chrome and firefox builds.", 13.0, TEXT2).into())
    } else {
        step("1", row![t("Build it once:", 13.0, TEXT2), code("sh extension/build.sh".into())].spacing(8).align_y(Alignment::Center).wrap().into())
    };
    let load = column![
        row![
            icon(Icon::Folder, 16.0, TEXT3),
            fit(one_line(clip(&dir_text, 56), 12.5, TEXT, MONO)),
            pill_sm(Some(Icon::Folder), "Reveal", reveal, theme::tonal, TEXT),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        build,
        step(
            "2",
            row![t("Chrome, Edge, Brave: open", 13.0, TEXT2), code("chrome://extensions".into()), t("turn on Developer mode, Load unpacked, pick", 13.0, TEXT2), code("chrome".into())]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .into()
        ),
        step(
            "3",
            row![t("Firefox: open", 13.0, TEXT2), code("about:debugging".into()), t("This Firefox, Load Temporary Add-on, pick", 13.0, TEXT2), code("firefox/manifest.json".into())]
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
    let extension = section("Load the extension", None, load.into());

    let kinds = row![code("magnet:".into()), code(".torrent".into()), code("torust://add?url=…".into())].spacing(8).wrap();
    let handler_note = if cfg!(target_os = "macos") {
        "torust.app declares these. Make it the default to open them from your browser and Finder."
    } else if cfg!(windows) {
        "Registers torust for your account, then opens Default apps so you can pick it."
    } else {
        "Writes torust.desktop to ~/.local/share/applications and sets it as the default with xdg-mime."
    };
    let handlers = section(
        "Links and files",
        Some(pill_sm(Some(Icon::Check), "Make torust the default", Some(Message::RegisterHandlers), theme::tonal, TEXT).into()),
        column![
            kinds,
            t(handler_note, 13.0, TEXT2),
            row![icon_w(Icon::Shield, 14.0, TEXT3, 2.0), t("Opened links never start on their own: torust asks first and shows where the file comes from.", 13.0, TEXT2)]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(14)
        .into(),
    );

    let col = column![
        header("Integration", t("Browser extension, links and file types", 14.0, TEXT2).into(), None),
        browsers,
        extension,
        handlers,
    ]
    .spacing(16)
    .max_width(PAGE_MAX);
    vscroll(container(col).padding(Padding { top: 26.0, right: PAGE_PAD, bottom: 32.0, left: PAGE_PAD })).height(FILL).into()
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
            "For direct downloads, shared by all of them, per second, e.g. 5MB. Empty = no limit.",
            container(inp("No limit", &s.form.http_speed_limit, Message::FormHttpLimit)).width(160).into()
        ),
    ]
    .spacing(24)
    .into()
}
