//! Messages between the text service (a DLL inside each application) and macime-server.
//!
//! One request and one reply per pipe message, as UTF-8 text with tab-separated fields.
//! The server is the only process that loads the dictionary, the model and the user's data;
//! the DLL only forwards keys and applies what comes back.

/// COM class of the text service, and its Simplified Chinese input profile.
pub const CLSID: u128 = 0xbaea65c5_5a50_4064_a2a6_8092df0b7086;
pub const PROFILE: u128 = 0xb9745c35_7fe5_4c58_9dab_47be92054ea9;
/// zh-CN
pub const LANGID: u16 = 0x0804;
/// As shown in the Windows input method list.
pub const NAME: &str = "macime 拼音";

/// The form InstallLayoutOrTip takes: "0804:{CLSID}{PROFILE}".
pub fn tip_id() -> String {
    let g = |v: u128| {
        let h = format!("{v:032X}");
        format!("{{{}-{}-{}-{}-{}}}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
    };
    format!("{LANGID:04X}:{}{}", g(CLSID), g(PROFILE))
}

/// The pipe of the server in Windows session `session`. MACIME_PIPE names another one, for tests
/// that must not touch the user's own server and data.
pub fn pipe_name(session: u32) -> String {
    match std::env::var("MACIME_PIPE") {
        Ok(tag) => format!(r"\\.\pipe\macime.{session}.{tag}"),
        Err(_) => format!(r"\\.\pipe\macime.{session}"),
    }
}

/// The class of a window of ours. The one of a test is another, so that it never finds the user's.
pub fn class(name: &str) -> String {
    match std::env::var("MACIME_PIPE") {
        Ok(tag) => format!("{name}.{tag}"),
        Err(_) => name.into(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// A key the text service has taken. `ch` is the character it types, 0 if none.
    Key { vk: u16, ch: u32 },
    /// The text before the caret in this line as far as we saw it typed, sent before the first letter
    /// of a composition: digits, deletions and Enter go to the application and not through here.
    /// It only decides which words come first, stays in memory and is never written down.
    Before { text: String },
    /// Where the composition sits on screen, in physical pixels.
    Caret { left: i32, top: i32, right: i32, bottom: i32 },
    /// Switch between Chinese and plain letters: commit what is typed as plain letters.
    Toggle,
    /// Shift was tapped alone. handled = false means the user turned this off: change nothing.
    /// Otherwise as Toggle.
    Shift,
    /// Open the settings window.
    Settings,
    /// The mode is now this: show it for a moment next to the caret (all zero: place unknown).
    Mode { ascii: bool, left: i32, top: i32, right: i32, bottom: i32 },
    /// The composition ended outside our control (focus moved, the application cancelled it).
    Reset,
    /// Typing plain letters: the text before the caret in this line (at most a few hundred
    /// characters; `start`: it begins at the start of the line or document), and where the word
    /// being typed is on screen. The reply's `commit` is the whole word to suggest, `preedit` the
    /// letters already typed; both empty when there is nothing to suggest. The server shows the
    /// hint itself. The text is used for this guess only and never kept. `arrow`: the right arrow
    /// takes the hint, not Tab.
    Context { start: bool, arrow: bool, left: i32, top: i32, right: i32, bottom: i32, text: String },
    /// Hide the English hint.
    NoHint,
    /// Is translating set up? The reply's `handled` says so. Its `commit` is what voice input has
    /// just typed in this window, if it is Chinese: not every program shows us such text as keys.
    CanTranslate,
    /// Translate `text`, the characters just before the caret, into English; then the server
    /// types the translation over them and, with `send`, presses Enter. `handled` = begun.
    Translate { send: bool, text: String },
    /// The user went on typing, sent the line or left: do not type the translation, and forget
    /// what voice input typed.
    StopTranslate,
}

/// The longest message either way, in bytes.
pub const MESSAGE: usize = 32768;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reply {
    /// false: the key should have gone to the application.
    pub handled: bool,
    /// Still composing after this key.
    pub composing: bool,
    /// Text to put into the document.
    pub commit: String,
    /// Text to show, underlined, as the composition.
    pub preedit: String,
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Request {
    pub fn encode(&self) -> String {
        match self {
            Request::Key { vk, ch } => format!("K\t{vk}\t{ch}"),
            Request::Before { text } => format!("B\t{}", clean(text)),
            Request::Caret { left, top, right, bottom } => format!("C\t{left}\t{top}\t{right}\t{bottom}"),
            Request::Toggle => "T".into(),
            Request::Shift => "S".into(),
            Request::Settings => "O".into(),
            Request::Mode { ascii, left, top, right, bottom } => format!("M\t{}\t{left}\t{top}\t{right}\t{bottom}", *ascii as u8),
            Request::Reset => "R".into(),
            Request::Context { start, arrow, left, top, right, bottom, text } => {
                format!("X\t{}\t{left}\t{top}\t{right}\t{bottom}\t{}", *start as u8 | (*arrow as u8) << 1, text.replace('\t', " "))
            }
            Request::NoHint => "N".into(),
            Request::CanTranslate => "Q".into(),
            Request::Translate { send, text } => format!("L\t{}\t{}", *send as u8, text.replace('\t', " ")),
            Request::StopTranslate => "P".into(),
        }
    }

    pub fn decode(s: &str) -> Option<Request> {
        if let Some(rest) = s.strip_prefix("X\t") {
            let f: Vec<&str> = rest.splitn(6, '\t').collect();
            let [a, l, t, r, b, text] = f[..] else { return None };
            // One number for both flags: programs still running an older DLL send 0 or 1.
            let flags: u8 = a.parse().ok()?;
            return Some(Request::Context {
                start: flags & 1 != 0,
                arrow: flags & 2 != 0,
                left: l.parse().ok()?,
                top: t.parse().ok()?,
                right: r.parse().ok()?,
                bottom: b.parse().ok()?,
                text: text.to_owned(),
            });
        }
        if let Some((send, text)) = s.strip_prefix("L\t").and_then(|r| r.split_once('\t')) {
            return Some(Request::Translate { send: send == "1", text: text.to_owned() });
        }
        if let Some(text) = s.strip_prefix("B\t") {
            return Some(Request::Before { text: text.to_owned() });
        }
        let f: Vec<&str> = s.split('\t').collect();
        Some(match f[..] {
            ["K", vk, ch] => Request::Key { vk: vk.parse().ok()?, ch: ch.parse().ok()? },
            ["C", l, t, r, b] => Request::Caret { left: l.parse().ok()?, top: t.parse().ok()?, right: r.parse().ok()?, bottom: b.parse().ok()? },
            ["T"] => Request::Toggle,
            ["S"] => Request::Shift,
            ["O"] => Request::Settings,
            ["M", a, l, t, r, b] => Request::Mode { ascii: a == "1", left: l.parse().ok()?, top: t.parse().ok()?, right: r.parse().ok()?, bottom: b.parse().ok()? },
            ["R"] => Request::Reset,
            ["N"] => Request::NoHint,
            ["Q"] => Request::CanTranslate,
            ["P"] => Request::StopTranslate,
            _ => return None,
        })
    }
}

impl Reply {
    pub fn encode(&self) -> String {
        format!("{}\t{}\t{}\t{}", self.handled as u8, self.composing as u8, clean(&self.commit), clean(&self.preedit))
    }

    pub fn decode(s: &str) -> Option<Reply> {
        let mut f = s.splitn(4, '\t');
        Some(Reply {
            handled: f.next()? == "1",
            composing: f.next()? == "1",
            commit: f.next()?.to_owned(),
            preedit: f.next()?.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for r in [Request::Key { vk: 0x41, ch: 'a' as u32 }, Request::Before { text: "看到158".into() }, Request::Before { text: String::new() }, Request::Caret { left: -5, top: 2, right: 3, bottom: 40 }, Request::Toggle, Request::Shift, Request::Settings, Request::Mode { ascii: true, left: -9, top: 1, right: 2, bottom: 3 }, Request::Reset, Request::NoHint, Request::CanTranslate, Request::StopTranslate, Request::Translate { send: true, text: "明天见 ok".into() }, Request::Context { start: true, arrow: true, left: 1, top: -2, right: 3, bottom: 4, text: "I said\nhi to".into() }] {
            assert_eq!(Request::decode(&r.encode()), Some(r));
        }
        let r = Reply { handled: true, composing: false, commit: "你好\tok".into(), preedit: "".into() };
        let back = Reply::decode(&r.encode()).unwrap();
        assert_eq!(back.commit, "你好 ok");
        assert!(back.handled && !back.composing && back.preedit.is_empty());
    }
}
