//! Interface language. English is the source language and the fallback;
//! other languages translate by looking the English text up in a table,
//! so a missing entry shows English instead of breaking. The choice lives
//! in config.json (`language`); without one, the system locale decides.
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    PtBr,
}

impl Lang {
    /// Config value ("en", "pt-BR", "pt_BR", "pt") to a language.
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        match s.as_str() {
            "en" | "en-us" | "english" => Some(Lang::En),
            "pt" | "pt-br" | "portuguese" | "português" | "portugues" => Some(Lang::PtBr),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::PtBr => "pt-BR",
        }
    }

    /// The language's own name, for pickers.
    pub fn label(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::PtBr => "Português (Brasil)",
        }
    }

    pub const ALL: [Lang; 2] = [Lang::En, Lang::PtBr];

    /// From the usual locale variables; English when nothing matches.
    pub fn system() -> Lang {
        for var in [
            "TORUST_LANGUAGE",
            "LC_ALL",
            "LC_MESSAGES",
            "LANG",
            "LANGUAGE",
        ] {
            if let Ok(v) = std::env::var(var) {
                for part in v.split(':') {
                    if let Some(l) = Lang::parse(part.split('.').next().unwrap_or(part)) {
                        return l;
                    }
                }
            }
        }
        Lang::En
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == Lang::PtBr as u8 {
        Lang::PtBr
    } else {
        Lang::En
    }
}

/// Translate interface text. The English source is the key.
pub fn tr(text: &'static str) -> &'static str {
    match current() {
        Lang::En => text,
        Lang::PtBr => PT_BR
            .binary_search_by(|(en, _)| en.cmp(&text))
            .map(|i| PT_BR[i].1)
            .unwrap_or(text),
    }
}

/// Translate a template with `{}` or `{name}` placeholders, filled in order.
pub fn trf(template: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = tr(template);
    let mut args = args.iter();
    while let Some(open) = rest.find('{') {
        if rest[open..].starts_with("{{") {
            out.push_str(&rest[..open + 1]);
            rest = &rest[open + 2..];
            continue;
        }
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        out.push_str(&rest[..open]);
        match args.next() {
            Some(a) => out.push_str(&a.to_string()),
            None => out.push_str(&rest[open..open + close + 1]),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

include!("i18n_pt_br.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted_with_unique_keys() {
        for w in PT_BR.windows(2) {
            assert!(
                w[0].0 < w[1].0,
                "out of order: {:?} then {:?}",
                w[0].0,
                w[1].0
            );
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        for (en, pt) in PT_BR {
            assert_eq!(
                en.matches('{').count(),
                pt.matches('{').count(),
                "placeholder count differs for {en:?}"
            );
        }
    }

    #[test]
    fn parse_and_fallback() {
        assert_eq!(Lang::parse("pt-BR"), Some(Lang::PtBr));
        assert_eq!(Lang::parse("pt_BR.UTF-8"), None);
        assert_eq!(Lang::parse("fr"), None);
        set(Lang::PtBr);
        assert_eq!(tr("Settings"), "Configurações");
        assert_eq!(tr("not a real string"), "not a real string");
        set(Lang::En);
        assert_eq!(tr("Settings"), "Settings");
    }
}
