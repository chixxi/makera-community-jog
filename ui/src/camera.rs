//! Live view from the machine's camera: one JPEG per WebSocket message.
//!
//! The network side runs on its own thread and only ever keeps the newest
//! frame, so a slow decoder drops frames instead of falling behind.

use std::cell::UnsafeCell;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 82;
const MAX: usize = 400_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CamState {
    #[default]
    Off,
    Connecting,
    Live,
    /// Nothing answered, or the stream broke; retrying
    Lost,
}
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct CamView {
    pub state: CamState,
    pub fps: f32,
}

/// Triple-buffered RGB565 picture shared with the rasteriser.
pub struct Video {
    pub w: usize,
    pub h: usize,
    bufs: [UnsafeCell<Box<[u16]>>; 3],
    st: Mutex<Slots>,
}
#[derive(Default)]
struct Slots {
    latest: Option<usize>,
    seq: u32,
    reading: Option<usize>,
}
// SAFETY: a buffer is written only while it is neither `latest` nor `reading`,
// both of which change only under the lock.
unsafe impl Sync for Video {}
unsafe impl Send for Video {}

impl Video {
    pub fn new(w: usize, h: usize, mut alloc: impl FnMut(usize) -> Box<[u16]>) -> Video {
        Video { w, h, bufs: std::array::from_fn(|_| UnsafeCell::new(alloc(w * h))), st: Default::default() }
    }
    /// Single producer. `f` fills the buffer and says whether it succeeded.
    pub fn write(&self, f: impl FnOnce(&mut [u16]) -> bool) -> bool {
        let i = {
            let s = self.st.lock().unwrap();
            (0..3).find(|&i| s.latest != Some(i) && s.reading != Some(i)).unwrap()
        };
        let ok = f(unsafe { &mut *self.bufs[i].get() });
        if ok {
            let mut s = self.st.lock().unwrap();
            s.latest = Some(i);
            s.seq = s.seq.wrapping_add(1);
        }
        ok
    }
    /// Single consumer. The buffer stays valid until the next call.
    pub fn acquire(&self) -> Option<usize> {
        let mut s = self.st.lock().unwrap();
        s.reading = s.latest;
        s.reading
    }
    /// Changes whenever a new picture is ready.
    pub fn seq(&self) -> u32 {
        self.st.lock().unwrap().seq
    }
    pub fn clear(&self) {
        self.st.lock().unwrap().latest = None;
    }
    /// # Safety
    /// `i` must come from the most recent `acquire`.
    pub unsafe fn pixels(&self, i: usize) -> &[u16] {
        &*self.bufs[i].get()
    }
}

/// Newest undecoded JPEG.
#[derive(Default)]
pub struct Mailbox {
    slot: Mutex<Option<Vec<u8>>>,
    cv: Condvar,
}
impl Mailbox {
    pub fn put(&self, v: Vec<u8>) {
        *self.slot.lock().unwrap() = Some(v);
        self.cv.notify_one();
    }
    pub fn take(&self, wait: Duration) -> Option<Vec<u8>> {
        let s = self.slot.lock().unwrap();
        let (mut s, _) = self.cv.wait_timeout_while(s, wait, |s| s.is_none()).unwrap();
        s.take()
    }
}

/// What to watch, shared with the network thread.
#[derive(Default)]
pub struct Control {
    pub host: Mutex<String>,
    pub on: AtomicBool,
    pub port: std::sync::atomic::AtomicU16,
}

