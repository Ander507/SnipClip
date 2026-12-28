//! Finds ffmpeg, which records, plays back and converts video, and downloads it only when the
//! user says so.
//!
//! It used to be fetched at the first start without asking: whatever was newest that day, run
//! without a check. Now it is one fixed version, and a file that differs from it by a single
//! byte is deleted unopened.

use parking_lot::Mutex;
use serde::Serialize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

struct Package {
    version: &'static str,
    url: String,
    bytes: u64,
    sha256: String,
}

/// To update: take the size and checksum from the release on GitHub and compare the checksum
/// with `https://www.gyan.dev/ffmpeg/builds/`, which publishes it separately. They must agree.
fn package() -> Package {
    Package {
        version: "9.1",
        url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip".into(),
        bytes: 119_467_219,
        sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd".into(),
    }
}

const EXE: &str = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };

pub const MISSING: &str = if cfg!(windows) {
    "SnipClip needs ffmpeg for video. You can add it in Settings, under Screen recording."
} else {
    "SnipClip needs ffmpeg for video. Install it with your package manager."
};

/// SnipClip's own folder for downloaded tools, set once at startup.
static TOOLS: OnceLock<PathBuf> = OnceLock::new();

pub fn set_tools_dir(dir: PathBuf) {
    let _ = TOOLS.set(dir);
}

fn own_dir(tools: &Path, version: &str) -> PathBuf {
    tools.join(format!("ffmpeg-{version}"))
}

/// Where ffmpeg is, if anywhere. Never downloads. Cheap, so nothing is remembered: installing
/// or removing it works without a restart.
pub fn find() -> Option<PathBuf> {
    let own = TOOLS.get().map(|t| own_dir(t, package().version));
    // version 1 put it next to the program
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf()));
    let path = std::env::var_os("PATH").unwrap_or_default();
    find_in(own.into_iter().chain(beside).chain(std::env::split_paths(&path)))
}

/// Relative folders are skipped: what they mean depends on where SnipClip was started.
fn find_in(dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(EXE))
        .find(|exe| exe.is_file())
}

pub fn binary() -> Result<PathBuf, String> {
    find().ok_or_else(|| MISSING.to_string())
}

// ---------------------------------------------------------------- download

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Full path of the ffmpeg in use.
    path: Option<String>,
    /// Whether it is the copy SnipClip downloaded.
    own: bool,
    /// Whether SnipClip can download it on this system.
    can_install: bool,
    version: &'static str,
    /// Size of the download in bytes, and how much has arrived while it runs.
    bytes: u64,
    received: Option<u64>,
}

static RECEIVED: Mutex<Option<u64>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn status() -> Status {
    let package = package();
    let path = find();
    let own = TOOLS.get().is_some_and(|t| path.as_ref().is_some_and(|p| p.starts_with(t)));
    Status {
        path: path.map(|p| p.to_string_lossy().into_owned()),
        own,
        can_install: cfg!(windows),
        version: package.version,
        bytes: package.bytes,
        received: *RECEIVED.lock(),
    }
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

/// Downloads, checks and unpacks ffmpeg. Only ever called because the user pressed Download.
pub fn install() -> Result<(), String> {
    if !cfg!(windows) {
        return Err(MISSING.into());
    }
    let tools = TOOLS.get().ok_or("SnipClip's folder is not ready yet")?;
    {
        let mut received = RECEIVED.lock();
        if received.is_some() {
            return Err("ffmpeg is already being downloaded".into());
        }
        *received = Some(0);
    }
    CANCEL.store(false, Ordering::SeqCst);
    let agent = ureq::AgentBuilder::new()
        .https_only(true)
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(30))
        .build();
    let result = install_into(tools, &package(), &agent, &CANCEL, &runs, |n| *RECEIVED.lock() = Some(n));
    *RECEIVED.lock() = None;
    result
}

fn runs(exe: &Path) -> bool {
    crate::recording::run_helper(crate::recording::ffmpeg_command(exe).arg("-version"))
        .is_ok_and(|out| out.status.success())
}

