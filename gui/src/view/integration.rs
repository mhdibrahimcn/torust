//! The Integration panel: AI agents (the MCP switches and setup), the
//! browser extension's connection per browser, where the extension lives and
//! how to load it, whether the inbox is live, and the OS link handlers
//! (magnet:, torust://, .torrent).
use super::*;
use iced::widget::column;
use torust::config::agents::{AgentPermissions, Permission};
use torust::http::browser::{Browser, HostState};

// ---- AI agents ---------------------------------------------------------------

/// An on / off switch (`live` false = can't be changed now).
fn switch<'a>(on: bool, live: bool) -> El<'a> {
    let knob = container(space()).width(16).height(16).style(theme::dot(if live { TEXT } else { TEXT3 }));
    container(knob)
        .width(36)
        .height(20)
        .padding(2)
        .align_x(if on { Horizontal::Right } else { Horizontal::Left })
        .align_y(Vertical::Center)
        .style(theme::switch_track(on, live))
        .into()
}

/// A labelled switch row: the whole row toggles.
fn switch_row<'a>(label: &'a str, hint: Option<&'a str>, on: bool, msg: Option<Message>) -> El<'a> {
    let live = msg.is_some();
    let mut text_col = column![tm(label, 14.0, if live { TEXT } else { TEXT3 })].spacing(3);
    if let Some(h) = hint {
        text_col = text_col.push(t(h, 12.5, TEXT3));
    }
    let line = row![container(text_col).width(FILL), switch(on, live)].spacing(16).align_y(Alignment::Center);
    button(line).padding([10, 12]).width(FILL).style(theme::link_btn).on_press_maybe(msg).into()
}

/// A shell argument as typed: quoted when it has spaces or shell characters.
pub fn shell_arg(s: &str) -> String {
    let plain = !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/\\:._-+@~".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('"', "\\\""))
    }
}

/// The MCP setup for each app: (name, hint, lines of (text, colour) runs,
/// what Copy copies).
pub fn connect_snippets(exe: &str) -> Vec<(&'static str, &'static str, Vec<Vec<(String, Color)>>, String)> {
    let cmd = |tool: &str| format!("{tool} mcp add torust -- {} mcp", shell_arg(exe));
    let shell = |c: String| vec![vec![("$ ".to_string(), ACCENT_TEXT), (c, TEXT)]];
    let exe_json = serde_json::to_string(exe).unwrap_or_default();
    let punct = |s: &str| (s.to_string(), TEXT2);
    let key = |s: &str| (format!("\"{s}\""), GREEN);
    let json_lines = vec![
        vec![punct("{ "), key("mcpServers"), punct(": {")],
        vec![punct("  "), key("torust"), punct(": { "), key("command"), punct(": "), (exe_json.clone(), AMBER), punct(", "), key("args"), punct(": ["), ("\"mcp\"".into(), AMBER), punct("] }")],
        vec![punct("} }")],
    ];
    let json_text = format!("{{ \"mcpServers\": {{\n  \"torust\": {{ \"command\": {exe_json}, \"args\": [\"mcp\"] }}\n}} }}");
    vec![
        ("Claude Code", torust::i18n::tr("run in a terminal"), shell(cmd("claude")), cmd("claude")),
        ("Codex", torust::i18n::tr("run in a terminal"), shell(cmd("codex")), cmd("codex")),
        ("Claude Desktop · Cursor", torust::i18n::tr("add to the app's MCP settings file"), json_lines, json_text),
    ]
}

/// Monospace advance per em, leaning wide so a clipped line never spills.
const MONO_ADVANCE: f32 = 0.61;
const TERM_SIZE: f32 = 12.5;

/// One snippet line: never wrapped; past the right edge it ends in "…".
fn term_line<'a>(runs: Vec<(String, Color)>) -> El<'a> {
    container(responsive(move |avail| {
        let max = ((avail.width / (TERM_SIZE * MONO_ADVANCE)).floor() as usize).max(4);
        let total: usize = runs.iter().map(|(s, _)| s.chars().count()).sum();
        let mut spans = Vec::new();
        let mut left = if total > max { max - 1 } else { usize::MAX };
        for (s, c) in &runs {
            let n = s.chars().count();
            if n <= left {
                spans.push(sp(s.clone(), *c, MONO));
                left = left.saturating_sub(n);
            } else {
                spans.push(sp(s.chars().take(left).collect::<String>(), *c, MONO));
                break;
            }
        }
        if total > max {
            spans.push(sp("…", TEXT3, MONO));
        }
        El::from(rich_text(spans).size(TERM_SIZE).wrapping(Wrapping::None))
    }))
    .width(FILL)
    .height((TERM_SIZE * 1.4).ceil())
    .clip(true)
    .into()
}

