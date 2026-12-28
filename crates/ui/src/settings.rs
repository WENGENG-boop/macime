//! The user's choices, in settings.txt as `name value` lines. The settings window writes
//! the file; macime-server notices the change before the next word is typed.
use crate::Theme;
use std::path::{Path, PathBuf};

/// The folder with the dictionaries: MACIME_ROOT, or the nearest one around this program, which is
/// its own folder once installed and the project folder while developing.
pub fn root() -> PathBuf {
    if let Some(root) = std::env::var_os("MACIME_ROOT") {
        return root.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let found = exe.ancestors().skip(1).find(|d| d.join("data/shared").is_dir());
    found.or(exe.parent()).unwrap_or(Path::new("")).to_path_buf()
}

/// The folder for the user's own files, made if it is not there yet.
pub fn user(root: &Path) -> PathBuf {
    let dir = engine::user_dir(root);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn file(user: &Path) -> PathBuf {
    user.join("settings.txt")
}

/// Why macime-server could not start, for the settings window to show. Gone once it runs.
pub fn trouble(user: &Path) -> PathBuf {
    user.join("trouble.txt")
}

pub const SIZES: [f32; 4] = [0.88, 1.0, 1.2, 1.4];
pub const PAGES: [usize; 5] = [5, 6, 7, 8, 9];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// 0 follows Windows, 1 light, 2 dark.
    pub look: usize,
    /// Position in SIZES.
    pub size: usize,
    /// Candidates per page.
    pub page: usize,
    pub shift: bool,
    pub chinese_punct: bool,
    /// Let the local model reorder candidates.
    pub smart: bool,
    pub stats: bool,
    /// In English mode, suggest the word being typed under the caret (Tab takes it).
    pub predict: bool,
    /// Tab after typing Chinese translates it, once a service is set up (see translate.rs).
    pub translate: bool,
    /// Press Enter after the translation.
    pub translate_send: bool,
    /// Ask once a day whether there is a new version (see update.rs).
    pub update: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { look: 0, size: 1, page: 9, shift: true, chinese_punct: true, smart: true, stats: true, predict: true, translate: true, translate_send: true, update: true }
    }
}

impl Settings {
    /// Anything missing or unreadable keeps its default.
    pub fn load(file: &Path) -> Settings {
        Settings::parse(&std::fs::read_to_string(file).unwrap_or_default())
    }

    fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((name, value)) = line.split_once(' ') else { continue };
            let Ok(v) = value.trim().parse::<usize>() else { continue };
            match name {
                "look" if v < 3 => s.look = v,
                "size" if v < SIZES.len() => s.size = v,
                "page" if PAGES.contains(&v) => s.page = v,
                "shift" => s.shift = v != 0,
                "chinese_punct" => s.chinese_punct = v != 0,
                "smart" => s.smart = v != 0,
                "stats" => s.stats = v != 0,
                "predict" => s.predict = v != 0,
                "translate" => s.translate = v != 0,
                "translate_send" => s.translate_send = v != 0,
                "update" => s.update = v != 0,
                _ => {}
            }
        }
        s
    }

    fn text(&self) -> String {
        format!(
            "look {}\nsize {}\npage {}\nshift {}\nchinese_punct {}\nsmart {}\nstats {}\npredict {}\ntranslate {}\ntranslate_send {}\nupdate {}\n",
            self.look, self.size, self.page, self.shift as u8, self.chinese_punct as u8, self.smart as u8, self.stats as u8, self.predict as u8,
            self.translate as u8, self.translate_send as u8, self.update as u8
        )
    }

    /// Write then rename, so the server never reads half a file.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, self.text())?;
        std::fs::rename(&tmp, file)
    }

    pub fn theme(&self) -> Theme {
        match self.look {
            1 => Theme::light(),
            2 => Theme::dark(),
            _ => Theme::system(),
        }
    }

    pub fn scale(&self) -> f32 {
        SIZES[self.size]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Settings { look: 2, size: 3, page: 5, shift: false, chinese_punct: false, smart: false, stats: false, predict: false, translate: false, translate_send: false, update: false };
        assert_eq!(Settings::parse(&s.text()), s);
    }

    #[test]
    fn bad_values_keep_defaults() {
        assert_eq!(Settings::parse("look 9\npage 0\nsize x\nnonsense\nshift\n"), Settings::default());
    }
}