use std::ffi::CString;
use std::fs;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

pub const MAPPER_SCRIPT: &str = "/var/lib/cynager/helper/mapper.py";

pub const NOTI_APP: &str = "cynide";
pub const ACTION_ENABLE: &str = "enable";

const INPUT_DIR: &str = "/dev/input";
const FALLBACK_RESCAN_MS: i32 = 10_000;
const NO_INOTIFY_RESCAN: Duration = Duration::from_secs(3);
const DEBOUNCE: Duration = Duration::from_millis(400);
const STOP_GRACE: Duration = Duration::from_secs(2);

fn udev_says_joystick(event_n: u32) -> bool {
    let path = format!("/run/udev/data/c13:{}", 64 + event_n);
    fs::read_to_string(path)
        .map(|s| s.lines().any(|l| l == "E:ID_INPUT_JOYSTICK=1"))
        .unwrap_or(false)
}

fn is_controller_block(block: &str) -> bool {
    let mut handlers = "";
    for line in block.lines() {
        if let Some(sysfs) = line.strip_prefix("S: Sysfs=") {
            if sysfs.contains("/virtual/input/") {
                return false;
            }
        } else if let Some(h) = line.strip_prefix("H: Handlers=") {
            handlers = h;
        }
    }
    handlers.split_whitespace().any(|h| {
        if let Some(n) = h.strip_prefix("js") {
            return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        }
        if let Some(n) = h.strip_prefix("event") {
            if let Ok(n) = n.parse::<u32>() {
                return udev_says_joystick(n);
            }
        }
        false
    })
}

fn controller_present() -> bool {
    match fs::read_to_string("/proc/bus/input/devices") {
        Ok(s) => s.split("\n\n").any(is_controller_block),
        Err(_) => false,
    }
}

fn open_inotify() -> Option<i32> {
    let path = CString::new(INPUT_DIR).ok()?;
    unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
        if fd < 0 {
            return None;
        }
        let wd = libc::inotify_add_watch(
            fd,
            path.as_ptr(),
            libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB,
        );
        if wd < 0 {
            libc::close(fd);
            return None;
        }
        Some(fd)
    }
}

fn drain(fd: i32) {
    let mut buf = [0u8; 4096];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n <= 0 {
            break;
        }
    }
}

fn wait_for_change(fd: Option<i32>) {
    match fd {
        Some(fd) => {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let r = unsafe { libc::poll(&mut p, 1, FALLBACK_RESCAN_MS) };
            if r > 0 {
                thread::sleep(DEBOUNCE);
                drain(fd);
            }
        }
        None => thread::sleep(NO_INOTIFY_RESCAN),
    }
}

pub fn spawn_gamepad_watcher() -> mpsc::Receiver<bool> {
    let (tx, rx) = mpsc::channel::<bool>();
    thread::spawn(move || {
        let fd = open_inotify();
        let mut last: Option<bool> = None;
        loop {
            let now = controller_present();
            if last != Some(now) {
                if tx.send(now).is_err() {
                    break; // UI is gone
                }
                last = Some(now);
            }
            wait_for_change(fd);
        }
        if let Some(fd) = fd {
            unsafe { libc::close(fd) };
        }
    });
    rx
}

pub struct Mapper {
    child: Option<Child>,
    stopping: Arc<AtomicBool>,
}

impl Mapper {
    pub fn new() -> Self {
        Self {
            child: None,
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_running(&mut self) -> bool {
        if let Some(c) = self.child.as_mut() {
            match c.try_wait() {
                Ok(None) => return true,
                _ => self.child = None,
            }
        }
        false
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    pub fn start(&mut self) -> std::io::Result<()> {
        if self.is_running() || self.is_stopping() {
            return Ok(());
        }
        let mut cmd = Command::new("python3");
        cmd.arg(MAPPER_SCRIPT)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0);
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
                Ok(())
            });
        }
        self.child = Some(cmd.spawn()?);
        Ok(())
    }

    pub fn stop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let pgid = child.id() as i32;
        unsafe { libc::kill(-pgid, libc::SIGTERM) };
        self.stopping.store(true, Ordering::Relaxed);
        let flag = self.stopping.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + STOP_GRACE;
            loop {
                match child.try_wait() {
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(50))
                    }
                    Ok(None) => {
                        unsafe { libc::kill(-pgid, libc::SIGKILL) };
                        let _ = child.wait();
                        break;
                    }
                    _ => break,
                }
            }
            flag.store(false, Ordering::Relaxed);
        });
    }

    pub fn stop_blocking(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let pgid = child.id() as i32;
        unsafe { libc::kill(-pgid, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        let _ = child.wait();
    }
}