/// A terminal-style block: three dim dots on top, then the lines.
fn terminal<'a>(lines: Vec<Vec<(String, Color)>>) -> El<'a> {
    let dot = || container(space()).width(7).height(7).style(theme::dot(SWITCH_OFF));
    let mut body = Column::new().spacing(4);
    for l in lines {
        body = body.push(term_line(l));
    }
    container(column![row![dot(), dot(), dot()].spacing(6), body].spacing(10))
        .padding(Padding { top: 10.0, right: 14.0, bottom: 12.0, left: 14.0 })
        .width(FILL)
        .clip(true)
        .style(theme::terminal)
        .into()
}

fn agent_status<'a>(s: &State) -> El<'a> {
    match (&s.agent_status, s.prefs.agents.enabled) {
        (_, false) => state_word(torust::i18n::tr("Off"), TEXT3, Mark::Ring),
        (AgentStatus::Ready, true) => {
            let n = s.agents_connected;
            let w = match n {
                0 => torust::i18n::tr("Ready").to_string(),
                1 => torust::i18n::tr("Ready · 1 agent connected").to_string(),
                n => torust::i18n::trf("Ready · {n} agents connected", &[&n]),
            };
            state_word(w, GREEN, Mark::Dot)
        }
        (AgentStatus::Failed(e), true) => row![
            container(space()).width(6).height(6).style(theme::dot(RED_TEXT)),
            container(t(torust::i18n::trf("The local API could not start: {e}", &[&e]), 13.0, RED_TEXT)).width(FILL),
        ]
        .spacing(7)
        .align_y(Alignment::Center)
        .into(),
        (_, true) => state_word(torust::i18n::tr("Starting…"), TEXT2, Mark::Ring),
    }
}

/// What each switch is for (the label is `Permission::label`).
const SWITCHES: [(Permission, &str); 7] = [
    (Permission::Search, "Look up torrents across your sources"),
    (Permission::Add, "Magnets, .torrent links and web links"),
    (Permission::See, "List, progress, and each file's %"),
    (Permission::PauseResume, "Stop and restart downloads"),
    (Permission::Remove, "Keeps the files"),
    (Permission::DeleteFiles, "Remove can also delete what was downloaded"),
    (Permission::Limits, "Global and per-torrent download and upload caps"),
];

pub fn agents_section(s: &State) -> El<'_> {
    let p = s.prefs.agents;
    let set = move |perm: Option<Permission>| {
        let mut x: AgentPermissions = p;
        match perm {
            None => x.enabled = !x.enabled,
            Some(k) => x.set(k, !x.get(k)),
        }
        Message::AgentPerms(x)
    };
    let master_row = row![
        column![tm(torust::i18n::tr("Allow AI agents"), 15.0, TEXT), agent_status(s)].spacing(6).width(FILL),
        switch(p.enabled, true),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    let master = container(button(master_row).padding([14, 16]).width(FILL).style(theme::link_btn).on_press(set(None))).style(theme::well(R_MD));

    let mut rows = Column::new();
    for (n, (perm, hint)) in SWITCHES.iter().enumerate() {
        if n > 0 {
            rows = rows.push(hline());
        }
        // deleting files only means something while Remove is on
        let live = p.enabled && (*perm != Permission::DeleteFiles || p.remove);
        let on = p.get(*perm) && (*perm != Permission::DeleteFiles || p.remove);
        rows = rows.push(switch_row(perm.label(), Some(torust::i18n::tr(hint)), on, live.then(|| set(Some(*perm)))));
    }
    let can_do = column![tm(torust::i18n::tr("What agents can do"), 13.5, TEXT2), container(rows).padding(4).style(theme::well(R_MD))].spacing(10);

    let exe = s.integration.exe.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "torust-gui".into());
    let mut apps = Column::new().spacing(16);
    for (name, hint, lines, copy) in connect_snippets(&exe) {
        let head = row![
            one_line(name, 14.0, TEXT, INTER_MEDIUM),
            ell(hint.to_string(), 12.5, TEXT3, INTER),
            pill_sm(Some(Icon::Copy), torust::i18n::tr("Copy"), Some(Message::CopyCommand(copy)), theme::tonal, TEXT),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        apps = apps.push(column![head, terminal(lines)].spacing(8));
    }
    let connect = column![
        tm(torust::i18n::tr("Connect an app"), 13.5, TEXT2),
        t(torust::i18n::tr("Restart the app after adding torust. It starts torust when needed; downloads keep going after the chat ends."), 12.5, TEXT3),
        apps,
    ]
    .spacing(10);

    section(
        torust::i18n::tr("AI agents (MCP)"),
        None,
        column![
            t(torust::i18n::tr("Let AI apps like Claude, Cursor and Codex search, add and control your downloads. They talk only to torust on this computer."), 13.0, TEXT2),
            master,
            can_do,
            connect,
        ]
        .spacing(20)
        .into(),
    )
}

