use super::*;
use std::{
    io::{Read, Write},
    os::fd::AsRawFd,
    sync::Arc,
};

const MIME: &CStr = c"text/plain;charset=utf-8";
const LIMIT: usize = 1024 * 1024;
#[derive(Default)]
pub(crate) struct Clipboard {
    primary: bool,
    pub manager: Proxy,
    device: Proxy,
    source: Proxy,
    data: *const c_void,
    offers: Vec<(Proxy, Option<&'static CStr>)>,
    #[cfg(feature = "desktop")]
    uris: Vec<Proxy>,
    #[cfg(feature = "desktop")]
    drag: Proxy,
    #[cfg(feature = "desktop")]
    dropping: bool,
    selected: Proxy,
    text: Arc<[String]>,
    pending: Option<(File, Vec<u8>)>,
    pub clean: bool,
    writers: Vec<std::thread::JoinHandle<()>>,
}
impl Clipboard {
    pub fn primary() -> Self {
        Self {
            primary: true,
            ..Self::default()
        }
    }
    pub unsafe fn init(&mut self, seat: Proxy, data: *const c_void) -> io::Result<()> {
        self.data = data;
        if !self.manager.is_null() {
            self.device = unsafe {
                create(
                    self.manager,
                    1,
                    if self.primary {
                        (&raw const zwp_primary_selection_device_v1_interface).cast()
                    } else {
                        (&raw const wl_data_device_interface).cast()
                    },
                    1,
                    &mut [NEW, Arg { obj: seat }],
                    data,
                )?
            };
        }
        Ok(())
    }
    pub unsafe fn event(&mut self, obj: Proxy, op: u32, args: *mut Arg) {
        unsafe {
            if obj == self.device {
                match op {
                    0 => {
                        let offer = (*args).obj;
                        if wl_proxy_add_dispatcher(offer, dispatch, self.data, null_mut()) == 0 {
                            self.offers.push((offer, None));
                        } else {
                            release(offer, 2 - u32::from(self.primary), 1)
                        }
                    }
                    #[cfg(not(feature = "desktop"))]
                    1 if !self.primary => self.discard((*args.add(4)).obj),
                    #[cfg(feature = "desktop")]
                    1 if !self.primary => {
                        let offer = (*args.add(4)).obj;
                        if self.uris.contains(&offer) {
                            self.drag = offer;
                            send(
                                offer,
                                0,
                                &mut [
                                    Arg { u: (*args).u },
                                    Arg {
                                        s: c"text/uri-list".as_ptr(),
                                    },
                                ],
                            );
                        } else {
                            self.discard(offer);
                        }
                    }
                    #[cfg(feature = "desktop")]
                    2 | 4 if !self.primary && !self.drag.is_null() => {
                        let offer = std::mem::take(&mut self.drag);
                        if op == 4 && self.request(offer, c"text/uri-list").is_ok() {
                            self.dropping = true
                        }
                        self.discard(offer)
                    }
                    1 | 5 => {
                        let next = (*args).obj;
                        if next != self.selected {
                            self.discard(self.selected);
                            self.selected = next;
                        }
                    }
                    _ => (),
                }
            } else if obj == self.source {
                match op + u32::from(self.primary) {
                    1 => {
                        let mut file = File::from_raw_fd((*args.add(1)).i);
                        let data = Arc::clone(&self.text);
                        // A reader may be another client waiting in this event loop.
                        self.writers.retain(|h| !h.is_finished());
                        if self.writers.len() < 4
                            && let Ok(worker) = std::thread::Builder::new()
                                .name("trout-copy".into())
                                .spawn(move || {
                                    for chunk in data.iter() {
                                        if file.write_all(chunk.as_bytes()).is_err() {
                                            break;
                                        }
                                    }
                                })
                        {
                            self.writers.push(worker)
                        }
                    }
                    2 => {
                        release(obj, 1, 1);
                        self.source = null_mut();
                        self.text = Arc::default()
                    }
                    _ => (),
                }
            } else if op == 0
                && let Some((_, mime)) = self.offers.iter_mut().find(|(id, _)| *id == obj)
            {
                match CStr::from_ptr((*args).s).to_bytes() {
                    #[cfg(feature = "desktop")]
                    b"text/uri-list" if !self.uris.contains(&obj) => self.uris.push(obj),
                    b"text/plain;charset=utf-8" => *mime = Some(MIME),
                    b"text/plain" if mime.is_none() => *mime = Some(c"text/plain"),
                    b"UTF8_STRING" if mime.is_none() => *mime = Some(c"UTF8_STRING"),
                    _ => (),
                }
            }
        }
    }
    fn discard(&mut self, obj: Proxy) {
        if let Some(i) = self.offers.iter().position(|(p, _)| *p == obj) {
            self.offers.swap_remove(i);
            #[cfg(feature = "desktop")]
            self.uris.retain(|&p| p != obj);
            unsafe { release(obj, 2 - u32::from(self.primary), 1) }
        }
    }
    pub fn copy(&mut self, text: String, serial: u32) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.publish(vec![text].into(), serial)
    }
    pub fn copy_selection(
        &mut self,
        screen: &trout::Screen,
        serial: u32,
        other: &Self,
    ) -> io::Result<()> {
        let mut chunks = Vec::new();
        screen.selection_chunks(|s| chunks.push(s));
        // Reuse data only after comparing the actual text. Equal endpoints
        // can refer to different rows after ring eviction.
        let snapshot = if other.text.as_ref() == chunks.as_slice() {
            other.text.clone()
        } else {
            chunks.into()
        };
        self.publish(snapshot, serial)
    }
    fn publish(&mut self, text: Arc<[String]>, serial: u32) -> io::Result<()> {
        if text.is_empty()
            || self.device.is_null()
            || (!self.source.is_null() && self.text.as_ref() == text.as_ref())
        {
            return Ok(());
        }
        unsafe {
            if !self.source.is_null() {
                release(self.source, 1, 1);
                self.source = null_mut()
            }
            self.source = create(
                self.manager,
                0,
                if self.primary {
                    (&raw const zwp_primary_selection_source_v1_interface).cast()
                } else {
                    (&raw const wl_data_source_interface).cast()
                },
                1,
                &mut [NEW],
                self.data,
            )?;
            self.text = text;
            for mime in [MIME, c"text/plain", c"UTF8_STRING"] {
                send(self.source, 0, &mut [Arg { s: mime.as_ptr() }])
            }
            send(
                self.device,
                1 - u32::from(self.primary),
                &mut [Arg { obj: self.source }, Arg { u: serial }],
            );
        }
        Ok(())
    }
    pub fn receive(&mut self) -> io::Result<()> {
        let Some(&(_, Some(mime))) = self.offers.iter().find(|(p, _)| *p == self.selected) else {
            return Ok(());
        };
        self.request(self.selected, mime)
    }
    fn request(&mut self, offer: Proxy, mime: &'static CStr) -> io::Result<()> {
        let mut fds = [-1; 2];
        unsafe {
            checked(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC))?;
            let read = File::from_raw_fd(fds[0]);
            let write = File::from_raw_fd(fds[1]);
            checked(libc::fcntl(
                read.as_raw_fd(),
                libc::F_SETFL,
                libc::O_NONBLOCK,
            ))?;
            send(
                offer,
                1 - u32::from(self.primary),
                &mut [
                    Arg { s: mime.as_ptr() },
                    Arg {
                        i: write.as_raw_fd(),
                    },
                ],
            );
            #[cfg(feature = "desktop")]
            {
                self.dropping = false;
            }
            self.clean = true;
            self.pending = Some((read, vec![]));
        }
        Ok(())
    }
    pub fn fd(&self) -> i32 {
        self.pending
            .as_ref()
            .map_or(-1, |(file, _)| file.as_raw_fd())
    }
    pub fn read(&mut self) -> Option<Vec<u8>> {
        let (fd, bytes) = self.pending.as_mut()?;
        let mut buf = [0; 16384];
        loop {
            match fd.read(&mut buf) {
                Ok(0) => {
                    let (_, v) = self.pending.take()?;
                    #[cfg(feature = "desktop")]
                    if self.dropping {
                        self.clean = false;
                        return crate::ui::quote_paths(&v);
                    }
                    return Some(v);
                }
                Ok(n) if bytes.len() + n <= LIMIT => {
                    self.clean =
                        self.clean && buf[..n].iter().all(|b| matches!(b,9|32..=126|128..=255));
                    bytes.extend(&buf[..n])
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
                _ => {
                    self.pending = None;
                    return None;
                }
            }
        }
    }
    pub fn destroy(&mut self) {
        unsafe {
            for &(p, _) in &self.offers {
                wl_proxy_destroy(p)
            }
            for p in [self.source, self.device, self.manager] {
                if !p.is_null() {
                    wl_proxy_destroy(p)
                }
            }
        }
    }
}

#[test]
fn paste_pipe_is_nonblocking_and_bounded() {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let mut clip = Clipboard::default();
    let (mut tx, rx) = UnixStream::pair().unwrap();
    rx.set_nonblocking(true).unwrap();
    clip.pending = Some((File::from(OwnedFd::from(rx)), Vec::new()));
    tx.write_all(b"trout").unwrap();
    assert!(clip.read().is_none());
    tx.write_all(b"\n").unwrap();
    tx.shutdown(std::net::Shutdown::Write).unwrap();
    drop(tx);
    assert_eq!(clip.read().unwrap(), b"trout\n");
    let (mut tx, rx) = UnixStream::pair().unwrap();
    clip.pending = Some((File::from(OwnedFd::from(rx)), vec![1; LIMIT]));
    tx.write_all(b"!").unwrap();
    tx.shutdown(std::net::Shutdown::Write).unwrap();
    drop(tx);
    assert!(clip.read().is_none() && clip.fd() == -1);
}
