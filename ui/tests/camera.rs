//! The camera client against a fake ESP32 WebSocket server.
use knob_ui::camera::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn frame(op: u8, fin: bool, d: &[u8]) -> Vec<u8> {
    let mut f = vec![op | if fin { 0x80 } else { 0 }];
    if d.len() < 126 {
        f.push(d.len() as u8);
    } else if d.len() < 65536 {
        f.push(126);
        f.extend((d.len() as u16).to_be_bytes());
    } else {
        f.push(127);
        f.extend((d.len() as u64).to_be_bytes());
    }
    f.extend(d);
    f
}
fn jpeg(n: usize, tag: u8) -> Vec<u8> {
    let mut v = vec![tag; n];
    v[..2].copy_from_slice(&[0xff, 0xd8]);
    v
}

#[test]
fn streams_reconnects_and_stops() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hellos = Arc::new(Mutex::new(0));
    let h2 = hellos.clone();
    std::thread::spawn(move || {
        for (round, c) in l.incoming().enumerate() {
            let mut c = c.unwrap();
            let mut b = vec![0u8; 1024];
            let mut got = vec![];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = c.read(&mut b).unwrap();
                got.extend(&b[..n]);
            }
            assert!(got.starts_with(b"GET /ws_video HTTP/1.1"));
            c.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();
            let mut m = [0u8; 18];
            c.read_exact(&mut m).unwrap();
            assert_eq!(m[0], 0x81);
            assert_eq!(m[1], 0x80 | 12);
            assert_eq!(&m[6..], b"start_stream");
            *h2.lock().unwrap() += 1;
            if round == 0 {
                // Text, ping, a fragmented picture, small and large ones, then drop.
                let big = jpeg(70_000, 3);
                let mut s = [frame(1, true, b"hello"), frame(9, true, b"p"), frame(2, false, &jpeg(500, 1)), frame(0, true, &[1; 300]), frame(2, true, &big)].concat();
                s.extend(frame(2, true, b"not a jpeg"));
                for c2 in s.chunks(777) {
                    c.write_all(c2).unwrap();
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            for i in 0..200u32 {
                if c.write_all(&frame(2, true, &jpeg(13_000, i as u8))).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    });
    let (ctl, view, mail) = (Arc::new(Control::default()), Arc::new(Mutex::new(CamView::default())), Arc::new(Mailbox::default()));
    *ctl.host.lock().unwrap() = "127.0.0.1".into();
    ctl.port.store(port, Ordering::Relaxed);
    let (c, v, m) = (ctl.clone(), view.clone(), mail.clone());
    std::thread::spawn(move || run(c, v, m));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(*hellos.lock().unwrap(), 0, "nothing is opened until asked for");
    ctl.on.store(true, Ordering::Relaxed);
    let wait = |f: &dyn Fn() -> bool| {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(6) && !f() {
            std::thread::sleep(Duration::from_millis(5));
        }
        f()
    };
    let mut sizes = vec![];
    while let Some(j) = mail.take(Duration::from_millis(700)) {
        sizes.push(j.len());
        if sizes.len() > 3 {
            break;
        }
    }
    assert!(sizes.contains(&70_000) || sizes.contains(&800), "{sizes:?}");
    assert!(wait(&|| *hellos.lock().unwrap() == 2), "reconnects after a drop");
    assert!(wait(&|| view.lock().unwrap().state == CamState::Live && view.lock().unwrap().fps > 5.0));
    ctl.on.store(false, Ordering::Relaxed);
    assert!(wait(&|| view.lock().unwrap().state == CamState::Off));
}

#[test]
fn the_decoder_never_touches_the_picture_on_screen() {
    let v = Video::new(4, 4, |n| vec![0; n].into_boxed_slice());
    assert!(v.acquire().is_none());
    assert!(v.write(|b| { b.fill(1); true }));
    let a = v.acquire().unwrap();
    for k in 2..9 {
        assert!(v.write(|b| { b.fill(k); true }));
        assert_eq!(unsafe { v.pixels(a) }[0], 1);
    }
    assert!(!v.write(|b| { b.fill(99); false }));
    let b = v.acquire().unwrap();
    assert_eq!(unsafe { v.pixels(b) }[0], 8);
}
