//! New versions of macime, from the releases of its GitHub repository. macime-server asks once a
//! day which one is the newest, unless the user turned that off; the settings window asks when told
//! to, lists what has changed, and downloads and installs. Nothing about the user is sent.
//!
//! A release v1.2.3 has two installers, made by tools/release.ps1:
//!   macime-setup-1.2.3.exe            everything
//!   macime-update-1.2.3-<data>.exe    the programs only, for copies that have this <data> already
use crate::net::{request, target};
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use windows::Win32::Security::Cryptography::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The repository; a build for a test may look elsewhere.
const API: &str = match option_env!("MACIME_TEST_API") {
    Some(u) => u,
    None => "https://api.github.com/repos/WENGENG-boop/macime",
};
const FILES: &str = match option_env!("MACIME_TEST_FILES") {
    Some(u) => u,
    None => "https://github.com/WENGENG-boop/macime/releases/download/",
};
/// For people: all versions and their files.
pub const PAGE: &str = "https://github.com/WENGENG-boop/macime/releases";
const DAY: u64 = 24 * 3600;
const LOST: &str = "连不上 GitHub，检查一下网络";
const NONE: &str = "还没有发布过版本";
const ODD: &str = "看不懂 GitHub 的回答";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// What is new, a few short lines.
    pub notes: Vec<String>,
    url: String,
    pub size: u64,
    sha256: String,
}

/// A version that is out, for the list of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Past {
    pub version: String,
    /// Such as 2026-12-28.
    pub date: String,
    pub notes: Vec<String>,
}

/// What GitHub says.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The newest release if it is newer than this program; or why it cannot be had yet.
    pub new: Result<Option<Release>, String>,
    /// All of them, the newest first.
    pub all: Vec<Past>,
}

fn number(v: &str) -> Option<[u32; 3]> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let n = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(n)
}

pub fn newer(this: &str, than: &str) -> bool {
    matches!((number(this), number(than)), (Some(a), Some(b)) if a > b)
}

/// Ask GitHub which versions there are.
pub fn check(root: &Path) -> Result<Found, String> {
    // Which dictionaries and models are here; without this only the whole installer will do.
    let data = std::fs::read_to_string(root.join("data/version.txt")).unwrap_or_default();
    let mut all = vec![];
    let to = target(API, "releases").ok_or(LOST)?;
    let status = request(&to, "", None, 20, true, &mut |_, part| {
        all.extend_from_slice(part);
        all.len() < 4 << 20
    });
    match status.map_err(|_| LOST)? {
        Some(200) => read(&all, VERSION, data.trim()),
        Some(404) => Err(NONE.into()),
        Some(403 | 429) => Err("GitHub 说查得太频繁，过一会儿再试".into()),
        Some(status) => Err(format!("GitHub 返回错误 {status}")),
        None => Err(ODD.into()),
    }
}

/// The notes of a release: a few short lines, without the marks of Markdown.
fn notes(v: &serde_json::Value) -> Vec<String> {
    let lines = v["body"].as_str().unwrap_or_default().lines();
    lines.map(|l| l.trim_start_matches(['-', '*', '#', ' ']).trim().replace(['`', '*'], "")).filter(|l| !l.is_empty()).take(4).collect()
}

fn read(reply: &[u8], now: &str, data: &str) -> Result<Found, String> {
    let v: serde_json::Value = serde_json::from_slice(reply).map_err(|_| ODD)?;
    // Drafts and trial versions are not for everybody, nor are tags that name no version.
    let mut out: Vec<_> = v
        .as_array()
        .ok_or(ODD)?
        .iter()
        .filter(|r| r["draft"] != true && r["prerelease"] != true)
        .filter_map(|r| Some((r["tag_name"].as_str()?.trim_start_matches('v').to_string(), r)).filter(|(v, _)| number(v).is_some()))
        .collect();
    // GitHub sorts by the date of the commit.
    out.sort_by_key(|(v, _)| std::cmp::Reverse(number(v)));
    let (version, newest) = out.first().ok_or(NONE)?;
    let new = if newer(version, now) { release(version, newest, data).map(Some) } else { Ok(None) };
    let all = out.iter().map(|(v, r)| Past { version: v.clone(), date: r["published_at"].as_str().unwrap_or_default().chars().take(10).collect(), notes: notes(r) }).collect();
    Ok(Found { new, all })
}