fn install_into(
    tools: &Path,
    package: &Package,
    agent: &ureq::Agent,
    cancel: &AtomicBool,
    runs: &dyn Fn(&Path) -> bool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let work = tools.join("download");
    let _ = fs::remove_dir_all(&work); // left behind by a crash
    fs::create_dir_all(&work).map_err(|e| format!("Could not create {}: {e}", work.display()))?;
    let result = (|| {
        let zip = work.join("ffmpeg.zip");
        download(package, agent, &zip, cancel, progress)?;
        let new = work.join("new");
        fs::create_dir_all(&new).map_err(|e| e.to_string())?;
        unpack(&zip, &new)?;
        if !runs(&new.join(EXE)) {
            return Err("ffmpeg was downloaded but does not run on this PC".to_string());
        }
        let done = own_dir(tools, package.version);
        let _ = fs::remove_dir_all(&done);
        fs::rename(&new, &done).map_err(|e| format!("Could not put ffmpeg in place: {e}"))
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

fn download(
    package: &Package,
    agent: &ureq::Agent,
    to: &Path,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let offline = "The download was interrupted. Check your connection and try again.";
    let response = agent.get(&package.url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("The download failed (HTTP {code}). Try again later."),
        ureq::Error::Transport(_) => offline.to_string(),
    })?;
    // one byte more than expected is enough to know it is the wrong file
    let mut reader = response.into_reader().take(package.bytes + 1);
    let mut file = fs::File::create(to).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Download cancelled".into());
        }
        let n = reader.read(&mut buf).map_err(|_| offline.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Could not save the download: {e}"))?;
        hash.update(&buf[..n]);
        received += n as u64;
        progress(received);
    }
    if received < package.bytes {
        return Err(offline.into());
    }
    if format!("{:x}", hash.finalize()) != package.sha256 {
        return Err("The downloaded file is not the one SnipClip expects, so it was deleted. Nothing was installed.".into());
    }
    Ok(())
}

/// Takes only the program and its licence out of the archive, with the `tar` that is part of
/// Windows 10 and later.
fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let tar = Path::new(&windows).join("System32").join("tar.exe");
    for (strip, inside) in [("2", format!("*/bin/{EXE}")), ("1", "*/LICENSE".to_string())] {
        let out = crate::recording::run_helper(
            crate::recording::ffmpeg_command(&tar)
                .arg("-xf")
                .arg(zip)
                .arg("-C")
                .arg(to)
                .args(["--strip-components", strip, &inside]),
        )
        .map_err(|e| format!("Could not unpack ffmpeg: {e}"))?;
        if !out.status.success() {
            return Err(format!("Could not unpack ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("snipclip-ffmpeg-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_pinned_download_is_complete_and_encrypted() {
        let p = package();
        assert!(p.url.starts_with("https://github.com/GyanD/codexffmpeg/releases/download/"));
        assert!(p.url.contains(&format!("/{}/", p.version)), "a fixed version, never 'latest'");
        assert!(p.sha256.len() == 64 && p.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }

    #[test]
    fn the_own_copy_comes_first_and_relative_folders_are_ignored() {
        let dir = Dir::new("find");
        let (own, path) = (dir.0.join("own"), dir.0.join("path"));
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&path).unwrap();
        let dirs = || vec![own.clone(), PathBuf::from("."), PathBuf::new(), path.clone()];
        assert_eq!(find_in(dirs()), None);
        fs::write(path.join(EXE), "x").unwrap();
        assert_eq!(find_in(dirs()), Some(path.join(EXE)));
        fs::write(own.join(EXE), "x").unwrap();
        assert_eq!(find_in(dirs()), Some(own.join(EXE)));
        // a program lying in the current folder is never picked up
        let relative = pathdiff(&path);
        assert!(relative.is_none_or(|r| find_in([r]).is_none()));
    }

    /// `dir` relative to the current folder, when both are on one drive.
    fn pathdiff(dir: &Path) -> Option<PathBuf> {
        let here = std::env::current_dir().ok()?;
        let up: PathBuf = here.components().skip(2).map(|_| "..").collect();
        let down: PathBuf = dir.components().skip(2).collect();
        (here.components().next() == dir.components().next()).then(|| up.join(down))
    }

    #[cfg(windows)]
    mod install {
        use super::*;
        use sha2::{Digest, Sha256};

        /// An archive laid out like the real one.
        fn archive(dir: &Path) -> Vec<u8> {
            let root = dir.join("ffmpeg-9-essentials_build");
            fs::create_dir_all(root.join("bin")).unwrap();
            fs::write(root.join("bin").join(EXE), "the program").unwrap();
            fs::write(root.join("bin").join("ffplay.exe"), "not needed").unwrap();
            fs::write(root.join("LICENSE"), "GPL").unwrap();
            let ok = std::process::Command::new(r"C:\Windows\System32\tar.exe")
                .current_dir(dir)
                .args(["-a", "-cf", "a.zip", "ffmpeg-9-essentials_build"])
                .status()
                .unwrap();
            assert!(ok.success());
            fs::read(dir.join("a.zip")).unwrap()
        }

        /// Answers one request with `status` and `body`, claiming a length of `length`.
        fn serve(status: &'static str, body: Vec<u8>, length: usize) -> String {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/f.zip", server.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = server.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                let _ = s.write_all(&body);
            });
            url
        }

        fn wanted(good: &[u8], url: String) -> Package {
            Package {
                version: "9",
                url,
                bytes: good.len() as u64,
                sha256: format!("{:x}", Sha256::digest(good)),
            }
        }

        fn try_install(tools: &Path, p: &Package, cancel: bool, runs: bool) -> Result<(), String> {
            let agent = ureq::AgentBuilder::new().build();
            install_into(tools, p, &agent, &AtomicBool::new(cancel), &|_| runs, |_| {})
        }

        fn files(dir: &Path) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(dir)
                .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            names.sort();
            names
        }

        #[test]
        fn a_good_download_is_put_in_place() {
            let dir = Dir::new("good");
            let good = archive(&dir.0);
            let tools = dir.0.join("tools");
            try_install(&tools, &wanted(&good, serve("200 OK", good.clone(), good.len())), false, true).unwrap();
            assert_eq!(files(&tools), ["ffmpeg-9"], "no leftovers");
            assert_eq!(files(&own_dir(&tools, "9")), ["LICENSE", EXE]);
            assert_eq!(fs::read_to_string(own_dir(&tools, "9").join(EXE)).unwrap(), "the program");
        }

        /// Downloads 119 MB, so only on request: set SNIPCLIP_TOOLS to an empty folder and run
        /// `cargo test --lib real_download -- --ignored`. For after changing `package()`.
        #[test]
        #[ignore]
        fn the_real_download_works() {
            let tools = PathBuf::from(std::env::var("SNIPCLIP_TOOLS").expect("SNIPCLIP_TOOLS"));
            set_tools_dir(tools.clone());
            install().unwrap();
            let s = status();
            assert!(s.own && s.received.is_none());
            assert_eq!(files(&tools), [format!("ffmpeg-{}", s.version)]);
            assert_eq!(find(), Some(own_dir(&tools, s.version).join(EXE)));
        }

        #[test]
        fn anything_else_is_refused_and_leaves_nothing_behind() {
            let dir = Dir::new("bad");
            let good = archive(&dir.0);
            let len = good.len();
            let mut changed = good.clone();
            changed[len / 2] ^= 1;
            let mut longer = good.clone();
            longer.push(0);
            let short = good[..len / 2].to_vec();
            let cases = [
                ("changed", serve("200 OK", changed, len), false, true, "not the one"),
                ("longer", serve("200 OK", longer, len + 1), false, true, "not the one"),
                ("cut off", serve("200 OK", short.clone(), len), false, true, "interrupted"),
                ("too short", serve("200 OK", short, len / 2), false, true, "interrupted"),
                ("missing", serve("404 Not Found", vec![], 0), false, true, "HTTP 404"),
                ("cancelled", serve("200 OK", good.clone(), len), true, true, "cancelled"),
                ("does not run", serve("200 OK", good.clone(), len), false, false, "does not run"),
            ];
            let tools = dir.0.join("tools");
            for (name, url, cancel, runs, says) in cases {
                let e = try_install(&tools, &wanted(&good, url), cancel, runs).unwrap_err();
                assert!(e.contains(says), "{name}: {e}");
                assert!(files(&tools).is_empty(), "{name}: {:?}", files(&tools));
            }
            // and a failure does not stop the next try
            try_install(&tools, &wanted(&good, serve("200 OK", good.clone(), len)), false, true).unwrap();
        }
    }
}
