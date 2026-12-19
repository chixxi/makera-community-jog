//! Drives the real client against a fake machine speaking the framed protocol.
use knob_ui::machine::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Disk {
    name: String,
    body: Vec<u8>,
    stamp: u64,
    /// Highest packet handed out, and a delay per packet
    sent: u32,
    delay: u64,
}
struct Fake {
    port: u16,
    status: Arc<Mutex<String>>,
    lines: Arc<Mutex<Vec<String>>>,
    mute: Arc<Mutex<bool>>,
    disk: Arc<Mutex<Disk>>,
    cancelled: Arc<Mutex<bool>>,
    version: Arc<Mutex<String>>,
    /// `$X` does not help
    stuck: Arc<Mutex<bool>>,
    fans: Arc<Mutex<[u8; 2]>>,
}
impl Fake {
    fn jogs(&self) -> Vec<String> {
        self.sent("$J")
    }
    fn sent(&self, p: &str) -> Vec<String> {
        self.lines.lock().unwrap().iter().filter(|l| l.starts_with(p)).cloned().collect()
    }
    fn set(&self, s: &str) {
        *self.status.lock().unwrap() = s.into();
    }
}
/// A Z1 in miniature: status, M203.1, progress, ls, download, M490.2, resume.
fn fake(st: &str) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let f = Fake {
        port: l.local_addr().unwrap().port(),
        status: Arc::new(Mutex::new(st.into())),
        lines: Default::default(),
        mute: Default::default(),
        disk: Default::default(),
        cancelled: Default::default(),
        version: Arc::new(Mutex::new("1.1.4".into())),
        stuck: Default::default(),
        fans: Arc::new(Mutex::new([0, 30])),
    };
    let (status, lines, mute, disk, cancelled) = (f.status.clone(), f.lines.clone(), f.mute.clone(), f.disk.clone(), f.cancelled.clone());
    let fans = f.fans.clone();
    let (version, stuck) = (f.version.clone(), f.stuck.clone());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            let mut d = Decoder::default();
            let mut b = [0u8; 256];
            const P: usize = 1000;
            while let Ok(n) = c.read(&mut b) {
                if n == 0 { break; }
                d.push(&b[..n]);
                while let Some((t, body)) = d.next_frame() {
                    if *mute.lock().unwrap() { continue; }
                    let mut put = |t: u8, b: &[u8]| { let _ = c.write_all(&encode(t, b)); };
                    let mut dk = disk.lock().unwrap();
                    match t {
                        0xA1 if body == b"?" => { let s = status.lock().unwrap().clone(); put(0x81, s.as_bytes()) }
                        0xA1 => lines.lock().unwrap().push(format!("RT{}", String::from_utf8_lossy(&body))),
                        0xA2 => {
                            let l = String::from_utf8(body).unwrap();
                            assert!(!l.contains('\n'), "no newline on the wire: {l:?}");
                            match l.as_str() {
                                "version" => {
                                    let v = version.lock().unwrap().clone();
                                    if !v.is_empty() {
                                        put(0x90, b"version");
                                        put(0x90, format!(" = {v}\n").as_bytes());
                                    }
                                }
                                "$X" if !*stuck.lock().unwrap() => *status.lock().unwrap() = "<Idle|MPos:0,0,-40,0|WPos:0,0,0,0>".into(),
                                "M203.1" => put(0x90, b" X: 20  Y: 20  Z: 10  A: 60 \n"),
                                "diagnose" => {
                                    let [a, b] = *fans.lock().unwrap();
                                    let t = format!("{{S:0,0|L:0,0|V:{},{b}|F:{},{a}|G:1,0,0,0,0|T:0}}\n", (b > 0) as u8, (a > 0) as u8);
                                    if version.lock().unwrap().contains('c') {
                                        // In pieces
                                        put(0x90, &t.as_bytes()[..20]);
                                        put(0x90, &t.as_bytes()[20..]);
                                    } else {
                                        put(0x82, t.as_bytes());
                                    }
                                }
                                "M802" => fans.lock().unwrap()[1] = 0,
                                "M812" => fans.lock().unwrap()[0] = 0,
                                _ if l.starts_with("M811 S") => fans.lock().unwrap()[0] = l[6..].parse().unwrap(),
                                _ if l.starts_with("M801 S") => fans.lock().unwrap()[1] = l[6..].parse().unwrap(),
                                "progress" => {
                                    // Arrives in fragments, like the real one.
                                    put(0x90, format!("file: /sd/gcodes/{}, 4", dk.name).as_bytes());
                                    put(0x90, b"3 % complete, elapsed time: 00:01:00\r\n");
                                }
                                "M490.2" | "resume" => *status.lock().unwrap() = "<Run|MPos:0,0,0|T:-1,0,2|P:10,5,3>".into(),
                                _ if l.starts_with("ls ") => {
                                    put(0x83, b"old.nc 10 20250101000000\r\nsub/ 0 20270101000000\r\n");
                                    if !dk.name.is_empty() {
                                        put(0x83, format!("{} {} {}\r\n", dk.name.replace(' ', "\x01"), dk.body.len(), dk.stamp).as_bytes());
                                    }
                                    put(0x84, b"ok");
                                }
                                _ => {}
                            }
                            lines.lock().unwrap().push(l);
                        }
                        0xB0 => {
                            lines.lock().unwrap().push(String::from_utf8(body).unwrap().trim().into());
                            put(0xB1, b"d41d8cd98f00b204e9800998ecf8427e");
                        }
                        0xB2 => { let n = dk.body.len().div_ceil(P) as u32; put(0xB2, &[&n.to_be_bytes()[..], &[3, 232]].concat()) }
                        0xB3 => {
                            let q = u32::from_be_bytes(body[..4].try_into().unwrap());
                            dk.sent = dk.sent.max(q);
                            let a = (q as usize - 1) * P;
                            let chunk = dk.body[a..(a + P).min(dk.body.len())].to_vec();
                            std::thread::sleep(Duration::from_millis(dk.delay));
                            put(0xB3, &[&q.to_be_bytes()[..], &chunk].concat());
                        }
                        0xB5 => *cancelled.lock().unwrap() = true,
                        _ => {}
                    }
                }
            }
        }
    });
    f
}
fn with_job(st: &str, lines: usize) -> Fake {
    let f = fake(st);
    let mut g = String::from(";@MKR|TOOL|number=1|name=Flat 3.175|diameter=3.175\nM6 T1\n");
    for i in 0..lines {
        g += &format!("G1 X{i}\n");
        if i == lines / 2 {
            g += "T2 M6\n";
        }
    }
    *f.disk.lock().unwrap() = Disk { name: "my part.nc".into(), body: g.into_bytes(), stamp: 20261201101500, ..Default::default() };
    f
}
fn start(port: u16) -> (mpsc::Sender<Cmd>, Arc<Mutex<View>>) {
    let (tx, rx) = mpsc::channel();
    let v = Arc::new(Mutex::new(View::default()));
    let v2 = v.clone();
    std::thread::spawn(move || Client::new(v2, rx).run());
    tx.send(Cmd::Network(true)).unwrap();
    tx.send(Cmd::SetTarget(Some(Target { name: "t".into(), ip: "127.0.0.1".into(), port, ..Default::default() }))).unwrap();
    (tx, v)
}
fn wait(ms: u64, f: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        if f() { return true; }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}
fn jog(tx: &mpsc::Sender<Cmd>, d: f32) {
    tx.send(Cmd::Jog { axis: 'X', dist: d, feed: 3000.0, at: Instant::now() }).unwrap();
}
const IDLE: &str = "<Idle|MPos:0,0,0,0|WPos:1,2,3,4|P:0,0,0,0>";

