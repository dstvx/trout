//! Linux glibc fast path. After setsid, opening the pinned slave as fd 0
//! without O_NOCTTY assigns the controlling terminal. Reopening through
//! procfs avoids racing a name lookup in another devpts mount.
use std::{
    ffi::CString,
    io,
    mem::MaybeUninit,
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    process::{Command, ExitStatus},
};

pub struct Process(libc::pid_t);
impl Process {
    pub fn id(&self) -> u32 {
        self.0 as u32
    }
    fn collect(&mut self, flags: i32) -> io::Result<Option<ExitStatus>> {
        let mut status = 0;
        loop {
            // SAFETY: the caller owns this positive child PID until it is reaped.
            let n = unsafe { libc::waitpid(self.0, &mut status, flags) };
            if n > 0 {
                return Ok(Some(ExitStatus::from_raw(status)));
            }
            if n == 0 {
                return Ok(None);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.collect(0).map(Option::unwrap)
    }
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.collect(libc::WNOHANG)
    }
}

fn check(rc: i32) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(rc))
    }
}

pub struct Strings {
    bytes: Vec<u8>,
    args: Vec<usize>,
    env: Vec<usize>,
}
impl Strings {
    pub fn prepare(cmd: &Command) -> io::Result<Self> {
        let mut bytes = Vec::with_capacity(4096);
        let mut args = Vec::new();
        let mut env = Vec::new();
        for v in std::iter::once(cmd.get_program()).chain(cmd.get_args()) {
            if v.as_bytes().contains(&0) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            args.push(bytes.len());
            bytes.extend_from_slice(v.as_bytes());
            bytes.push(0);
        }
        let mut mask = 0;
        let bit = |k: &[u8]| match k {
            b"TERM" => 1,
            b"COLORTERM" => 2,
            b"KITTY_WINDOW_ID" => 4,
            b"KITTY_PID" => 8,
            b"KITTY_LISTEN_ON" => 16,
            b"TERM_PROGRAM_VERSION" => 32,
            b"TERM_PROGRAM" => 64,
            b"TROUT_FRAME_FD" => 128,
            _ => 0,
        };
        let mut other = false;
        for (k, _) in cmd.get_envs() {
            let b = bit(k.as_bytes());
            mask |= b;
            other |= b == 0;
        }
        let mut push = |k: &[u8], v: &[u8]| {
            env.push(bytes.len());
            bytes.extend_from_slice(k);
            bytes.push(b'=');
            bytes.extend_from_slice(v);
            bytes.push(0);
        };
        for (k, v) in std::env::vars_os() {
            if mask & bit(k.as_bytes()) == 0
                && !(other && cmd.get_envs().any(|(edited, _)| edited == k))
            {
                push(k.as_bytes(), v.as_bytes())
            }
        }
        for (k, v) in cmd.get_envs() {
            if let Some(v) = v {
                if v.as_bytes().contains(&0)
                    || k.as_bytes().contains(&0)
                    || k.as_bytes().contains(&b'=')
                {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                push(k.as_bytes(), v.as_bytes())
            }
        }
        Ok(Self { bytes, args, env })
    }
}
pub fn launch(strings: &Strings, slave: i32) -> io::Result<Process> {
    let path = CString::new(format!("/proc/self/fd/{slave}"))?;
    let ptrs = |list: &[usize]| {
        list.iter()
            .map(|&i| {
                strings.bytes[i..]
                    .as_ptr()
                    .cast::<libc::c_char>()
                    .cast_mut()
            })
            .chain(std::iter::once(std::ptr::null_mut()))
            .collect::<Vec<_>>()
    };
    let argv = ptrs(&strings.args);
    let envp = ptrs(&strings.env);
    // SAFETY: libc initializes both opaque objects before use. File actions
    // run in order before close-on-exec. All strings outlive posix_spawnp.
    unsafe {
        let mut attr = MaybeUninit::uninit();
        let mut files = MaybeUninit::uninit();
        check(libc::posix_spawnattr_init(attr.as_mut_ptr()))?;
        let attr = attr.as_mut_ptr();
        let rc = libc::posix_spawn_file_actions_init(files.as_mut_ptr());
        if rc != 0 {
            libc::posix_spawnattr_destroy(attr);
            return Err(io::Error::from_raw_os_error(rc));
        }
        let files = files.as_mut_ptr();
        let result = (|| {
            let mut defaults = MaybeUninit::uninit();
            let set = defaults.as_mut_ptr();
            libc::sigemptyset(set);
            libc::sigaddset(set, libc::SIGPIPE);
            check(libc::posix_spawnattr_setsigdefault(attr, set))?;
            check(libc::posix_spawnattr_setflags(
                attr,
                libc::POSIX_SPAWN_SETSID | libc::POSIX_SPAWN_SETSIGDEF as libc::c_short,
            ))?;
            check(libc::posix_spawn_file_actions_addopen(
                files,
                0,
                path.as_ptr(),
                libc::O_RDWR,
                0,
            ))?;
            for fd in [1, 2] {
                check(libc::posix_spawn_file_actions_adddup2(files, 0, fd))?
            }
            let mut pid = 0;
            check(libc::posix_spawnp(
                &mut pid,
                argv[0],
                files,
                attr,
                argv.as_ptr(),
                envp.as_ptr(),
            ))?;
            Ok(Process(pid))
        })();
        libc::posix_spawn_file_actions_destroy(files);
        libc::posix_spawnattr_destroy(attr);
        result
    }
}
