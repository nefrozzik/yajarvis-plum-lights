//! Automatic ring handoff. Only the renderer sends commands. No blocking
//! waits in the normal render loop and no changes to any audio settings.
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
const DIR: &str = "/data/opt/soloist/data/requests";
const OWN: &str = "soloist-owner.json";

fn running() -> bool {
    let Some(pid) = fs::read_to_string("/data/opt/soloist/data/bridge.pid")
        .ok()
        .and_then(|p| p.trim().parse::<u32>().ok())
    else {
        return false;
    };
    fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|s| s.trim() == "soloist-bridge")
}

fn flags(dir: &Path) -> [Option<bool>; 2] {
    ["led_state", "led_fx_state"].map(|name| match fs::read_to_string(dir.join(name)) {
        Ok(s) if s.trim() == "on" => Some(true),
        Ok(s) if s.trim() == "off" => Some(false),
        _ => None,
    })
}
pub fn blocked() -> bool {
    running() && flags(Path::new(DIR)) != [Some(false); 2]
}

fn request(dir: &Path, index: usize, on: bool) {
    let cmd = match (index, on) {
        (1, true) => "f1",
        (1, false) => "f0",
        (_, true) => "1",
        _ => "0",
    };
    let tmp = dir.join(format!(".plum-{}", std::process::id()));
    let Ok(mut f) = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
    else {
        return;
    };
    // Publish a complete command without replacing any pre-existing request.
    if f.write_all(cmd.as_bytes()).is_ok() {
        let _ = fs::hard_link(&tmp, dir.join("led"));
    }
    drop(f);
    let _ = fs::remove_file(tmp);
}

pub struct Lease {
    dir: PathBuf,
    backup: PathBuf,
    previous: Option<[bool; 2]>,
}
impl Default for Lease {
    fn default() -> Self {
        Self::new(Path::new(DIR), Path::new(OWN))
    }
}
impl Lease {
    fn new(dir: &Path, backup: &Path) -> Self {
        let previous = fs::read(backup)
            .ok()
            .and_then(|v| serde_json::from_slice::<[bool; 2]>(&v).ok());
        Self {
            dir: dir.into(),
            backup: backup.into(),
            previous,
        }
    }

    pub fn sync(&mut self, enabled: bool) -> bool {
        if !enabled && self.previous.is_none() {
            return true;
        }
        self.sync_bridge(enabled, running())
    }
    // Return true only if the requested state has been confirmed. Soloist
    // consumes one request at a time and persists the resulting switch.
    fn sync_bridge(&mut self, enabled: bool, present: bool) -> bool {
        if !present {
            return true;
        }
        if self.dir.join("led").exists() {
            return false;
        }
        let current = flags(&self.dir);
        let target = if enabled {
            if current == [Some(false); 2] {
                return true;
            }
            if self.previous.is_none() {
                // Missing state files correspond to the standard bridge defaults.
                let saved = current.map(|v| v.unwrap_or(true));
                let Some(path) = self.backup.to_str() else {
                    return false;
                };
                if crate::save(path, &json!(saved)).is_err() {
                    return false;
                }
                self.previous = Some(saved);
            }
            [false; 2]
        } else if let Some(saved) = self.previous {
            saved
        } else {
            return true;
        };
        // Disable track effects before the visualizer. Restore in reverse order.
        for i in if enabled { [1, 0] } else { [0, 1] } {
            if current[i] != Some(target[i]) {
                request(&self.dir, i, target[i]);
                return false;
            }
        }
        if !enabled {
            if fs::remove_file(&self.backup).is_err() && self.backup.exists() {
                return false;
            }
            self.previous = None;
        }
        true
    }
    pub fn finish(&mut self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(570) && !self.sync(false) {
            thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        root: PathBuf,
        lease: Lease,
    }
    impl Fake {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("plum-test-{}-{tag}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let lease = Lease::new(&root, &root.join(OWN));
            Self { root, lease }
        }
        fn step(&mut self, on: bool) -> bool {
            self.lease.sync_bridge(on, true)
        }
        fn ack(&self, expected: &str) {
            let path = self.root.join("led");
            assert_eq!(fs::read_to_string(&path).unwrap(), expected);
            let name = if expected.starts_with('f') {
                "led_fx_state"
            } else {
                "led_state"
            };
            fs::write(
                self.root.join(name),
                if expected.ends_with('1') { "on" } else { "off" },
            )
            .unwrap();
            fs::remove_file(path).unwrap();
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn automatic_handoff_and_recovery() {
        let mut f = Fake::new("recover");
        assert!(f.lease.sync_bridge(true, false));
        assert!(!f.root.join(OWN).exists());
        assert!(!f.step(true));
        f.ack("f0");
        assert!(!f.step(true));
        f.ack("0");
        assert!(f.step(true));
        f.lease = Lease::new(&f.root, &f.root.join(OWN));
        assert!(f.step(true));
        assert!(!f.step(false));
        f.ack("1");
        assert!(!f.step(false));
        f.ack("f1");
        assert!(f.step(false));
        assert!(!f.root.join(OWN).exists());
        assert_eq!(flags(&f.root), [Some(true); 2]);
    }
    #[test]
    fn keep_individual_flags() {
        let mut f = Fake::new("mixed");
        fs::write(f.root.join("led_fx_state"), "off").unwrap();
        fs::write(f.root.join("led_state"), "on").unwrap();
        assert!(!f.step(true));
        f.ack("0");
        assert!(f.step(true));
        assert!(!f.step(false));
        f.ack("1");
        assert!(f.step(false));
        assert_eq!(flags(&f.root), [Some(true), Some(false)]);
        fs::write(f.root.join("led_state"), "off").unwrap();
        assert!(f.step(true));
        assert!(f.step(false));
        assert!(!f.root.join("led").exists());
    }
    #[test]
    fn rapid_toggle_preserves_pending_commands() {
        let mut f = Fake::new("toggle");
        fs::write(f.root.join("led"), "r").unwrap();
        assert!(!f.step(true));
        assert_eq!(fs::read_to_string(f.root.join("led")).unwrap(), "r");
        fs::remove_file(f.root.join("led")).unwrap();
        fs::write(f.root.join("led_state"), "on").unwrap();
        assert!(!f.step(true));
        assert!(!f.step(false));
        f.ack("f0");
        assert!(!f.step(false));
        f.ack("f1");
        assert!(f.step(false));
        assert_eq!(flags(&f.root), [Some(true); 2]);
    }
}