#[test]
fn connects_and_jogs_only_when_armed() {
    let f = fake(IDLE);
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
    // Not armed: must never move.
    jog(&tx, 1.0);
    std::thread::sleep(Duration::from_millis(700));
    assert!(f.jogs().is_empty());
    tx.send(Cmd::Live(true)).unwrap();
    assert!(wait(3000, || v.lock().unwrap().live));
    jog(&tx, 0.1);
    jog(&tx, 0.1);
    assert!(wait(1000, || !f.jogs().is_empty()));
    std::thread::sleep(Duration::from_millis(100));
    let sum: f32 = f.jogs().iter().map(|l| l.trim_start_matches("$J X").split(' ').next().unwrap().parse::<f32>().unwrap()).sum();
    assert!((sum - 0.2).abs() < 1e-4, "{:?}", f.jogs());
    assert!(v.lock().unwrap().own_motion);
}

#[test]
fn job_start_blocks_jog() {
    let f = fake(IDLE);
    let (tx, v) = start(f.port);
    tx.send(Cmd::Live(true)).unwrap();
    assert!(wait(3000, || v.lock().unwrap().live && v.lock().unwrap().link == Link::Online));
    *f.status.lock().unwrap() = "<Run|MPos:0,0,0,0|WPos:1,2,3,4|P:10,5,3,1>".into();
    assert!(wait(2000, || v.lock().unwrap().lock(Instant::now()) == Some(Lock::Program)));
    jog(&tx, 1.0);
    std::thread::sleep(Duration::from_millis(700));
    assert!(f.jogs().is_empty());
    // And it must not fire late once the job is over.
    *f.status.lock().unwrap() = IDLE.into();
    std::thread::sleep(Duration::from_millis(700));
    assert!(f.jogs().is_empty());
    assert_eq!(v.lock().unwrap().jog_dropped, 1);
}