fn release(version: &str, v: &serde_json::Value, data: &str) -> Result<Release, String> {
    let small = format!("macime-update-{version}-{data}.exe");
    let whole = format!("macime-setup-{version}.exe");
    let assets = v["assets"].as_array().ok_or(ODD)?;
    let find = |name: &str| assets.iter().find(|a| a["name"].as_str() == Some(name));
    let a = find(&small).or_else(|| find(&whole)).ok_or("新版本还没有安装包，过一会儿再试")?;
    let url = a["browser_download_url"].as_str().unwrap_or_default();
    let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_lowercase();
    // Run as administrator later: only from the one place, and only if we can tell it is whole.
    if !url.starts_with(FILES) || sha256.len() != 64 {
        return Err("新版本的安装包没有校验值，先不装".into());
    }
    Ok(Release { version: version.into(), notes: notes(v), url: url.into(), size: a["size"].as_u64().unwrap_or(0), sha256 })
}

/// The installer on disk, checked. Nobody can change the file while this is held.
pub struct Ready {
    file: PathBuf,
    _held: File,
}

impl Release {
    /// `progress` gets the bytes so far.
    pub fn download(&self, progress: &mut dyn FnMut(u64)) -> Result<Ready, String> {
        self.fetch(&std::env::temp_dir().join("macime-update"), progress)
    }

