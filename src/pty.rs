use crate::Result;
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::Command,
};

#[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
#[path = "spawn.rs"]
mod fast;
#[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
pub enum Child {
    Native(fast::Process),
    Standard(std::process::Child),
}
#[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
impl Child {
    pub fn id(&self) -> u32 {
        match self {
            Self::Native(v) => v.id(),
            Self::Standard(v) => v.id(),
        }
    }
    pub fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        match self {
            Self::Native(v) => v.wait(),
            Self::Standard(v) => v.wait(),
        }
    }
    pub fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        match self {
            Self::Native(v) => v.try_wait(),
            Self::Standard(v) => v.try_wait(),
        }
    }
}
#[cfg(not(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu")))]
use std::process::Child;
pub struct Pty {
    pub master: File,
    pub child: Child,
    pub pidfd: Option<File>,
    pidfd_pending: bool,
    #[cfg(feature = "desktop")]
    direct_job: bool,
}
fn size(cols: usize, rows: usize) -> libc::winsize {
    libc::winsize {
        ws_col: cols as u16,
        ws_row: rows as u16,
        ws_xpixel: (cols * trout::appearance().width) as u16,
        ws_ypixel: (rows * trout::appearance().pitch) as u16,
    }
}
fn check(rc: i32) -> io::Result<()> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
// Allocate the pair while Wayland negotiates the initial dimensions.
pub struct Pair(File, File);
impl Pair {
    pub fn open() -> Result<Self> {
        #[cfg(feature = "metrics")]
        crate::launch_trace::stamp(3);
        #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
        if let Ok(pair) = Self::direct() {
            return Ok(pair);
        }
        let (mut master, mut slave) = (-1, -1);
        // openpty returns two fresh descriptors. Own them before fallible setup.
        let (master, slave) = unsafe {
            check(libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            ))?;
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        for fd in [&master, &slave] {
            check(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
        }
        check(unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;

        Ok(Self(master, slave))
    }
    #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
    fn direct() -> io::Result<Self> {
        // SAFETY: own each fresh descriptor immediately. TIOCGPTPEER
        // opens the exact peer of this master, even in a private devpts.
        unsafe {
            let fd = libc::posix_openpt(
                libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            );
            check(fd)?;
            let master = File::from_raw_fd(fd);
            check(libc::grantpt(fd))?;
            check(libc::unlockpt(fd))?;
            let slave = libc::ioctl(
                fd,
                libc::TIOCGPTPEER,
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            );
            check(slave)?;
            Ok(Self(master, File::from_raw_fd(slave)))
        }
    }
    pub fn prepare(args: &[OsString]) -> Result<Prepared> {
        if args.is_empty() {
            return Err("missing PTY command".into());
        }
        let pair = Self::open()?;
        let mut cmd = Command::new(&args[0]);
        cmd.args(&args[1..])
            .env(
                "TERM",
                std::env::var("TROUT_TERM").unwrap_or_else(|_| "xterm-256color".into()),
            )
            .env("COLORTERM", "truecolor")
            .env_remove("KITTY_WINDOW_ID")
            .env_remove("KITTY_PID")
            .env_remove("KITTY_LISTEN_ON")
            .env_remove("TERM_PROGRAM_VERSION")
            .env("TERM_PROGRAM", "trout")
            .env_remove("TROUT_FRAME_FD");
        #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
        let strings = fast::Strings::prepare(&cmd)?;
        Ok(Prepared {
            pair,
            cmd,
            #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
            strings,
        })
    }
}
pub struct Prepared {
    pair: Pair,
    cmd: Command,
    #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
    strings: fast::Strings,
}
impl Prepared {
    pub fn spawn(
        self,
        args: &[OsString],
        cols: usize,
        rows: usize,
        socket: Option<i32>,
    ) -> Result<Pty> {
        #[cfg(not(feature = "frame-channel"))]
        let _ = socket;
        if args.is_empty() {
            return Err("missing PTY command".into());
        }
        let Pair(master, slave) = self.pair;
        let mut cmd = self.cmd;
        check(unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size(cols, rows)) })?;
        #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
        let fast = if socket.is_none() && slave.as_raw_fd() > 2 {
            fast::launch(&self.strings, slave.as_raw_fd()).ok()
        } else {
            None
        };
        let standard = move || -> Result<std::process::Child> {
            cmd.stdin(slave.try_clone()?)
                .stdout(slave.try_clone()?)
                .stderr(slave);

            #[cfg(feature = "frame-channel")]
            if let Some(fd) = socket {
                cmd.env("TROUT_FRAME_FD", fd.to_string());
                // Change inheritance only in the forked child.
                unsafe {
                    cmd.pre_exec(move || check(libc::fcntl(fd, libc::F_SETFD, 0)));
                }
            }
            // Child-side work uses only async-signal-safe system calls.
            unsafe {
                cmd.pre_exec(|| {
                    check(libc::setsid())?;
                    check(libc::ioctl(0, libc::TIOCSCTTY, 0))
                });
            }
            let child = cmd
                .spawn()
                .map_err(|e| format!("starting {:?}: {e}", args[0]))?;
            Ok(child)
        };
        #[cfg(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
        let child = match fast {
            Some(child) => Child::Native(child),
            None => Child::Standard(standard()?),
        };
        #[cfg(not(all(feature = "fast-spawn", target_os = "linux", target_env = "gnu")))]
        let child = standard()?;
        Ok(Pty {
            master,
            child,
            pidfd: None,
            pidfd_pending: true,
            #[cfg(feature = "desktop")]
            direct_job: !matches!(
                std::path::Path::new(&args[0])
                    .file_name()
                    .and_then(|n| n.to_str()),
                Some("sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "nu" | "tcsh")
            ) || args.iter().any(|a| a == "-c"),
        })
    }
}
impl Pty {
    pub fn ensure_pidfd(&mut self) {
        if std::mem::take(&mut self.pidfd_pending) {
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, self.child.id(), 0) as i32 };
            if fd >= 0 {
                self.pidfd = Some(unsafe { File::from_raw_fd(fd) })
            }
        }
    }
    #[cfg(test)]
    pub fn spawn(args: &[OsString], cols: usize, rows: usize) -> Result<Self> {
        Pair::prepare(args)?.spawn(args, cols, rows, None)
    }
    #[cfg(feature = "desktop")]
    pub fn busy(&self) -> bool {
        let foreground = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        self.direct_job || foreground > 0 && foreground as u32 != self.child.id()
    }
    pub fn resize(&self, cols: usize, rows: usize) -> io::Result<()> {
        check(unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size(cols, rows)) })
    }
}