#[test]
fn silent_machine_locks_within_two_seconds() {
    let f = fake(IDLE);
    let (tx, v) = start(f.port);
    tx.send(Cmd::Live(true)).unwrap();
    assert!(wait(5000, || v.lock().unwrap().live && v.lock().unwrap().lock(Instant::now()).is_none()));
    *f.mute.lock().unwrap() = true;
    assert!(wait(2000, || v.lock().unwrap().lock(Instant::now()).is_some()));
    std::thread::sleep(Duration::from_millis(100));
    jog(&tx, 1.0);
    std::thread::sleep(Duration::from_millis(600));
    *f.mute.lock().unwrap() = false;
    std::thread::sleep(Duration::from_millis(800));
    assert!(f.jogs().is_empty());
}

#[test]
fn unreachable_machine_is_searching() {
    let (_tx, v) = start(1);
    assert!(wait(2000, || v.lock().unwrap().link == Link::Searching));
    assert_eq!(v.lock().unwrap().lock(Instant::now()), Some(Lock::Offline));
}

const TOOL: &str = "<Tool|MPos:0,0,0|T:1,0.0,2|P:302,50,60>";

#[test]
fn jog_speed_is_a_fraction_of_the_axis_limit() {
    let f = fake("<Idle|MPos:0,0,0,0>");
    let (tx, v) = start(f.port);
    tx.send(Cmd::Live(true)).unwrap();
    assert!(wait(4000, || v.lock().unwrap().rates.is_some()));
    tx.send(Cmd::Jog { axis: 'Z', dist: 0.1, feed: 150.0, at: Instant::now() }).unwrap();
    assert!(wait(1000, || !f.jogs().is_empty()));
    assert_eq!(f.jogs()[0], "$J Z0.100 F0.2500");
}

#[test]
fn tool_change_is_confirmed_exactly_once() {
    let f = fake(TOOL);
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().status.state == State::Tool));
    tx.send(Cmd::Continue(Resume::Tool(2))).unwrap();
    assert!(wait(3000, || v.lock().unwrap().cont == Cont::Sent));
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(f.sent("M490").len(), 1);
    assert_eq!(v.lock().unwrap().status.state, State::Run);
}

