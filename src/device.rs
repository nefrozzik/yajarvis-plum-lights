use crate::effect::Screen;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const FB: &str = "/dev/fb0";
const SENSOR: &str = "/sys/bus/iio/devices/iio:device0";
const LED: &str = "/sys/class/leds/plum:white:clock";
fn path(i: usize) -> String {
    let part = if i < 28 {
        format!("{}{}", (b'A' + (i % 7) as u8) as char, i / 7)
    } else {
        ["DH", "DM", "DL"][i - 28].into()
    };
    format!("{LED}{part}/brightness")
}
pub fn supported() -> bool {
    Path::new(&path(0)).exists()
        && Path::new(&path(29)).exists()
        && Path::new("/sys/class/leds/plum:red:ring1").exists()
        && [
            ("name", "YNDX LED ring"),
            ("virtual_size", "3,1"),
            ("bits_per_pixel", "24"),
        ]
        .iter()
        .all(|(k, v)| {
            fs::read_to_string(format!("/sys/class/graphics/fb0/{k}")).is_ok_and(|s| s.trim() == *v)
        })
}
pub fn lux() -> Option<f32> {
    if fs::read_to_string(format!("{SENSOR}/name")).ok()?.trim() != "ltr308als01" {
        return None;
    }
    let read = |k: &str| {
        fs::read_to_string(format!("{SENSOR}/in_intensity_{k}"))
            .ok()?
            .trim()
            .parse::<f32>()
            .ok()
    };
    let raw = read("raw")?;
    let scale = read("scale")?;
    (read("en") == Some(1.) && raw >= 0. && scale > 0.).then_some(raw * scale)
}
pub fn ducking() -> bool {
    let mut b = [0; 16];
    if fs::File::open("/tmp/soloist_duck")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_err()
        || b[0..4] != 0x5344554bu32.to_le_bytes()
        || b[4] == 0
    {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let until = i64::from_le_bytes(b[8..16].try_into().unwrap());
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        unsafe {
            libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
        }
        let now = ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
        (1..=61000).contains(&(until - now))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

// Only map the two known ALSA *playback* sums, read-only. Validate sizes and
// re-check the id on each poll because ALSA recreates it between streams.
#[derive(Default)]
pub struct Audio {
    #[cfg(target_os = "linux")]
    mapping: Option<Mapping>,
    #[cfg(target_os = "linux")]
    hash: Option<u64>,
    pub pcm: Vec<i32>,
}
#[cfg(target_os = "linux")]
struct Mapping {
    id: i32,
    ptr: *const i32,
    len: usize,
}
#[cfg(target_os = "linux")]
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            libc::shmdt(self.ptr.cast());
        }
    }
}
impl Audio {
    #[cfg(target_os = "linux")]
    pub fn refresh(&mut self, source: usize) -> bool {
        let (key, bytes) = if source == 1 {
            (672212, 30720)
        } else {
            (1025, 61440)
        };
        // Unit tests never touch either of the system playback keys.
        #[cfg(test)]
        let key = tests::private_key(key);
        let id = unsafe { libc::shmget(key, 0, 0o444) };
        if id < 0 {
            self.mapping = None;
            self.hash = None;
            return false;
        }
        if self.mapping.as_ref().is_none_or(|m| m.id != id) {
            self.mapping = None;
            self.hash = None;
            let mut ds: libc::shmid_ds = unsafe { std::mem::zeroed() };
            if unsafe { libc::shmctl(id, libc::IPC_STAT, &mut ds) } != 0 || ds.shm_segsz != bytes {
                return false;
            }
            let ptr = unsafe { libc::shmat(id, std::ptr::null(), libc::SHM_RDONLY) };
            if ptr as isize == -1 || ptr.is_null() {
                return false;
            }
            self.mapping = Some(Mapping {
                id,
                ptr: ptr.cast(),
                len: bytes / 4,
            });
            self.pcm.resize(bytes / 4, 0);
        }
        let m = self.mapping.as_ref().unwrap();
        let mut h = 0u64;
        for (i, sample) in self.pcm.iter_mut().take(m.len).enumerate() {
            let v = unsafe { m.ptr.add(i).read_volatile() };
            *sample = v;
            if i % 31 == 0 {
                h = h.rotate_left(7) ^ (v as u32 as u64);
            }
        }
        self.hash.replace(h) != Some(h)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn refresh(&mut self, _source: usize) -> bool {
        false
    }
}
fn read_fb() -> Option<[u8; 9]> {
    let mut frame = [0; 9];
    fs::File::open(FB).ok()?.read_exact(&mut frame).ok()?;
    Some(frame)
}
fn write_fb(frame: &[u8; 9]) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open(FB)
        .and_then(|mut f| f.write(frame))
        .is_ok_and(|n| n == 9)
}
fn ready() -> bool {
    for zone in 1..=3 {
        for color in ["red", "green", "blue"] {
            let name = format!("/sys/class/leds/plum:{color}:ring{zone}/trigger");
            if !fs::read_to_string(name).is_ok_and(|s| s.contains("[led_ring_fb]")) {
                return false;
            }
        }
    }
    true
}
#[derive(Default)]
pub struct Ring {
    last: Option<[u8; 9]>,
    retry: Option<Instant>,
}
impl Ring {
    pub fn release(&mut self) {
        if let Some(frame) = self.last.take()
            && Some(frame) == read_fb()
        {
            write_fb(&[0; 9]);
        }
    }
    pub fn show(&mut self, frame: [u8; 9]) -> bool {
        let now = Instant::now();
        if self.retry.is_some_and(|t| t > now) {
            return false;
        }
        // Do not change any system LED triggers. Yield on a foreign frame.
        if self.last.is_none() && !ready() || read_fb() != Some(self.last.unwrap_or([0; 9])) {
            self.last = None;
            self.retry = Some(now + Duration::from_millis(450));
            return false;
        }
        if self.last != Some(frame) {
            if !write_fb(&frame) {
                return false;
            }
            self.last = Some(frame);
        }
        true
    }
}
impl Drop for Ring {
    fn drop(&mut self) {
        self.release();
    }
}

