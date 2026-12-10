//! Single-line text input (ports components/TextField.tsx). Cursor counts chars.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextField {
    chars: Vec<char>,
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldEvent {
    None,
    Changed,
    Submit(String),
    ExitDown,
    ExitLeft,
}

fn is_space(c: char) -> bool {
    c == ' '
}

impl TextField {
    pub fn new(value: &str) -> Self {
        let chars: Vec<char> = value.chars().collect();
        let cursor = chars.len();
        Self { chars, cursor }
    }
    pub fn value(&self) -> String {
        self.chars.iter().collect()
    }
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }
    pub fn len(&self) -> usize {
        self.chars.len()
    }
    pub fn chars(&self) -> &[char] {
        &self.chars
    }

    fn word_left(&self, mut i: usize) -> usize {
        while i > 0 && is_space(self.chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && !is_space(self.chars[i - 1]) {
            i -= 1;
        }
        i
    }
    fn word_right(&self, mut i: usize) -> usize {
        let n = self.chars.len();
        while i < n && is_space(self.chars[i]) {
            i += 1;
        }
        while i < n && !is_space(self.chars[i]) {
            i += 1;
        }
        i
    }
    fn delete_range(&mut self, a: usize, b: usize) -> FieldEvent {
        if a >= b {
            return FieldEvent::None;
        }
        self.chars.drain(a..b);
        self.cursor = a;
        FieldEvent::Changed
    }

    /// Insert typed or pasted text; drops newlines and stray mouse/paste escapes.
    pub fn insert(&mut self, text: &str) -> FieldEvent {
        let clean: String = text
            .replace("\x1b[200~", "")
            .replace("\x1b[201~", "")
            .chars()
            .filter(|c| *c != '\r' && *c != '\n' && !c.is_control())
            .collect();
        if clean.is_empty() {
            return FieldEvent::None;
        }
        let at = self.cursor.min(self.chars.len());
        let new: Vec<char> = clean.chars().collect();
        let n = new.len();
        self.chars.splice(at..at, new);
        self.cursor = at + n;
        FieldEvent::Changed
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FieldEvent {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let meta = key.modifiers.contains(KeyModifiers::ALT) || key.modifiers.contains(KeyModifiers::SUPER);
        let len = self.chars.len();
        match key.code {
            KeyCode::Down | KeyCode::Tab | KeyCode::BackTab => FieldEvent::ExitDown,
            KeyCode::Up => FieldEvent::None,
            KeyCode::Enter => FieldEvent::Submit(self.value()),
            KeyCode::Home => {
                self.cursor = 0;
                FieldEvent::None
            }
            KeyCode::End => {
                self.cursor = len;
                FieldEvent::None
            }
            KeyCode::Left => {
                if ctrl || meta {
                    self.cursor = self.word_left(self.cursor);
                } else if self.cursor == 0 {
                    return FieldEvent::ExitLeft;
                } else {
                    self.cursor -= 1;
                }
                FieldEvent::None
            }
            KeyCode::Right => {
                self.cursor = if ctrl || meta { self.word_right(self.cursor) } else { (self.cursor + 1).min(len) };
                FieldEvent::None
            }
            KeyCode::Delete => {
                if ctrl || meta {
                    let e = self.word_right(self.cursor);
                    let c = self.cursor;
                    let ev = self.delete_range(c, e);
                    self.cursor = c;
                    ev
                } else if self.cursor < len {
                    let c = self.cursor;
                    let ev = self.delete_range(c, c + 1);
                    self.cursor = c;
                    ev
                } else {
                    FieldEvent::None
                }
            }
            KeyCode::Backspace => {
                if ctrl || meta {
                    let s = self.word_left(self.cursor);
                    self.delete_range(s, self.cursor)
                } else if self.cursor > 0 {
                    self.delete_range(self.cursor - 1, self.cursor)
                } else {
                    FieldEvent::None
                }
            }
            KeyCode::Char(c) if ctrl => match c {
                'u' => {
                    let had = !self.chars.is_empty();
                    self.chars.clear();
                    self.cursor = 0;
                    if had { FieldEvent::Changed } else { FieldEvent::None }
                }
                'w' | 'h' => {
                    let s = self.word_left(self.cursor);
                    self.delete_range(s, self.cursor)
                }
                'k' => self.delete_range(self.cursor, len),
                'a' => {
                    self.cursor = 0;
                    FieldEvent::None
                }
                'e' => {
                    self.cursor = len;
                    FieldEvent::None
                }
                _ => FieldEvent::None,
            },
            KeyCode::Char(c) if meta => {
                if c == 'd' {
                    let e = self.word_right(self.cursor);
                    let cur = self.cursor;
                    let ev = self.delete_range(cur, e);
                    self.cursor = cur;
                    ev
                } else if c == 'b' {
                    self.cursor = self.word_left(self.cursor);
                    FieldEvent::None
                } else if c == 'f' {
                    self.cursor = self.word_right(self.cursor);
                    FieldEvent::None
                } else {
                    FieldEvent::None
                }
            }
            KeyCode::Char(c) => self.insert(&c.to_string()),
            _ => FieldEvent::None,
        }
    }

    /// Visible window for `width` columns: (before-cursor, at-cursor, after).
    /// `None` at-cursor means the cursor sits past the end (draw a block).
    pub fn view(&self, width: usize) -> (String, Option<char>, String) {
        let w = width.max(1);
        let len = self.chars.len();
        let mut start = 0;
        if len + 1 > w && self.cursor + 1 >= w {
            start = self.cursor + 2 - w;
        }
        let end = (start + w).min(len);
        let cur = self.cursor.min(len);
        let before: String = self.chars[start.min(cur)..cur].iter().collect();
        let at = self.chars.get(cur).copied();
        let after: String = if cur < len { self.chars[cur + 1..end.max(cur + 1)].iter().collect() } else { String::new() };
        (before, at, after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    #[test]
    fn editing() {
        let mut f = TextField::new("hello world");
        assert_eq!(f.handle_key(ctrl('w')), FieldEvent::Changed);
        assert_eq!(f.value(), "hello ");
        f.insert("there");
        assert_eq!(f.value(), "hello there");
        f.handle_key(ctrl('a'));
        assert_eq!(f.cursor, 0);
        assert_eq!(f.handle_key(k(KeyCode::Left)), FieldEvent::ExitLeft);
        f.handle_key(k(KeyCode::Delete));
        assert_eq!(f.value(), "ello there");
        f.handle_key(ctrl('k'));
        assert_eq!(f.value(), "");
        f.insert("a\nb\r\x1b[200~c");
        assert_eq!(f.value(), "abc");
        assert_eq!(f.handle_key(k(KeyCode::Enter)), FieldEvent::Submit("abc".into()));
        assert_eq!(f.handle_key(k(KeyCode::Tab)), FieldEvent::ExitDown);
        f.handle_key(k(KeyCode::Backspace));
        assert_eq!(f.value(), "ab");
        f.handle_key(ctrl('u'));
        assert!(f.is_empty());
    }
    #[test]
    fn view_scrolls_with_cursor() {
        let f = TextField::new("abcdefghij");
        let (b, at, a) = f.view(5);
        assert_eq!((b.as_str(), at, a.as_str()), ("hij", None, ""));
        let mut g = TextField::new("abcdefghij");
        g.cursor = 1;
        let (b, at, a) = g.view(5);
        assert_eq!((b.as_str(), at, a.as_str()), ("a", Some('b'), "cde"));
    }
}