#[test]
fn continue_is_refused_when_the_machine_moved_on() {
    for (st, r) in [("<Run|MPos:0,0,0|P:1,1,1>", Resume::Tool(2)), ("<Alarm|MPos:0,0,0|H:13>", Resume::Tool(2)), (TOOL, Resume::Tool(5)), (TOOL, Resume::Paused), ("<Idle|MPos:0,0,0>", Resume::Paused), ("<Wait|MPos:0,0,0>", Resume::Paused)] {
        let f = fake(st);
        let (tx, v) = start(f.port);
        assert!(wait(3000, || v.lock().unwrap().link == Link::Online));
        tx.send(Cmd::Continue(r)).unwrap();
        assert!(wait(3000, || v.lock().unwrap().cont == Cont::Gone), "{st}");
        std::thread::sleep(Duration::from_millis(300));
        assert!(f.sent("M490").is_empty() && f.sent("resume").is_empty(), "{st}");
    }
}

#[test]
fn a_paused_job_resumes_and_silence_times_out() {
    let f = fake("<Pause|MPos:0,0,0|P:1,1,1>");
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().link == Link::Online));
    tx.send(Cmd::Continue(Resume::Paused)).unwrap();
    assert!(wait(3000, || v.lock().unwrap().cont == Cont::Sent));
    assert_eq!(f.sent("resume"), vec!["resume"]);

    let f = fake(TOOL);
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().link == Link::Online));
    *f.mute.lock().unwrap() = true;
    tx.send(Cmd::Continue(Resume::Tool(2))).unwrap();
    assert!(wait(8000, || v.lock().unwrap().cont == Cont::NoAnswer));
    *f.mute.lock().unwrap() = false;
    std::thread::sleep(Duration::from_millis(5000));
    assert!(f.sent("M490").is_empty(), "never late");
}

#[test]
fn the_newest_file_is_indexed_while_idle_and_matched_to_the_job() {
    let f = with_job("<Idle|MPos:0,0,0>", 600);
    let (_tx, v) = start(f.port);
    assert!(wait(6000, || v.lock().unwrap().index.is_some()));
    let ix = v.lock().unwrap().index.clone().unwrap();
    assert_eq!(ix.lines, 603);
    assert_eq!(ix.steps.iter().map(|s| (s.tool, s.line)).collect::<Vec<_>>(), vec![(1, 2), (2, 304)]);
    assert_eq!(ix.tool(1).unwrap().name, "Flat 3.175");
    f.set("<Run|MPos:0,0,0|T:1,0,1|P:153,25,60>");
    assert!(wait(6000, || v.lock().unwrap().file.as_deref() == Some("/sd/gcodes/my part.nc")));
    assert!(v.lock().unwrap().index.is_some());
    assert_eq!(f.sent("download").len(), 1);
}

#[test]
fn files_are_never_read_while_cutting() {
    let f = with_job("<Run|MPos:0,0,0|T:1,0,1|P:153,25,60>", 600);
    let (_tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().file.is_some()));
    std::thread::sleep(Duration::from_millis(4000));
    assert!(f.sent("download").is_empty() && f.sent("ls").is_empty());
    // A tool change is a safe moment.
    f.set(TOOL);
    assert!(wait(6000, || v.lock().unwrap().index.is_some()));
}

#[test]
fn reading_stops_the_moment_cutting_resumes() {
    let f = with_job(TOOL, 40_000);
    f.disk.lock().unwrap().delay = 20;
    let (_tx, v) = start(f.port);
    assert!(wait(6000, || v.lock().unwrap().reading.is_some_and(|r| r > 0.0)));
    f.set("<Run|MPos:0,0,0|T:2,0,2|P:303,50,60>");
    assert!(wait(3000, || *f.cancelled.lock().unwrap()));
    let n = f.disk.lock().unwrap().sent;
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(f.disk.lock().unwrap().sent, n);
    assert!(v.lock().unwrap().index.is_none());
}