const DIGITS: [u8; 10] = [63, 6, 91, 79, 102, 109, 125, 7, 127, 111];
fn time(frame: &Screen) -> Option<u64> {
    let mut t = 0;
    for i in 0..4 {
        let mask = (0..7).fold(0, |bits, k| bits | (((frame[7 * i + k] > 0) as u8) << k));
        t = t * 10
            + if i == 0 && mask == 0 {
                0
            } else {
                DIGITS.iter().position(|&m| m == mask)? as u64
            };
    }
    (t / 100 < 24 && t % 100 < 60).then_some((t / 100) * 60 + t % 100)
}
fn minutes() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 60
}
fn advanced(mut frame: Screen, elapsed: u64) -> Screen {
    if elapsed > 0
        && let Some(base) = time(&frame)
    {
        let now = (base + elapsed) % 1440;
        let level = *frame[..28].iter().max().unwrap();
        let blank = frame[..7].iter().all(|&x| x == 0);
        for (i, d) in [now / 600, (now / 60) % 10, now % 60 / 10, now % 10]
            .into_iter()
            .enumerate()
        {
            for j in 0..7 {
                frame[7 * i + j] =
                    if DIGITS[d as usize] & (1 << j) != 0 && !(blank && i == 0 && d == 0) {
                        level
                    } else {
                        0
                    };
            }
        }
    }
    frame
}
fn segment(i: usize) -> Option<u8> {
    fs::read_to_string(path(i)).ok()?.trim().parse().ok()
}
fn snapshot() -> Option<Screen> {
    let mut frame = [0; 31];
    for (i, v) in frame.iter_mut().enumerate() {
        *v = segment(i)?;
    }
    Some(frame)
}
fn write_led(i: usize, v: u8) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open(path(i))
        .and_then(|mut f| f.write_all(v.to_string().as_bytes()))
        .is_ok()
}
#[derive(Default)]
pub struct Clock {
    saved: Option<(u64, Screen)>,
    last: Screen,
    next_check: Option<Instant>,
}
impl Clock {
    pub fn release(&mut self) {
        if let Some((start, saved)) = self.saved.take() {
            let restore = advanced(saved, minutes().saturating_sub(start));
            for (i, &v) in restore.iter().enumerate() {
                if v != self.last[i] && segment(i) == Some(self.last[i]) {
                    write_led(i, v);
                }
            }
        }
    }
    pub fn show(&mut self, frame: Screen) -> bool {
        let now = Instant::now();
        if self.next_check.is_none_or(|at| at <= now) || self.saved.is_none() {
            if self.saved.is_none() && self.next_check.is_some_and(|at| at > now) {
                return false;
            }
            self.next_check = Some(now + Duration::from_millis(275));
            let Some(cur) = snapshot() else { return false };
            if self.saved.is_none() || cur != self.last {
                if time(&cur).is_none() && cur[..28].iter().any(|&v| v > 0) {
                    // Partial system updates to the colon should not stop the bars.
                    if self.saved.is_none() || cur[..28] != self.last[..28] {
                        self.release();
                        return false;
                    }
                } else {
                    self.saved = Some((minutes(), cur));
                }
                self.last = cur;
            }
        }
        for (i, &v) in frame.iter().enumerate() {
            if self.last[i] != v && write_led(i, v) {
                self.last[i] = v;
            }
        }
        self.last == frame
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    pub(super) fn private_key(key: i32) -> i32 {
        0x54000000 + (std::process::id() as i32 & 0x7ffff) * 2 + (key & 1)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn playback_mapping_and_reconnect() {
        struct TestShm(i32, *mut i32);
        impl Drop for TestShm {
            fn drop(&mut self) {
                unsafe {
                    libc::shmctl(self.0, libc::IPC_RMID, std::ptr::null_mut());
                    libc::shmdt(self.1.cast());
                }
            }
        }
        fn create(key: i32, bytes: usize) -> TestShm {
            let id = unsafe {
                libc::shmget(
                    private_key(key),
                    bytes,
                    libc::IPC_CREAT | libc::IPC_EXCL | 0o600,
                )
            };
            assert!(id >= 0);
            let ptr = unsafe { libc::shmat(id, std::ptr::null(), 0) };
            let block = TestShm(id, ptr.cast());
            assert_ne!(ptr as isize, -1);
            block
        }
        let mut audio = Audio::default();
        for (src, key, bytes) in [(0, 1025, 61440), (1, 672212, 30720)] {
            let wrong = create(key, 4096);
            assert!(!audio.refresh(src));
            drop(wrong);
            for _ in 0..2 {
                let area = create(key, bytes);
                assert!(audio.refresh(src));
                assert!(!audio.refresh(src));
                assert_eq!(audio.pcm.len(), bytes / 4);
                let samples = unsafe { std::slice::from_raw_parts_mut(area.1, bytes / 4) };
                for (i, v) in samples.iter_mut().enumerate() {
                    *v = ((i as f32 * 0.006).sin() * 4500.) as i32;
                }
                assert!(audio.refresh(src));
                let sound = crate::effect::Meter::default().sample(&audio.pcm, 0.033);
                assert!(sound.bass > 0.15);
                drop(area);
                assert!(!audio.refresh(src));
            }
        }
    }
    #[test]
    fn clock_rollover() {
        let mut f = [0; 31];
        for (i, d) in [2, 3, 5, 9].into_iter().enumerate() {
            for k in 0..7 {
                if DIGITS[d] & (1 << k) != 0 {
                    f[i * 7 + k] = 71;
                }
            }
        }
        assert_eq!(time(&f), Some(1439));
        assert_eq!(time(&advanced(f, 2)), Some(1));
        assert_eq!(advanced([0; 31], 3), [0; 31]);
    }
}