/// Network thread body.
pub fn run(ctl: Arc<Control>, view: Arc<Mutex<CamView>>, mail: Arc<Mailbox>) {
    let set = |s: CamState| view.lock().unwrap().state = s;
    loop {
        if !ctl.on.load(Ordering::Relaxed) {
            if view.lock().unwrap().state != CamState::Off {
                *view.lock().unwrap() = CamView::default();
            }
            std::thread::sleep(Duration::from_millis(60));
            continue;
        }
        let host = ctl.host.lock().unwrap().clone();
        if host.is_empty() {
            set(CamState::Lost);
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        if view.lock().unwrap().state == CamState::Off {
            set(CamState::Connecting);
        }
        let port = match ctl.port.load(Ordering::Relaxed) {
            0 => PORT,
            p => p,
        };
        let _ = stream(&host, port, &ctl, &view, &mail);
        if ctl.on.load(Ordering::Relaxed) {
            set(CamState::Lost);
            for _ in 0..20 {
                if !ctl.on.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
}

struct Ws<'a> {
    s: TcpStream,
    ctl: &'a Control,
    buf: Vec<u8>,
    pos: usize,
}
impl Ws<'_> {
    /// Exactly n bytes, giving up when switched off or silent for 8 s.
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<()> {
        let mut done = 0;
        let mut last = Instant::now();
        while done < out.len() {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.len() - done);
                out[done..done + n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                done += n;
                continue;
            }
            if !self.ctl.on.load(Ordering::Relaxed) || last.elapsed() > Duration::from_secs(8) {
                return Err(ErrorKind::TimedOut.into());
            }
            let r = if out.len() - done >= 2048 {
                self.s.read(&mut out[done..]).map(|n| {
                    done += n;
                    n
                })
            } else {
                self.buf.resize(2048, 0);
                self.pos = 0;
                let r = self.s.read(&mut self.buf);
                self.buf.truncate(*r.as_ref().unwrap_or(&0));
                r
            };
            match r {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(_) => last = Instant::now(),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    /// Client frames must be masked; a zero mask is legal.
    fn send(&mut self, op: u8, data: &[u8]) -> std::io::Result<()> {
        let mut f = vec![0x80 | op, 0x80 | data.len().min(125) as u8, 0, 0, 0, 0];
        f.extend_from_slice(&data[..data.len().min(125)]);
        self.s.write_all(&f)
    }
}

fn stream(host: &str, port: u16, ctl: &Control, view: &Mutex<CamView>, mail: &Mailbox) -> std::io::Result<()> {
    let ip: Ipv4Addr = host.parse().map_err(|_| std::io::Error::from(ErrorKind::InvalidInput))?;
    let s = TcpStream::connect_timeout(&SocketAddr::from((ip, port)), Duration::from_millis(2500))?;
    s.set_read_timeout(Some(Duration::from_millis(300)))?;
    s.set_write_timeout(Some(Duration::from_millis(1500)))?;
    let _ = s.set_nodelay(true);
    let mut w = Ws { s, ctl, buf: vec![], pos: 0 };
    w.s.write_all(
        format!("GET /ws_video HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIGtub2IgZm9yIHoxIQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes(),
    )?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8];
        w.read(&mut b)?;
        head.push(b[0]);
        if head.len() > 2048 {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    if !head.starts_with(b"HTTP/1.1 101") {
        return Err(ErrorKind::ConnectionRefused.into());
    }
    w.send(1, b"start_stream")?;
    let mut msg: Vec<u8> = Vec::new();
    let mut n = 0;
    let mut since = Instant::now();
    loop {
        let mut h = [0u8; 2];
        w.read(&mut h)?;
        let (fin, op) = (h[0] & 0x80 != 0, h[0] & 15);
        let mut len = (h[1] & 127) as usize;
        if len == 126 {
            let mut b = [0u8; 2];
            w.read(&mut b)?;
            len = u16::from_be_bytes(b) as usize;
        } else if len == 127 {
            let mut b = [0u8; 8];
            w.read(&mut b)?;
            len = u64::from_be_bytes(b).min(usize::MAX as u64 / 2) as usize;
        }
        if len > MAX || h[1] & 0x80 != 0 {
            return Err(ErrorKind::InvalidData.into());
        }
        match op {
            0 | 2 => {
                if op == 2 {
                    msg.clear();
                }
                let at = msg.len();
                if at + len > MAX {
                    return Err(ErrorKind::InvalidData.into());
                }
                msg.resize(at + len, 0);
                w.read(&mut msg[at..])?;
                if fin && msg.starts_with(&[0xff, 0xd8]) {
                    mail.put(std::mem::take(&mut msg));
                    n += 1;
                    let mut v = view.lock().unwrap();
                    v.state = CamState::Live;
                    let e = since.elapsed().as_secs_f32();
                    if e > 1.0 {
                        v.fps = n as f32 / e;
                        n = 0;
                        since = Instant::now();
                    }
                }
            }
            8 => return Err(ErrorKind::ConnectionAborted.into()),
            _ => {
                let mut b = vec![0; len];
                w.read(&mut b)?;
                if op == 9 {
                    w.send(10, &b)?;
                }
            }
        }
    }
}