#[test]
fn continue_interrupts_a_read() {
    let f = with_job(TOOL, 40_000);
    f.disk.lock().unwrap().delay = 20;
    let (tx, v) = start(f.port);
    assert!(wait(6000, || v.lock().unwrap().reading.is_some_and(|r| r > 0.0)));
    tx.send(Cmd::Continue(Resume::Tool(2))).unwrap();
    assert!(wait(2500, || v.lock().unwrap().cont == Cont::Sent));
    assert_eq!(f.sent("M490").len(), 1);
}

#[test]
fn the_community_firmware_gets_millimetres_per_minute() {
    let f = fake("<Idle|MPos:0,0,0,0>");
    *f.version.lock().unwrap() = "2.2.0c".into();
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().fw == Some(Fw::Community)));
    assert_eq!(v.lock().unwrap().version, "2.2.0c");
    tx.send(Cmd::Live(true)).unwrap();
    assert!(wait(4000, || v.lock().unwrap().live && v.lock().unwrap().status.state == State::Idle));
    std::thread::sleep(Duration::from_millis(400));
    tx.send(Cmd::Jog { axis: 'X', dist: 0.1, feed: 2500.0, at: Instant::now() }).unwrap();
    assert!(wait(1500, || !f.jogs().is_empty()));
    assert_eq!(f.jogs()[0], "$J X0.100 F2500");
}

#[test]
fn no_jog_leaves_before_the_firmware_is_known() {
    let f = fake("<Idle|MPos:0,0,0,0>");
    *f.version.lock().unwrap() = String::new();
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().link == Link::Online));
    assert_eq!(v.lock().unwrap().lock(Instant::now()), Some(Lock::Firmware));
    tx.send(Cmd::Live(true)).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    jog(&tx, 1.0);
    std::thread::sleep(Duration::from_millis(800));
    assert!(f.jogs().is_empty());
}

#[test]
fn unlock_stays_or_lifts() {
    let alarm = "<Alarm|MPos:0,0,-40,0|H:1|C:4,0,0,1>";
    let f = fake(alarm);
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().status.state == State::Alarm));
    tx.send(Cmd::Continue(Resume::Unlock { lift: false })).unwrap();
    assert!(wait(4000, || v.lock().unwrap().cont == Cont::Sent));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((f.sent("$X").len(), f.sent("G53").len()), (1, 0));

    let f = fake(alarm);
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().status.state == State::Alarm));
    tx.send(Cmd::Continue(Resume::Unlock { lift: true })).unwrap();
    assert!(wait(4000, || v.lock().unwrap().cont == Cont::Sent));
    std::thread::sleep(Duration::from_millis(1500));
    let l = f.lines.lock().unwrap().clone();
    let (x, g) = (l.iter().position(|l| l == "$X").unwrap(), l.iter().position(|l| l == "G53 G0 Z-2").unwrap());
    assert!(x < g);
    assert_eq!((f.sent("$X").len(), f.sent("G53").len()), (1, 1));

    // The alarm does not clear: nothing may move.
    let f = fake(alarm);
    *f.stuck.lock().unwrap() = true;
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().status.state == State::Alarm));
    tx.send(Cmd::Continue(Resume::Unlock { lift: true })).unwrap();
    assert!(wait(6000, || v.lock().unwrap().cont == Cont::StillLocked));
    f.set("<Idle|MPos:0,0,0,0>");
    std::thread::sleep(Duration::from_millis(2500));
    assert!(f.sent("G53").is_empty(), "never late");

    // Needs a reset: not even tried.
    let f = fake("<Alarm|MPos:0,0,0|H:25>");
    let (tx, v) = start(f.port);
    assert!(wait(4000, || v.lock().unwrap().status.state == State::Alarm));
    tx.send(Cmd::Continue(Resume::Unlock { lift: true })).unwrap();
    assert!(wait(4000, || v.lock().unwrap().cont == Cont::Gone));
    assert!(f.sent("$X").is_empty());
}