    fn fetch(&self, dir: &Path, progress: &mut dyn FnMut(u64)) -> Result<Ready, String> {
        let full = "没能写入下载的文件，看看磁盘是不是满了";
        std::fs::create_dir_all(dir).map_err(|_| full)?;
        let name = self.url.rsplit('/').next().unwrap_or_default();
        // Installers of before.
        for old in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if old.file_name() != *name {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let file = dir.join(name);
        if let Ok(ready) = self.ready(&file) {
            return Ok(ready);
        }
        let mut out = File::create(&file).map_err(|_| full)?;
        let (mut got, mut unwritten) = (0, false);
        let to = target(&self.url, "").ok_or(LOST)?;
        let status = request(&to, "", None, 30, true, &mut |status, part| {
            if status != 200 {
                return false;
            }
            unwritten = out.write_all(part).is_err();
            got += part.len() as u64;
            progress(got);
            !unwritten && got <= self.size
        });
        drop(out);
        let status = status.map_err(|_| "下载断了，再试一次")?;
        if unwritten {
            return Err(full.into());
        }
        if status.is_none() && got == 0 {
            return Err("GitHub 上没有取到安装包，过一会儿再试".into());
        }
        self.ready(&file)
    }

    fn ready(&self, file: &Path) -> Result<Ready, String> {
        // Others may read it meanwhile, and Windows run it, but not write to it.
        let mut held = File::options().read(true).share_mode(1).open(file).map_err(|_| "打不开下载的文件")?;
        if held.metadata().map(|m| m.len()).ok() != Some(self.size) || sha256(&mut held).as_deref() != Some(self.sha256.as_str()) {
            return Err("下载的文件不完整，再试一次".into());
        }
        Ok(Ready { file: file.into(), _held: held })
    }
}

impl Ready {
    /// Start the installer. It asks for administrator rights itself, closes our programs, and opens
    /// the settings window again when it is done.
    pub fn install(&self) -> Result<Child, String> {
        // A test stays out of the user's sight.
        let show = if std::env::var_os("MACIME_PIPE").is_some() { "/VERYSILENT" } else { "/SILENT" };
        Command::new(&self.file).args([show, "/SUPPRESSMSGBOXES", "/NORESTART"]).spawn().map_err(|e| format!("安装程序打不开：{e}"))
    }
}

fn sha256(file: &mut File) -> Option<String> {
    unsafe {
        let mut h = BCRYPT_HASH_HANDLE::default();
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).ok().ok()?;
        let mut buf = vec![0u8; 1 << 20];
        let mut whole = true;
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if BCryptHashData(h, &buf[..n], 0).is_ok() => {}
                _ => {
                    whole = false;
                    break;
                }
            }
        }
        let mut out = [0u8; 32];
        whole &= BCryptFinishHash(h, &mut out, 0).is_ok();
        let _ = BCryptDestroyHash(h);
        whole.then(|| out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// What the last look brought, in update.txt: shared by the server and the settings window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    /// When, in seconds since 1970.
    pub checked: u64,
    /// The newest version then.
    pub version: String,
    /// The last one the user was told about.
    pub told: String,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl News {
    pub fn load(user: &Path) -> News {
        let mut n = News::default();
        for line in std::fs::read_to_string(user.join("update.txt")).unwrap_or_default().lines() {
            match line.split_once(' ') {
                Some(("checked", v)) => n.checked = v.parse().unwrap_or(0),
                Some(("version", v)) => n.version = v.into(),
                Some(("told", v)) => n.told = v.into(),
                _ => {}
            }
        }
        n
    }

    pub fn save(&self, user: &Path) {
        let _ = std::fs::write(user.join("update.txt"), format!("checked {}\nversion {}\ntold {}\n", self.checked, self.version, self.told));
    }

    /// Note what a look found.
    pub fn found(&mut self, r: &Option<Release>) {
        self.checked = now();
        self.version = r.as_ref().map_or(VERSION.into(), |r| r.version.clone());
    }

    /// A newer version than this is out.
    pub fn waiting(&self) -> bool {
        newer(&self.version, VERSION)
    }

    /// Seconds until the next look; a clock that was wrong does not put it off for ever.
    pub fn due(&self) -> u64 {
        (self.checked + DAY).saturating_sub(now()).min(DAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(tag: &str, names: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({ "name": n, "size": 7, "digest": format!("sha256:{}", "AB".repeat(32)), "browser_download_url": format!("{FILES}{tag}/{n}") }))
            .collect();
        serde_json::json!({ "tag_name": tag, "draft": false, "prerelease": false, "published_at": "2026-12-28T13:29:14Z", "body": "## New\r\n\r\n- `Tab` works\n* more\n", "assets": assets })
    }

    fn reply(tag: &str, names: &[&str]) -> Vec<u8> {
        serde_json::json!([one(tag, names)]).to_string().into_bytes()
    }

    fn newest(reply: &[u8], now: &str, data: &str) -> Result<Option<Release>, String> {
        read(reply, now, data)?.new
    }

    #[test]
    fn versions() {
        assert!(newer("0.1.10", "0.1.9") && newer("v1.0.0", "0.9.9"));
        for (a, b) in [("0.1.0", "0.1.0"), ("0.1.0", "0.2.0"), ("", "0.1.0"), ("1.0", "0.1.0"), ("1.0.0.1", "0.1.0"), ("x.1.2", "0.1.0")] {
            assert!(!newer(a, b), "{a} {b}");
        }
    }

    #[test]
    fn picks_the_right_installer() {
        let both = reply("v0.2.0", &["macime-setup-0.2.0.exe", "macime-update-0.2.0-aa11.exe"]);
        let name = |data| newest(&both, "0.1.0", data).unwrap().unwrap().url.rsplit('/').next().unwrap().to_string();
        assert_eq!(name("aa11"), "macime-update-0.2.0-aa11.exe");
        // Other dictionaries, or a copy that does not say which.
        assert_eq!(name("bb22"), "macime-setup-0.2.0.exe");
        assert_eq!(name(""), "macime-setup-0.2.0.exe");
        let r = newest(&both, "0.1.0", "").unwrap().unwrap();
        assert_eq!(r.notes, ["New", "Tab works", "more"]);
        assert_eq!(r.sha256, "ab".repeat(32));
        assert_eq!(newest(&both, "0.2.0", ""), Ok(None));
        assert!(newest(&reply("v0.2.0", &["other.exe"]), "0.1.0", "").is_err());
        assert!(newest(b"<html>", "0.1.0", "").is_err());
        let elsewhere = String::from_utf8(both.clone()).unwrap().replace(FILES, "https://example.com/");
        assert!(newest(elsewhere.as_bytes(), "0.1.0", "").is_err());
        let unsure = String::from_utf8(both).unwrap().replace("sha256:", "md5:");
        assert!(newest(unsure.as_bytes(), "0.1.0", "").is_err());
    }

    #[test]
    fn lists_versions() {
        let part = |tag: &str, key: &str| {
            let mut r = one(tag, &["macime-setup-9.0.0.exe"]);
            r[key] = true.into();
            r
        };
        let all = serde_json::json!([one("v0.1.9", &[]), one("v0.1.10", &["macime-setup-0.1.10.exe"]), one("v0.1.0", &[]), part("v9.0.0", "draft"), part("v9.0.0", "prerelease"), one("models", &[])]);
        let f = read(all.to_string().as_bytes(), "0.1.9", "").unwrap();
        assert_eq!(f.all.iter().map(|p| p.version.as_str()).collect::<Vec<_>>(), ["0.1.10", "0.1.9", "0.1.0"]);
        assert_eq!((f.all[0].date.as_str(), f.all[0].notes.len()), ("2026-12-28", 3));
        assert_eq!(f.new.unwrap().unwrap().version, "0.1.10");
        // The list is there also while the newest one has no installer.
        let f = read(&reply("v0.2.0", &[]), "0.1.0", "").unwrap();
        assert!(f.new.is_err() && f.all.len() == 1);
        assert_eq!(read(b"[]", "0.1.0", "").unwrap_err(), NONE);
        assert_eq!(read(b"{\"message\": \"no\"}", "0.1.0", "").unwrap_err(), ODD);
    }

    #[test]
    fn downloads_only_what_was_promised() {
        let dir = std::env::temp_dir().join(format!("macime-update-test-{}", std::process::id()));
        let get = |status, body: &str, size, sha: &str| {
            let (url, t) = crate::net::tests::serve(status, body.into());
            let r = Release { version: "9.0.0".into(), notes: vec![], url: format!("{url}/a.exe"), size, sha256: sha.into() };
            let done = r.fetch(&dir, &mut |_| {});
            (done.map(|d| std::fs::read(&d.file).unwrap()), t)
        };
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let (bad, t) = get("200 OK", "abd", 3, abc);
        t.join().unwrap();
        assert!(bad.unwrap_err().contains("不完整"));
        let (long, t) = get("200 OK", "abcabc", 3, abc);
        t.join().unwrap();
        assert!(long.is_err());
        let (none, t) = get("404 Not Found", "abc", 3, abc);
        t.join().unwrap();
        assert!(none.is_err());
        let (good, t) = get("200 OK", "abc", 3, abc);
        t.join().unwrap();
        assert_eq!(good.unwrap(), b"abc");
        // Held, the file cannot be swapped; and once whole it is not downloaded again.
        let r = Release { version: "9.0.0".into(), notes: vec![], url: "http://127.0.0.1:9/a.exe".into(), size: 3, sha256: abc.into() };
        let held = r.fetch(&dir, &mut |_| {}).unwrap();
        assert!(File::create(dir.join("a.exe")).is_err() && std::fs::remove_file(dir.join("a.exe")).is_err());
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn news() {
        let dir = std::env::temp_dir().join(format!("macime-news-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(News::load(&dir).due(), 0);
        let mut n = News { told: "0.0.9".into(), ..Default::default() };
        n.found(&None);
        n.save(&dir);
        let back = News::load(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back, n);
        assert!(!back.waiting() && back.due() > DAY - 60);
        assert!(News { version: "99.0.0".into(), ..Default::default() }.waiting());
        assert_eq!(News { checked: now() + 90 * DAY, ..Default::default() }.due(), DAY);
    }
}