/// Connection state as a dot and a word.
fn state_text<'a>(st: HostState) -> El<'a> {
    match st {
        HostState::Installed => state_word(torust::i18n::tr("Connected"), GREEN, Mark::Dot),
        HostState::NotInstalled => state_word(torust::i18n::tr("Not connected"), TEXT3, Mark::Ring),
        HostState::LauncherMissing => state_word(torust::i18n::tr("Launcher missing"), RED_TEXT, Mark::Dot),
        HostState::OtherExtension => state_word(torust::i18n::tr("Other extension id"), TEXT2, Mark::Icon(Icon::Alert)),
        HostState::Unreadable => state_word(torust::i18n::tr("Broken manifest"), RED_TEXT, Mark::Dot),
    }
}

fn browser_row<'a>(s: &'a State, b: Browser, st: HostState) -> El<'a> {
    let busy = s.integration_busy;
    let action: El<'a> = match st {
        HostState::Installed => pill_sm(Some(Icon::X), torust::i18n::tr("Remove"), (!busy).then(|| Message::RemoveBrowser(Some(b))), theme::tonal, TEXT).into(),
        HostState::NotInstalled => pill_sm(Some(Icon::Plus), torust::i18n::tr("Install"), (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
        _ => pill_sm(Some(Icon::Refresh), torust::i18n::tr("Repair"), (!busy).then(|| Message::InstallBrowser(Some(b))), theme::tonal, TEXT).into(),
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
        state_word(torust::i18n::tr("Inbox live"), GREEN, Mark::Dot)
    } else {
        state_word(torust::i18n::tr("Inbox idle"), TEXT3, Mark::Ring)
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
        pill_sm(Some(Icon::X), torust::i18n::tr("Remove all"), (!s.integration_busy).then_some(Message::RemoveBrowser(None)), theme::tonal, TEXT).into()
    } else {
        pill_sm(Some(Icon::Plus), torust::i18n::tr("Install all"), (!s.integration_busy).then_some(Message::InstallBrowser(None)), theme::tonal, TEXT).into()
    };

    let mut rows = Column::new();
    if !i.loaded {
        rows = rows.push(t(torust::i18n::tr("Checking your browsers…"), 13.0, TEXT2));
    }
    for (n, (b, st)) in i.browsers.iter().enumerate() {
        if n > 0 {
            rows = rows.push(hline());
        }
        rows = rows.push(browser_row(s, *b, *st));
    }
    let how = t(
        torust::i18n::tr("The extension catches a download in your browser and hands its link, file name and that site's cookies to torust through a small native host. The app picks it up from its inbox and downloads it with many connections."),
        13.0,
        TEXT2,
    );
    let browsers = section(
        torust::i18n::tr("Browser extension"),
        Some(row![live_badge(i.inbox_live), install_all].spacing(16).align_y(Alignment::Center).into()),
        column![how, container(rows).padding(4).style(theme::well(R_MD))].spacing(16).into(),
    );

    let dir_text = i.extension_dir.as_ref().map(|d| short_dir(&d.to_string_lossy())).unwrap_or_else(|| torust::i18n::tr("extension/ in the torust source").into());
    let reveal: Option<Message> = i.extension_dir.clone().map(|d| Message::OpenFolder(d.to_string_lossy().into_owned()));
    let build: El<'_> = if i.extension_ready {
        step("1", t(torust::i18n::tr("Ready to load: this folder holds the chrome and firefox builds."), 13.0, TEXT2).into())
    } else {
        step("1", row![t(torust::i18n::tr("Build it once:"), 13.0, TEXT2), code("sh extension/build.sh".into())].spacing(8).align_y(Alignment::Center).wrap().into())
    };
    let load = column![
        row![
            icon(Icon::Folder, 16.0, TEXT3),
            fit(one_line(clip(&dir_text, 56), 12.5, TEXT, MONO)),
            pill_sm(Some(Icon::Folder), torust::i18n::tr("Reveal"), reveal, theme::tonal, TEXT),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        build,
        step(
            "2",
            row![t(torust::i18n::tr("Chrome, Edge, Brave: open"), 13.0, TEXT2), code("chrome://extensions".into()), t(torust::i18n::tr("turn on Developer mode, Load unpacked, pick"), 13.0, TEXT2), code("chrome".into())]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .into()
        ),
        step(
            "3",
            row![t(torust::i18n::tr("Firefox: open"), 13.0, TEXT2), code("about:debugging".into()), t(torust::i18n::tr("This Firefox, Load Temporary Add-on, pick"), 13.0, TEXT2), code("firefox/manifest.json".into())]
                .spacing(8)
                .align_y(Alignment::Center)
                .wrap()
                .into()
        ),
        row![
            t(torust::i18n::tr("Extension id"), 12.0, TEXT3),
            one_line(i.extension_id.clone(), 11.5, TEXT2, MONO),
            hfill(),
            button(one_line(torust::i18n::tr("Copy chrome://extensions"), 12.0, TEXT2, INTER_MEDIUM))
                .padding([4, 8])
                .style(theme::link_btn)
                .on_press(Message::CopyLink("chrome://extensions".into())),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(12);
    let extension = section(torust::i18n::tr("Load the extension"), None, load.into());

    let kinds = row![code("magnet:".into()), code(".torrent".into()), code("torust://add?url=…".into())].spacing(8).wrap();
    let handler_note = if cfg!(target_os = "macos") {
        torust::i18n::tr("torust.app declares these. Make it the default to open them from your browser and Finder.")
    } else if cfg!(windows) {
        torust::i18n::tr("Registers torust for your account, then opens Default apps so you can pick it.")
    } else {
        torust::i18n::tr("Writes torust.desktop to ~/.local/share/applications and sets it as the default with xdg-mime.")
    };
    let handlers = section(
        torust::i18n::tr("Links and files"),
        Some(pill_sm(Some(Icon::Check), torust::i18n::tr("Make torust the default"), Some(Message::RegisterHandlers), theme::tonal, TEXT).into()),
        column![
            kinds,
            t(handler_note, 13.0, TEXT2),
            row![icon_w(Icon::Shield, 14.0, TEXT3, 2.0), t(torust::i18n::tr("Opened links never start on their own: torust asks first and shows where the file comes from."), 13.0, TEXT2)]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(14)
        .into(),
    );

    let col = column![
        header(torust::i18n::tr("Integration"), t(torust::i18n::tr("AI agents, browser extension, links and file types"), 14.0, TEXT2).into(), None),
        agents_section(s),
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
            torust::i18n::tr("Connections per download"),
            torust::i18n::tr("1-32. More connections split a file into more parts. New downloads use it."),
            container(inp("16", &s.form.http_connections, Message::FormHttpConnections)).width(140).into()
        ),
        field(
            torust::i18n::tr("Speed limit"),
            torust::i18n::tr("For direct downloads, shared by all of them, per second, e.g. 5MB. Empty = no limit."),
            container(inp(torust::i18n::tr("No limit"), &s.form.http_speed_limit, Message::FormHttpLimit)).width(160).into()
        ),
    ]
    .spacing(24)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_snippets_copy_what_they_show() {
        let mac = "/Applications/torust.app/Contents/MacOS/torust-gui";
        let v = connect_snippets(mac);
        assert_eq!(v[0].3, format!("claude mcp add torust -- {mac} mcp"));
        assert_eq!(v[1].3, format!("codex mcp add torust -- {mac} mcp"));
        // the shown line is the prompt plus exactly what Copy copies
        let shown: String = v[0].2[0].iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(shown, format!("$ {}", v[0].3));
        let win = r"C:\Program Files\torust\torust-gui.exe";
        let v = connect_snippets(win);
        assert_eq!(v[0].3, format!("claude mcp add torust -- \"{win}\" mcp"));
        let j: serde_json::Value = serde_json::from_str(&v[2].3).unwrap();
        assert_eq!(j["mcpServers"]["torust"]["command"], win);
        assert_eq!(j["mcpServers"]["torust"]["args"], serde_json::json!(["mcp"]));
        let shown: String = v[2].2.iter().map(|l| l.iter().map(|(s, _)| s.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&shown).unwrap(), j);
        assert_eq!(shell_arg("/home/a b/torust-gui"), "\"/home/a b/torust-gui\"");
    }
}