// ---- fans and actions ----

#[test]
fn fans_are_read_and_set() {
    for (old, zero) in [("1.1.4", "M802"), ("2.3.0c-RC2", "M802")] {
        let f = fake(IDLE);
        *f.version.lock().unwrap() = old.into();
        let (tx, v) = start(f.port);
        assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
        std::thread::sleep(Duration::from_millis(1800));
        assert!(f.sent("diagnose").is_empty(), "only while the screen is showing");
        tx.send(Cmd::WatchFans(true)).unwrap();
        assert!(wait(3000, || v.lock().unwrap().fans == Some([0, 30])));
        tx.send(Cmd::Fan { fan: 0, percent: 45 }).unwrap();
        tx.send(Cmd::Fan { fan: 1, percent: 0 }).unwrap();
        assert!(wait(2000, || f.sent("M811 S45").len() == 1 && f.sent(zero).len() == 1));
        assert!(wait(3000, || v.lock().unwrap().fans == Some([45, 0])));
        // In an alarm nothing is sent, now or later.
        f.set("<Alarm|MPos:0,0,0|H:1>");
        assert!(wait(3000, || v.lock().unwrap().status.state == State::Alarm));
        tx.send(Cmd::Fan { fan: 0, percent: 90 }).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        f.set(IDLE);
        std::thread::sleep(Duration::from_millis(2500));
        assert!(f.sent("M811 S90").is_empty());
        tx.send(Cmd::WatchFans(false)).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let n = f.sent("diagnose").len();
        std::thread::sleep(Duration::from_millis(3000));
        assert_eq!(f.sent("diagnose").len(), n);
    }
}

#[test]
fn vacuum_and_light_are_read_and_set() {
    let f = fake(IDLE);
    *f.version.lock().unwrap() = "2.3.0c-RC2".into();
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
    tx.send(Cmd::WatchExtras(true)).unwrap();
    assert!(wait(3000, || v.lock().unwrap().extras == Some(Extras { light: true, vac: Some(0) })));
    tx.send(Cmd::Vacuum(Vac::Level(60))).unwrap();
    assert!(wait(2000, || f.sent("M332.3").len() == 1 && f.sent("M851 S60").len() == 1));
    tx.send(Cmd::Vacuum(Vac::Auto)).unwrap();
    assert!(wait(2000, || f.sent("M331.3").len() == 1 && f.sent("M852").len() == 1));
    tx.send(Cmd::Light(false)).unwrap();
    assert!(wait(2000, || f.sent("M822").len() == 1));
    // Not in an alarm.
    f.set("<Alarm|MPos:0,0,0|H:1>");
    assert!(wait(3000, || v.lock().unwrap().status.state == State::Alarm));
    tx.send(Cmd::Light(true)).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(f.sent("M821").is_empty());
}

#[test]
fn actions_go_out_once_and_only_from_rest() {
    let f = fake("<Idle|MPos:0,0,0,0|WPos:1,2,3,4|T:1,0,-1>");
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
    for (op, line) in [(Op::Home, "$H"), (Op::Change(3), "M6T3"), (Op::Calibrate, "M491")] {
        let n = v.lock().unwrap().op_seq;
        tx.send(Cmd::Operate(op.clone())).unwrap();
        assert!(wait(3000, || v.lock().unwrap().op_seq == n + 1 && v.lock().unwrap().op == Cont::Sent), "{op:?}");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(f.sent(line).len(), 1);
    }
    // Looks idle here, but the machine has just started a job.
    f.set("<Run|MPos:0,0,0,0|T:1,0,-1|P:10,5,3,1>");
    tx.send(Cmd::Operate(Op::Home)).unwrap();
    assert!(wait(3000, || v.lock().unwrap().op == Cont::Gone));
    f.set("<Idle|MPos:0,0,0,0|WPos:1,2,3,4|T:-1,0,-1>");
    tx.send(Cmd::Operate(Op::Calibrate)).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((f.sent("$H").len(), f.sent("M491").len()), (1, 1));
    // A machine that never answers gets nothing late.
    *f.mute.lock().unwrap() = true;
    tx.send(Cmd::Operate(Op::Home)).unwrap();
    assert!(wait(9000, || v.lock().unwrap().op == Cont::NoAnswer));
    *f.mute.lock().unwrap() = false;
    std::thread::sleep(Duration::from_millis(2000));
    assert_eq!(f.sent("$H").len(), 1);
}