#[test]
fn controlling_terminal_and_resize() {
    use std::io::Write;
    let mut p=Pty::spawn(&["/bin/sh".into(),"-c".into(),r#"test -t 0 && test -t 1 && test -t 2 && read -r message && test "$message" = trout && test "$(stty size)" = "37 113""#.into()],80,24).unwrap();
    p.resize(113, 37).unwrap();
    p.master.write_all(b"trout\n").unwrap();
    assert!(p.child.wait().unwrap().success());
}

#[test]
fn failed_pty_setup_returns_errors() {
    assert!(Pty::spawn(&[], 80, 24).is_err());
    assert!(Pty::spawn(&["/dev/null/no-executable".into()], 80, 24).is_err());
    assert_eq!(
        check(unsafe { libc::fcntl(-1, libc::F_SETFL, libc::O_NONBLOCK) })
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EBADF)
    );
}

#[cfg(all(test, feature = "fast-spawn", target_os = "linux", target_env = "gnu"))]
#[test]
fn native_session_owns_tty_and_preserves_environment() {
    use std::io::Write;
    let mut p = Pty::spawn(
        &[
            "sh".into(),
            "-c".into(),
            r#"test "$TERM_PROGRAM" = trout && test "$COLORTERM" = truecolor &&
        test -z "${TROUT_FRAME_FD+x}${KITTY_PID+x}" &&
        test "$1" = "a b" && test "$(stty size </dev/tty)" = '21 101' &&
        read -r answer && test "$answer" = ready && exit 17"#
                .into(),
            "sh".into(),
            "a b".into(),
        ],
        101,
        21,
    )
    .unwrap();
    assert!(matches!(p.child, Child::Native(_)));
    assert_eq!(
        unsafe { libc::tcgetsid(p.master.as_raw_fd()) },
        p.child.id() as i32
    );
    assert_eq!(
        unsafe { libc::tcgetpgrp(p.master.as_raw_fd()) },
        p.child.id() as i32
    );
    assert!(p.child.try_wait().unwrap().is_none());
    p.master.write_all(b"ready\n").unwrap();
    assert_eq!(p.child.wait().unwrap().code(), Some(17));
}

#[test]
fn pair_flags_and_lifetime() {
    let Pair(master, slave) = Pair::open().unwrap();
    let flags = |fd: &File, op| unsafe { libc::fcntl(fd.as_raw_fd(), op) };
    for file in [&master, &slave] {
        assert_eq!(flags(file, libc::F_GETFD), libc::FD_CLOEXEC);
    }
    assert_ne!(flags(&master, libc::F_GETFL) & libc::O_NONBLOCK, 0);
    drop(slave);
    let mut p = libc::pollfd {
        fd: master.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut p, 1, 1000) }, 1);
    assert_ne!(p.revents & libc::POLLHUP, 0);
}
