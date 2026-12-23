//! What AI agents (`torust mcp`) may do: gui.json `agents`, set on the
//! desktop app's Integration page. Every switch is on by default; `enabled`
//! off turns the app's local API off entirely. A daemon (`torust serve`) has
//! no such page and allows everything its token allows.
use serde::{Deserialize, Serialize};

/// One switch per kind of request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    Search,
    Add,
    See,
    PauseResume,
    Remove,
    DeleteFiles,
    Limits,
}

impl Permission {
    pub const ALL: [Permission; 7] =
        [Self::Search, Self::Add, Self::See, Self::PauseResume, Self::Remove, Self::DeleteFiles, Self::Limits];

    /// The switch's name in torust (and in errors an agent relays).
    pub fn label(self) -> &'static str {
        match self {
            Self::Search => crate::i18n::tr("Search"),
            Self::Add => crate::i18n::tr("Add downloads"),
            Self::See => crate::i18n::tr("See downloads"),
            Self::PauseResume => crate::i18n::tr("Pause and resume"),
            Self::Remove => crate::i18n::tr("Remove downloads"),
            Self::DeleteFiles => crate::i18n::tr("Delete files on remove"),
            Self::Limits => crate::i18n::tr("Change speed limits"),
        }
    }

    /// Wire name (API errors, gui.json key).
    pub fn key(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Add => "add",
            Self::See => "see",
            Self::PauseResume => "pauseResume",
            Self::Remove => "remove",
            Self::DeleteFiles => "deleteFiles",
            Self::Limits => "limits",
        }
    }
}

/// Where the switches live, for the errors an agent shows its user.
pub const WHERE: &str = "torust → Integration → AI agents";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentPermissions {
    /// "Allow AI agents": the local API runs at all.
    pub enabled: bool,
    pub search: bool,
    pub add: bool,
    /// List and details.
    pub see: bool,
    pub pause_resume: bool,
    /// Remove from the lists (files stay).
    pub remove: bool,
    /// Remove may also delete the downloaded files.
    pub delete_files: bool,
    pub limits: bool,
}

impl Default for AgentPermissions {
    fn default() -> Self {
        Self { enabled: true, search: true, add: true, see: true, pause_resume: true, remove: true, delete_files: true, limits: true }
    }
}

impl AgentPermissions {
    pub fn get(&self, p: Permission) -> bool {
        match p {
            Permission::Search => self.search,
            Permission::Add => self.add,
            Permission::See => self.see,
            Permission::PauseResume => self.pause_resume,
            Permission::Remove => self.remove,
            Permission::DeleteFiles => self.delete_files,
            Permission::Limits => self.limits,
        }
    }

    pub fn set(&mut self, p: Permission, on: bool) {
        let slot = match p {
            Permission::Search => &mut self.search,
            Permission::Add => &mut self.add,
            Permission::See => &mut self.see,
            Permission::PauseResume => &mut self.pause_resume,
            Permission::Remove => &mut self.remove,
            Permission::DeleteFiles => &mut self.delete_files,
            Permission::Limits => &mut self.limits,
        };
        *slot = on;
    }

    /// Allowed: the master switch and this one are on.
    pub fn allows(&self, p: Permission) -> bool {
        self.enabled && self.get(p)
    }

    /// Why `p` is refused, or None when it is allowed.
    pub fn refusal(&self, p: Permission) -> Option<String> {
        if !self.enabled {
            return Some(format!("AI agents are turned off in torust. Turn on \"Allow AI agents\" in {WHERE}."));
        }
        (!self.get(p)).then(|| format!("\"{}\" is turned off in {WHERE}. Ask the user to turn it on there.", p.label()))
    }
}

/// The saved switches (gui.json `agents`; defaults when absent or unreadable).
pub fn load() -> AgentPermissions {
    #[derive(Deserialize, Default)]
    struct Gui {
        #[serde(default)]
        agents: AgentPermissions,
    }
    super::read_json::<Gui>(&super::paths().config.join("gui.json")).unwrap_or_default().agents
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_files() {
        let d = AgentPermissions::default();
        assert!(Permission::ALL.iter().all(|p| d.allows(*p)));
        let p: AgentPermissions = serde_json::from_str(r#"{"deleteFiles":false}"#).unwrap();
        assert!(p.enabled && p.remove && !p.delete_files);
        assert!(p.refusal(Permission::DeleteFiles).unwrap().contains("\"Delete files on remove\" is turned off"));
        assert_eq!(p.refusal(Permission::Remove), None);
        let off = AgentPermissions { enabled: false, ..d };
        assert!(!off.allows(Permission::See));
        assert!(off.refusal(Permission::See).unwrap().contains("Allow AI agents"));
        let mut q = d;
        q.set(Permission::Limits, false);
        assert!(!q.get(Permission::Limits) && q.get(Permission::Add));
        assert_eq!(serde_json::to_value(d).unwrap()["pauseResume"], true);
    }
}