#[test]
fn temperatures_and_fan_reports() {
    let t = |s: &str| parse_status(s).unwrap().temps;
    // Community, stock, and shorter reports
    assert_eq!(t("<Idle|S:0.0,0.0,100.0,0,31.5,38.2,0,0,0|L:0, 0, 0, 0.0,100.0>"), [Some(31.5), Some(38.2)]);
    assert_eq!(t("<Idle|S:0.0,0.0,100.0,0,31.5,38.2,0,0,0,1>"), [Some(31.5), Some(38.2)]);
    assert_eq!(t("<Idle|S:0.0,0.0,100.0,0,38.2,0,0,0>"), [None, Some(38.2)]);
    assert_eq!(t("<Idle|S:12000>"), [None, None]);
    assert!(parse_status("<Idle|L:1, 0, 0, 0.0,100.0>").unwrap().laser);
    assert_eq!(parse_fans("{S:0,0|L:0,0|V:1,30|F:0,50|G:1,0,0,0,0|T:0}"), Some([0, 30]));
    assert_eq!(parse_fans("{S:0,0,0,0,31,38|V:0,0|F:1,75|G:1}\n"), Some([75, 0]));
    assert_eq!(parse_fans("{S:0,0|V:1,3"), None);
    assert_eq!(parse_fans("<Idle|F:1,2,3>"), None);
}

#[test]
fn scaling_and_the_3d_probe_speak_the_right_dialect() {
    for (ver, feed, rpm, probe, wrong) in [("1.1.4", "M220 S80", "M223 S50", 9999, 999_990), ("2.3.0c-RC2.0.1.13", "$F S80", "$O S30", 999_990, 9999)] {
        let f = fake("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|F:0,0,100|S:0,0,100,0,30,31,0,0,0|T:1,0,-1>");
        *f.version.lock().unwrap() = ver.into();
        let (tx, v) = start(f.port);
        assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
        tx.send(Cmd::Brisk(true)).unwrap();
        tx.send(Cmd::Scale { spindle: false, percent: 80 }).unwrap();
        tx.send(Cmd::Scale { spindle: true, percent: 30 }).unwrap();
        assert!(wait(2500, || f.sent(feed).len() == 1 && f.sent(rpm).len() == 1), "{:?}", f.lines.lock().unwrap());
        tx.send(Cmd::Operate(Op::Change(wrong))).unwrap();
        assert!(wait(2500, || v.lock().unwrap().op == Cont::Gone));
        tx.send(Cmd::Operate(Op::Change(probe))).unwrap();
        assert!(wait(2500, || v.lock().unwrap().op == Cont::Sent));
        assert_eq!(f.sent("M6"), vec![format!("M6T{probe}")]);
        // Nothing while the machine is busy changing tools.
        f.set("<Tool|MPos:0,0,0,0|F:0,0,100|S:0,0,100,0,30,31,0,0,0|T:1,0,2>");
        assert!(wait(2500, || v.lock().unwrap().status.state == State::Tool));
        tx.send(Cmd::Scale { spindle: false, percent: 20 }).unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        assert!(f.sent("$F S20").is_empty() && f.sent("M220 S20").is_empty());
    }
}

