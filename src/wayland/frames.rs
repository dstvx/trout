//! Optional direct, opaque overlay for a cooperating local child. Neither
//! paths nor descriptors are accepted from the PTY or the escape parser.
use super::*;
use std::os::{
    fd::{AsRawFd, OwnedFd},
    unix::net::UnixDatagram,
};

const MAX: u64 = 8 << 20;
#[cfg(feature = "dmabuf")]
pub(super) const XRGB: u32 = u32::from_le_bytes(*b"XR24");
#[cfg(feature = "dmabuf")]
unsafe extern "C" {
    pub(super) static zwp_linux_dmabuf_v1_interface: u8;
    static zwp_linux_buffer_params_v1_interface: u8;
}
#[cfg(feature = "dmabuf")]
#[derive(Default)]
pub(super) struct Dma {
    pub(super) manager: Proxy,
    pub(super) linear: bool,
}
#[cfg(feature = "dmabuf")]
impl Drop for Dma {
    fn drop(&mut self) {
        if !self.manager.is_null() {
            unsafe { release(self.manager, 0, 1) }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Frame {
    serial: u32,
    w: u32,
    h: u32,
    stride: u32,
}
impl Frame {
    fn length(self, limit: (u32, u32)) -> Option<u32> {
        let bytes = self.stride as u64 * self.h as u64;
        (self.w > 0
            && self.h > 0
            && self.w <= limit.0
            && self.h <= limit.1
            && self.w as u64 * 4 <= self.stride as u64
            && self.stride % 4 == 0
            && bytes <= MAX)
            .then_some(bytes as u32)
    }
}

// Take ownership of every received descriptor even on malformed or truncated
// messages. Linux closes rights that don't fit in the control buffer.
fn receive(sock: &UnixDatagram) -> io::Result<Option<(u32, Frame, Option<OwnedFd>)>> {
    let mut header = [0u32; 5];
    let mut control = [0usize; 8];
    let mut iov = libc::iovec {
        iov_base: header.as_mut_ptr().cast(),
        iov_len: size_of_val(&header),
    };
    // SAFETY: the two aligned arrays and the iovec live for recvmsg and the
    // subsequent traversal of the kernel-generated control messages.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&control);
        let n = libc::recvmsg(
            sock.as_raw_fd(),
            &mut msg,
            libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
        );
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut fd = None;
        let mut bad = n as usize != size_of_val(&header)
            || msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0;
        let mut c = libc::CMSG_FIRSTHDR(&msg);
        while !c.is_null() {
            if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                let count =
                    ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / size_of::<i32>();
                for i in 0..count {
                    let incoming = OwnedFd::from_raw_fd(
                        libc::CMSG_DATA(c).cast::<i32>().add(i).read_unaligned(),
                    );
                    bad |= fd.replace(incoming).is_some();
                }
            }
            c = libc::CMSG_NXTHDR(&msg, c);
        }
        let [kind, serial, w, h, stride] = header.map(u32::from_le);
        Ok((!bad).then_some((
            kind,
            Frame {
                serial,
                w,
                h,
                stride,
            },
            fd,
        )))
    }
}

// Some wl_shm servers map pools with PROT_WRITE. A producer's F_SEAL_WRITE
// descriptor would disconnect the whole display. Copy at most MAX bytes
// without sharing the sender's file offset or allocating a userspace buffer.
fn copy_pool(source: &File, bytes: u32) -> io::Result<File> {
    let pool = shm::pool_file(bytes.into())?;
    let mut offset = 0;
    while (offset as usize) < bytes as usize {
        let remaining = bytes as usize - offset as usize;
        // SAFETY: both files and the private input offset live through sendfile.
        let n =
            unsafe { libc::sendfile(pool.as_raw_fd(), source.as_raw_fd(), &mut offset, remaining) };
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    Ok(pool)
}

pub(super) struct Stream {
    socket: UnixDatagram,
    surface: Proxy,
    role: Proxy,
    parent: Proxy,
    busy: Vec<(Proxy, u32)>,
    shown: Option<Frame>,
    limit: (u32, u32),
    #[cfg(feature = "dmabuf")]
    pending: Option<(Proxy, Frame)>,
}

impl Stream {
    fn reply(&self, serial: u32, code: u32) {
        let mut msg = [0; 8];
        msg[..4].copy_from_slice(&serial.to_le_bytes());
        msg[4..].copy_from_slice(&code.to_le_bytes());
        let _ = self.socket.send(&msg);
    }
    fn attach(&mut self, proxy: Proxy, frame: Option<Frame>) {
        if let Some(f) = frame {
            self.busy.push((proxy, f.serial));
            self.reply(f.serial, 1);
        }
        self.shown = frame;
        // This synchronized child has an empty input region. Latch the
        // attachment without touching the text buffer.
        unsafe {
            send(
                self.surface,
                1,
                &mut [Arg { obj: proxy }, Arg { i: 0 }, Arg { i: 0 }],
            );
            send(
                self.surface,
                2,
                &mut [
                    Arg { i: 0 },
                    Arg { i: 0 },
                    Arg { i: i32::MAX },
                    Arg { i: i32::MAX },
                ],
            );
            send(self.surface, 6, &mut []);
            send(self.parent, 6, &mut []);
        }
    }
    fn full(&self) -> bool {
        #[cfg(feature = "dmabuf")]
        if self.pending.is_some() {
            return true;
        }
        self.busy.len() >= 2
    }

    pub(super) unsafe fn event(
        &mut self,
        obj: Proxy,
        _op: u32,
        _args: *mut Arg,
        _data: *const c_void,
    ) -> bool {
        #[cfg(feature = "dmabuf")]
        if let Some((params, f)) = self.pending
            && params == obj
        {
            self.pending = None;
            // created(new_id wl_buffer) or failed(). The asynchronous
            // request allows the producer to retry with a sealed memfd.
            unsafe {
                release(params, 0, 1);
                if _op == 0 {
                    let buf = (*_args).obj;
                    if f.length(self.limit).is_some()
                        && wl_proxy_add_dispatcher(buf, dispatch, _data, null_mut()) == 0
                    {
                        self.attach(buf, Some(f));
                        return true;
                    }
                    release(buf, 0, 1);
                }
            }
            self.reply(f.serial, 0);
            return true;
        }
        if let Some(i) = self.busy.iter().position(|&(b, _)| b == obj) {
            let (_, serial) = self.busy.swap_remove(i);
            unsafe { release(obj, 0, 1) }
            self.reply(serial, 2);
            return true;
        }
        false
    }

    fn submit(
        &mut self,
        shm: Proxy,
        data: *const c_void,
        #[cfg(feature = "dmabuf")] dma: &Dma,
    ) -> Result<()> {
        let Some((kind, f, fd)) = receive(&self.socket)? else {
            self.reply(0, 0);
            return Ok(());
        };
        if kind == 0 && fd.is_none() {
            #[cfg(feature = "dmabuf")]
            if self.pending.is_some() {
                self.reply(f.serial, 0);
                return Ok(());
            }
            self.attach(null_mut(), None);
            self.reply(f.serial, 1);
            return Ok(());
        }
        let (Some(bytes), Some(fd)) = (f.length(self.limit), fd) else {
            self.reply(f.serial, 0);
            return Ok(());
        };
        if self.full() {
            self.reply(f.serial, 3);
            return Ok(());
        }
        let file = File::from(fd);
        let raw = file.as_raw_fd();
        if kind == 1 {
            let need = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
            let access = unsafe { libc::fcntl(raw, libc::F_GETFL) };
            let seals = unsafe { libc::fcntl(raw, libc::F_GET_SEALS) };
            if seals < 0
                || seals & need != need
                || !file.metadata().is_ok_and(|m| m.len() == bytes as u64)
                || access < 0
                || access & libc::O_PATH != 0
                || access & libc::O_ACCMODE == libc::O_WRONLY
            {
                self.reply(f.serial, 0);
                return Ok(());
            }
            let Ok(pool_file) = copy_pool(&file, bytes) else {
                self.reply(f.serial, 0);
                return Ok(());
            };
            let buf = unsafe {
                let pool = create(
                    shm,
                    0,
                    (&raw const wl_shm_pool_interface).cast(),
                    1,
                    &mut [
                        NEW,
                        Arg {
                            i: pool_file.as_raw_fd(),
                        },
                        Arg { u: bytes },
                    ],
                    data,
                )?;
                let buffer = create(
                    pool,
                    0,
                    (&raw const wl_buffer_interface).cast(),
                    1,
                    &mut [
                        NEW,
                        Arg { i: 0 },
                        Arg { u: f.w },
                        Arg { u: f.h },
                        Arg { u: f.stride },
                        Arg { u: 1 },
                    ],
                    data,
                );
                release(pool, 1, 1);
                buffer?
            };
            self.attach(buf, Some(f));
            return Ok(());
        }
        #[cfg(feature = "dmabuf")]
        if kind == 2
            && dma.linear
            && std::fs::read_to_string(format!("/proc/self/fdinfo/{raw}"))
                .is_ok_and(|s| s.lines().any(|l| l.starts_with("exp_name:")))
            && file
                .metadata()
                .is_ok_and(|m| m.len() >= bytes as u64 && m.len() <= MAX)
        {
            // A single XRGB8888 plane with DRM_FORMAT_MOD_LINEAR. Never
            // guess the GPU vendor or submit an unadvertised modifier.
            unsafe {
                let params = create(
                    dma.manager,
                    1,
                    (&raw const zwp_linux_buffer_params_v1_interface).cast(),
                    3,
                    &mut [NEW],
                    data,
                )?;
                send(
                    params,
                    1,
                    &mut [
                        Arg { i: raw },
                        Arg { u: 0 },
                        Arg { u: 0 },
                        Arg { u: f.stride },
                        Arg { u: 0 },
                        Arg { u: 0 },
                    ],
                );
                send(
                    params,
                    2,
                    &mut [
                        Arg { u: f.w },
                        Arg { u: f.h },
                        Arg { u: XRGB },
                        Arg { u: 0 },
                    ],
                );
                self.pending = Some((params, f));
            }
            return Ok(());
        }
        self.reply(f.serial, 0);
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            #[cfg(feature = "dmabuf")]
            if let Some((p, _)) = self.pending {
                release(p, 0, 1)
            }
            release(self.role, 0, 1);
            release(self.surface, 0, 1);
            for &(buf, _) in &self.busy {
                release(buf, 0, 1);
            }
        }
    }
}

impl Connection {
    pub fn open_frames(&self) -> Result<UnixDatagram> {
        let data = std::ptr::from_ref(&*self.client).cast();
        let mut client = self.client.borrow_mut();
        let sub = client.window.shm.crop.sub;
        if sub.is_null() {
            return Err("frame channel needs wl_subcompositor".into());
        }
        let (socket, child) = UnixDatagram::pair()?;
        socket.set_nonblocking(true)?;
        let (surface, role) =
            shm::crop::child_surface(client.objects.compositor, self.surface, sub, data)?;
        client.window.stream = Some(Box::new(Stream {
            socket,
            surface,
            role,
            parent: self.surface,
            busy: Vec::new(),
            shown: None,
            limit: (0, 0),
            #[cfg(feature = "dmabuf")]
            pending: None,
        }));
        Ok(child)
    }
    pub fn receive_frame(&self, w: &mut Window) -> Result<()> {
        if let Some(stream) = &mut w.stream {
            stream.submit(
                w.shm.global,
                std::ptr::from_ref(&*self.client).cast(),
                #[cfg(feature = "dmabuf")]
                &w.dma,
            )?;
        }
        Ok(())
    }
}
impl Window {
    pub fn frame_fd(&self) -> i32 {
        self.stream.as_ref().map_or(-1, |s| s.socket.as_raw_fd())
    }
    pub fn check_frame_size(&mut self) {
        if let Some(s) = &mut self.stream {
            s.limit = self.pending;
            #[cfg(feature = "desktop")]
            if self.ui.mode != crate::ui::Mode::Normal {
                s.limit = (0, 0);
            }
            if s.shown.is_some_and(|f| f.length(s.limit).is_none()) {
                s.attach(null_mut(), None);
            }
        }
    }
}

#[test]
fn frame_limits() {
    let f = Frame {
        serial: 0,
        w: 1024,
        h: 2048,
        stride: 4096,
    };
    assert_eq!(f.length((1024, 2048)), Some(8 << 20));
    assert!(f.length((1023, 2048)).is_none());
    assert!(Frame { stride: 4095, ..f }.length((1024, 2048)).is_none());
    assert!(
        Frame {
            stride: u32::MAX,
            h: u32::MAX,
            ..f
        }
        .length((u32::MAX, u32::MAX))
        .is_none()
    );
}

#[test]
fn frame_snapshot_is_independent_and_preserves_sender_position() -> io::Result<()> {
    use std::io::{Seek, Write};
    let mut source = shm::pool_file(16)?;
    source.write_all(b"0123456789abcdef")?;
    let snapshot = copy_pool(&source, 16)?;
    assert_eq!(source.stream_position()?, 16);
    let mut bytes = [0; 16];
    snapshot.read_exact_at(&mut bytes, 0)?;
    assert_eq!(&bytes, b"0123456789abcdef");
    snapshot.write_all_at(b"x", 0)?;
    source.read_exact_at(&mut bytes, 0)?;
    assert_eq!(&bytes, b"0123456789abcdef");
    assert!(snapshot.set_len(15).is_err());
    assert!(snapshot.set_len(17).is_err());
    assert_eq!(
        copy_pool(&source, 17).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    Ok(())
}
