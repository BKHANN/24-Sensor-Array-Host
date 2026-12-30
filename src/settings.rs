//! The menu changes the active worker immediately. The tiny preferences file
//! is replaced atomically off the GUI thread, even when a USB disk is slow.
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interval {
    #[default]
    One,
    Five,
}
impl Interval {
    pub(crate) fn minutes(self) -> u64 {
        match self {
            Self::One => 1,
            Self::Five => 5,
        }
    }

    pub(crate) fn duration(self) -> Duration {
        Duration::from_secs(self.minutes() * 60)
    }

    fn load(file: &Path) -> io::Result<Self> {
        match fs::read_to_string(file) {
            Ok(text) => match text.trim() {
                "save_minutes=1" => Ok(Self::One),
                "save_minutes=5" => Ok(Self::Five),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "自动保存间隔无效，已使用 1 分钟",
                )),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    fn store(self, file: &Path) -> io::Result<()> {
        let parent = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut f = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(f, "save_minutes={}", self.minutes())?;
        f.as_file().sync_all()?;
        f.persist(file)?;
        Ok(())
    }
}

pub(crate) struct Preferences {
    requests: Option<Sender<Interval>>,
    pub(crate) errors: Receiver<String>,
    job: Option<JoinHandle<()>>,
}

impl Preferences {
    pub(crate) fn open(root: &Path, wake: impl Fn() + Send + 'static) -> (Interval, Self) {
        let file = root.join("serial24.ini");
        let (tx, rx) = mpsc::channel::<Interval>();
        let (status, errors) = mpsc::channel();
        let interval = Interval::load(&file).unwrap_or_else(|err| {
            let _ = status.send(format!("读取设置失败，使用 1 分钟。{err}"));
            Interval::default()
        });
        let job = thread::Builder::new()
            .name("preferences".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    // Coalesce changes when several clicks arrive during a slow write.
                    let choice = rx.try_iter().last().unwrap_or(first);
                    if let Err(e) = choice.store(&file) {
                        let _ = status.send(format!("本次设置已生效，无法记住选择。{e}"));
                        wake();
                    }
                }
            })
            .expect("preferences worker");
        (
            interval,
            Self {
                requests: Some(tx),
                errors,
                job: Some(job),
            },
        )
    }

    pub(crate) fn change(&self, interval: Interval) -> bool {
        self.requests
            .as_ref()
            .is_some_and(|q| q.send(interval).is_ok())
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

/// A portable executable writes beside itself. A Mac bundle writes beside
/// the .app, leaving signed bundle contents untouched. Cargo builds use
/// the workspace. An explicit --data-dir overrides these defaults.
pub fn portable_root() -> io::Result<PathBuf> {
    let path = env::current_exe()?;
    Ok(root_for(&path).to_owned())
}

fn root_for(path: &Path) -> &Path {
    let dir = path.parent().unwrap_or(Path::new("."));
    if dir.ends_with("Contents/MacOS")
        && let Some(bundle) = dir.ancestors().nth(2)
        && bundle.extension().is_some_and(|e| e == "app")
        && let Some(parent) = bundle.parent()
    {
        return parent;
    }
    if (dir.ends_with("target/debug") || dir.ends_with("target/release"))
        && let Some(workspace) = dir.ancestors().nth(2)
        && workspace.join("Cargo.toml").is_file()
    {
        return workspace;
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_restart_and_exit_with_pending_change() {
        let root = tempfile::tempdir().unwrap();
        let (initial, p) = Preferences::open(root.path(), || {});
        assert_eq!(initial, Interval::One);
        for x in [Interval::Five, Interval::One, Interval::Five] {
            assert!(p.change(x));
        }
        drop(p);
        let (loaded, p) = Preferences::open(root.path(), || {});
        assert_eq!(loaded.duration().as_secs(), 300);
        assert!(p.change(Interval::One));
        drop(p);
        assert_eq!(
            Interval::load(&root.path().join("serial24.ini"))
                .unwrap()
                .duration()
                .as_secs(),
            60
        );
    }

    #[test]
    fn reject_unknown_interval_without_overwriting_file() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("serial24.ini");
        fs::write(&file, "save_minutes=0").unwrap();
        let (initial, p) = Preferences::open(root.path(), || {});
        assert_eq!(initial, Interval::One);
        assert!(p.errors.try_recv().is_ok());
        drop(p);
        assert_eq!(fs::read_to_string(file).unwrap(), "save_minutes=0");
    }

    #[test]
    fn write_outside_app_bundle_or_beside_exe() {
        assert_eq!(
            root_for(Path::new("work/Serial24.app/Contents/MacOS/serial24")),
            Path::new("work")
        );
        assert_eq!(root_for(Path::new("work/serial24.exe")), Path::new("work"));
    }
}