#[test]
fn probing_goto_and_job_controls_reach_the_machine_as_the_controller_sends_them() {
    let f = fake("<Idle|MPos:0,0,0,0|WPos:1,2,3,4|T:999990,0,-1>");
    *f.version.lock().unwrap() = "2.3.0c-RC2".into();
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw.is_some()));
    let go = |op: Op| {
        let n = v.lock().unwrap().op_seq;
        tx.send(Cmd::Operate(op)).unwrap();
        assert!(wait(3000, || v.lock().unwrap().op_seq == n + 1 && v.lock().unwrap().op != Cont::Pending));
        v.lock().unwrap().op
    };
    assert_eq!(go(Op::Probe("M464 X10 Y-10 S1".into())), Cont::Sent);
    assert_eq!(go(Op::Goto(Goto::PathOrigin(-1.5, 2.25))), Cont::Sent);
    assert_eq!(go(Op::Goto(Goto::Clearance)), Cont::Sent);
    // Anything that is not one probing line stays here.
    assert_eq!(go(Op::Probe("M464 X10\nM3".into())), Cont::Gone);
    assert_eq!(go(Op::Probe("G0 X0".into())), Cont::Gone);
    assert_eq!(f.sent("M46"), vec!["M464 X10 Y-10 S1"]);
    assert_eq!(f.sent("M496"), vec!["M496.5 X-1.5Y2.25", "M496.1"]);
    // Not while a job runs; and the job controls only then.
    assert_eq!(go(Op::Job(JobAct::Stop)), Cont::Gone);
    f.set("<Run|MPos:0,0,0,0|T:1,0,-1|P:10,5,3,1>");
    assert!(wait(3000, || v.lock().unwrap().status.state == State::Run));
    assert_eq!(go(Op::Goto(Goto::WorkOrigin)), Cont::Gone);
    assert_eq!(go(Op::Job(JobAct::Hold)), Cont::Sent);
    assert_eq!(go(Op::Job(JobAct::Pause)), Cont::Sent);
    assert_eq!(go(Op::Job(JobAct::Resume)), Cont::Gone, "not paused");
    assert_eq!(go(Op::Job(JobAct::Stop)), Cont::Sent);
    assert_eq!(f.sent("RT"), vec!["RT!"]);
    assert_eq!((f.sent("suspend").len(), f.sent("abort").len(), f.sent("resume").len()), (1, 1, 0));
    f.set("<Hold|MPos:0,0,0,0|T:1,0,-1|P:10,5,3,1>");
    assert!(wait(3000, || v.lock().unwrap().status.state == State::Hold));
    assert_eq!(go(Op::Job(JobAct::Release)), Cont::Sent);
    assert_eq!(f.sent("RT"), vec!["RT!", "RT~"]);
}

#[test]
fn probing_needs_the_community_firmware_and_the_probe() {
    let f = fake("<Idle|MPos:0,0,0,0|WPos:1,2,3,4|T:9999,0,-1>");
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw == Some(Fw::Stock)));
    tx.send(Cmd::Operate(Op::Probe("M466 Z-10 S2".into()))).unwrap();
    assert!(wait(3000, || v.lock().unwrap().op == Cont::Gone));
    let f = fake("<Idle|MPos:0,0,0,0|WPos:1,2,3,4|T:3,0,-1>");
    *f.version.lock().unwrap() = "2.3.0c".into();
    let (tx, v) = start(f.port);
    assert!(wait(3000, || v.lock().unwrap().fw == Some(Fw::Community)));
    tx.send(Cmd::Operate(Op::Probe("M466 Z-10 S2".into()))).unwrap();
    assert!(wait(3000, || v.lock().unwrap().op == Cont::Gone), "a cutter is not a probe");
    std::thread::sleep(Duration::from_millis(300));
    assert!(f.sent("M46").is_empty());
}
