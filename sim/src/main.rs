//! Mac simulator.
//!   cargo run --release                 interactive window (mouse = finger, wheel = knob)
//!   cargo run --release -- shots        scripted screenshots into out/
//!   cargo run --release -- bench        host render cost
use knob_ui::{app::*, camera::*, env::*, job::*, machine::*, raster::*, settings::*};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub fn rasterise(p: &Frame, rgb: &mut [u32]) {
    let mut s = Scratch::new();
    let mut out = vec![0u16; W * BAND];
    for b in 0..BANDS {
        render_band(p, b, &mut s, &mut out);
        let (x0, x1) = band_span(b);
        for r in 0..BAND {
            for x in x0..x1 {
                let y = b * BAND + r;
                let (dx, dy) = (x as f32 - 179.5, y as f32 - 179.5);
                let v = out[r * (x1 - x0) + x - x0].swap_bytes() as u32;
                let c = |v: u32, n: u32| v * 255 / ((1 << n) - 1);
                rgb[y * W + x] = if dx * dx + dy * dy > 180.5 * 180.5 { 0x181818 } else { c(v >> 11, 5) << 16 | c(v >> 5 & 63, 6) << 8 | c(v & 31, 5) };
            }
        }
    }
}
fn save(p: &Frame, name: &str) {
    let mut img = vec![0x181818u32; W * H];
    rasterise(p, &mut img);
    let b: Vec<u8> = img.iter().flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8]).collect();
    std::fs::create_dir_all("out").unwrap();
    let f = std::fs::File::create(format!("out/{name}.png")).unwrap();
    let mut e = png::Encoder::new(f, W as u32, H as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&b).unwrap();
}

struct Sim {
    app: App,
    env: Env,
    p: Painter,
    f: Frame,
    video: Arc<Video>,
    now: Instant,
}
impl Sim {
    fn new() -> Sim {
        let mut env = Env::default();
        env.time = Some(LocalTime { h: 13, m: 48, s: 22.0, wday: 2, day: 1, mon: 11 });
        env.mac = "B0:CB:D8:4F:60:AD".into();
        env.fps = 60.0;
        env.heap = 182_000;
        env.haptics_present = true;
        let video = Arc::new(Video::new(640, 480, |n| vec![0; n].into_boxed_slice()));
        let mut f = Frame::new();
        f.set_video(video.clone());
        Sim { app: App::new(Settings::default()), env, p: Painter::new(), f, video, now: Instant::now() }
    }
    fn run(&mut self, secs: f32) {
        let n = (secs * 60.0) as i32;
        for _ in 0..n.max(1) {
            self.now += Duration::from_micros(16667);
            if self.env.machine.at.is_some() {
                self.env.machine.at = Some(Instant::now());
            }
            self.app.update(1.0 / 60.0, &self.env, self.now);
            self.app.draw(&mut self.p, &self.env, 1.0 / 60.0);
        }
    }
    fn touch(&mut self, down: bool, x: f32, y: f32) {
        self.app.input(Input::Touch { down, x, y }, &self.env, self.now);
    }
    fn tap(&mut self, x: f32, y: f32) {
        self.touch(true, x, y);
        self.run(0.05);
        self.touch(false, x, y);
    }
    fn swipe(&mut self) {
        self.fling(280.0, 80.0);
    }
    fn back(&mut self) {
        self.fling(80.0, 280.0);
    }
    fn fling(&mut self, a: f32, b: f32) {
        for i in 0..=8 {
            self.touch(true, a + (b - a) * i as f32 / 8.0, 180.0);
            self.run(0.016);
        }
        self.touch(false, b, 180.0);
        self.run(0.7);
    }
    fn knob(&mut self, n: i32) {
        self.app.input(Input::Knob(n), &self.env, self.now);
    }
    fn shot(&mut self, n: &str) {
        self.f.load(&mut self.p);
        save(&self.f, n);
    }
    fn online(&mut self, st: &str) {
        self.app.settings.nets = vec![Net { ssid: "Workshop".into(), pass: "x".into() }];
        self.env.wifi = WifiView { state: WifiState::Up, ssid: "Workshop".into(), ip: "192.168.1.42".into(), rssi: -54, ..Default::default() };
        let t = Target { name: "Z1 Pro".into(), ip: "192.168.1.60".into(), port: 2222, ..Default::default() };
        self.app.settings.machine = Some(t.clone());
        self.env.machine = View { link: Link::Online, status: parse_status(st).unwrap(), at: Some(Instant::now()), live: true, target: Some(t), fw: Some(Fw::Community), ..Default::default() };
    }
}
fn decode(video: &Video, jpg: &[u8]) -> bool {
    let mut d = zune_jpeg::JpegDecoder::new(jpg);
    let Ok(px) = d.decode() else { return false };
    video.write(|b| {
        if px.len() != b.len() * 3 {
            return false;
        }
        for (o, c) in b.iter_mut().zip(px.chunks_exact(3)) {
            *o = (c[0] as u16 >> 3) << 11 | (c[1] as u16 >> 2) << 5 | c[2] as u16 >> 3;
        }
        true
    })
}

fn job() -> Arc<Index> {
    let mut i = Indexer::new("bracket_v3.nc");
    let mut g = String::from(";@MKR|TOOL|number=1|name=Flat end mill|diameter=3.175\n;@MKR|TOOL|number=2|name=Drill|diameter=2\n;@MKR|TOOL|number=3|name=Ball end mill|diameter=1.5\n;@MKR|TOOL|number=5|name=Engraver 30°|diameter=0.2\n");
    for (t, n) in [(1, 900), (2, 200), (3, 1400), (1, 300), (5, 400)] {
        g += &format!("M6 T{t}\n");
        g += &"G1 X1\n".repeat(n);
    }
    i.feed(g.as_bytes());
    Arc::new(i.finish())
}

/// Machine settings: the Name row and its keyboard.
fn shots_name() {
    let mut s = Sim::new();
    s.online(IDLE);
    s.run(6.0);
    s.app.open_settings();
    s.run(1.0);
    s.env.machine.found = vec![Beacon { name: "Z1 Pro".into(), ip: "192.168.1.60".into(), port: 2222, busy: false, state: "Idle".into() }];
    s.knob(1);
    s.run(0.5);
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.knob(2);
    s.run(0.8);
    s.shot("machine_name");
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.shot("machine_name_kb");
    s.app.menu.kb.text = "Shop Z1".into();
    s.tap(254.0, 277.0);
    s.run(1.0);
    s.shot("machine_renamed");
    println!("screen {:?} name {:?}", s.app.menu.screen(), s.app.settings.machine.as_ref().map(|m| &m.name));
}

fn shots2() {
    let mut s = Sim::new();
    s.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724>");
    s.env.machine.index = Some(job());
    s.run(9.0);
    s.shot("ring_run");
    s.swipe();
    s.swipe();
    s.run(1.2);
    s.shot("tools_run");
    s.knob(1);
    s.run(0.9);
    s.shot("tools_next");
    s.knob(-3);
    s.run(1.0);
    s.shot("tools_done");
    s.run(9.0);
    s.env.machine.status = parse_status("<Tool|MPos:0,0,0|WPos:0,0,0|T:3,0,1|P:2506,77,1324>").unwrap();
    for (i, t) in [0.25f32, 0.35, 0.9, 1.0, 0.8].iter().enumerate() {
        s.run(*t);
        s.shot(&format!("alert_tool{i}"));
    }
    s.touch(true, 180.0, 258.0);
    s.run(0.6);
    s.shot("alert_hold");
    s.run(0.6);
    s.env.machine.cont = Cont::Pending;
    s.env.machine.cont_seq = 1;
    s.run(0.4);
    s.shot("alert_sent");
    s.touch(false, 180.0, 258.0);
    s.env.machine.cont = Cont::NoAnswer;
    s.run(0.6);
    s.shot("alert_fail");
    s.tap(180.0, 318.0);
    s.run(1.4);
    s.shot("tools_wait");
    for _ in 0..2 {
        s.back();
    }
    s.run(1.2);
    s.shot("status_pending");
    s.tap(180.0, 270.0);
    s.run(1.6);
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|T:1,0,1|P:2560,79,1330>").unwrap();
    s.run(0.35);
    s.shot("alert_closing");
    s.run(1.5);
    s.env.machine.status = parse_status("<Alarm|MPos:0,0,0|H:11>").unwrap();
    s.run(1.6);
    s.shot("alert_alarm");
    s.touch(true, 180.0, 275.0);
    s.run(0.6);
    s.shot("alert_unlock");
    s.touch(false, 180.0, 275.0);
    s.run(0.6);
    s.env.machine.status = parse_status("<Alarm|MPos:0,0,0|H:25>").unwrap();
    s.run(1.5);
    s.shot("alert_reset");
    s.tap(180.0, 268.0);
    s.env.machine.status = parse_status("<Pause|MPos:0,0,0|T:1,0,1|P:2560,79,1330>").unwrap();
    s.run(2.2);
    s.shot("alert_pause");
    s.tap(180.0, 318.0);
    s.run(0.5);
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|T:5,0,5|P:3200,99,4330>").unwrap();
    s.run(2.0);
    s.env.machine.status = parse_status(IDLE).unwrap();
    s.run(0.9);
    s.shot("alert_done0");
    s.run(1.2);
    s.shot("alert_done");
    s.tap(180.0, 268.0);
    s.run(1.0);
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|T:5,0,5|P:300,9,430>").unwrap();
    s.run(1.0);
    s.env.machine.status = parse_status(IDLE).unwrap();
    s.run(1.8);
    s.shot("alert_stopped");
    s.tap(180.0, 268.0);
    s.run(1.0);
    for _ in 0..3 {
        s.swipe();
    }
    s.env.camera.state = CamState::Connecting;
    s.run(1.5);
    s.shot("cam_wait");
    assert!(decode(&s.video, &std::fs::read("assets/cam.jpg").unwrap()));
    s.env.camera.state = CamState::Live;
    s.run(0.3);
    s.shot("cam_in");
    s.run(2.0);
    s.shot("cam_live");
    s.knob(8);
    s.run(0.8);
    s.shot("cam_zoom");
    s.knob(-13);
    s.run(0.8);
    s.shot("cam_fit");
    s.knob(3);
    s.run(1.0);
    s.touch(true, 100.0, 180.0);
    for i in 0..6 {
        s.touch(true, 100.0 + 14.0 * i as f32, 180.0);
        s.run(0.016);
    }
    s.shot("cam_swipe");
    s.touch(false, 190.0, 180.0);
    s.env.machine.index = None;
    s.env.machine.reading = Some(0.34);
    s.run(1.5);
    s.shot("tools_reading");
    s.env.machine.reading = None;
    s.run(1.0);
    s.shot("tools_none");
}

fn shots_readme() {
    let mut s = Sim::new();
    s.online("<Idle|MPos:-210.5,-122.25,-18.4,0|WPos:42.125,18.5,12.4,0|T:1,0,-1>");
    s.run(6.0);
    s.app.go_page(JOG);
    s.run(1.0);
    s.tap(80.0, 110.0);
    s.run(0.6);
    for _ in 0..6 {
        s.knob(1);
        s.run(0.1);
    }
    s.run(2.0);
    s.shot("readme_jog");
    s.app.go_page(CAMERA);
    assert!(decode(&s.video, &std::fs::read("assets/cam.jpg").unwrap()));
    s.env.camera.state = CamState::Live;
    s.run(2.0);
    s.shot("readme_camera");
    let mut t = Sim::new();
    t.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724>");
    t.env.machine.index = Some(job());
    t.run(7.0);
    t.app.go_page(TOOLS);
    t.run(2.0);
    t.shot("readme_tools");
}

fn shots7() {
    let st = "<Idle|MPos:0,0,0,0|WPos:12.5,-3.25,4,0|S:0.0,0.0,100.0,0,31.0,33.0,0,0,0|T:1,0,-1>";
    let mut s = Sim::new();
    s.online(st);
    s.env.machine.version = "2.3.0c".into();
    s.env.machine.extras = Some(Extras { light: false, vac: Some(0) });
    s.run(6.0);
    s.app.go_page(VACUUM);
    s.run(1.5);
    s.shot("v_off");
    s.tap(108.0, 190.0);
    s.run(0.6);
    s.shot("v_sel");
    s.knob(1);
    s.run(0.2);
    s.shot("v_auto0");
    s.run(1.0);
    s.shot("v_auto");
    // Auto with the spindle on: the machine runs it at its vacuum power
    s.env.machine.status = parse_status("<Run|MPos:0,0,0,0|WPos:0,0,0,0|S:12000,12000,100.0,0,31.0,33.0,0,0,1|T:1,0,-1>").unwrap();
    s.env.machine.extras = Some(Extras { light: true, vac: Some(80) });
    s.env.machine.fans_at = Some(Instant::now());
    s.run(2.0);
    s.shot("v_auto_on");
    s.env.machine.status = parse_status(st).unwrap();
    s.env.machine.extras = Some(Extras { light: true, vac: Some(0) });
    s.run(1.0);
    for _ in 0..12 {
        s.knob(1);
        s.run(0.05);
    }
    s.run(0.2);
    s.shot("v_turn");
    s.env.machine.extras = Some(Extras { light: true, vac: Some(65) });
    s.env.machine.fans_at = Some(Instant::now());
    s.run(2.0);
    s.shot("v_manual");
    s.tap(252.0, 190.0);
    s.run(0.3);
    s.shot("v_light_off0");
    s.env.machine.extras = Some(Extras { light: false, vac: Some(65) });
    s.env.machine.fans_at = Some(Instant::now());
    s.run(1.5);
    s.shot("v_light_off");
    // Z height with the wired probe
    s.env.machine.status = parse_status("<Idle|MPos:0,0,0,0|WPos:12.5,-3.25,4,0|S:0.0,0.0,100.0,0,31.0,33.0,0,0,0|T:0,0,-1>").unwrap();
    s.app.go_page(PROBE);
    s.run(2.0);
    s.shot("z_cat");
    s.knob(1);
    s.run(1.0);
    s.shot("z_wired_corner");
    s.knob(-1);
    s.run(0.8);
    s.tap(180.0, 160.0);
    s.run(1.0);
    s.shot("z_here");
    s.knob(1);
    s.run(1.0);
    s.shot("z_origin");
    s.knob(-1);
    s.run(0.6);
    s.tap(180.0, 160.0);
    s.run(1.0);
    s.shot("z_go");
    s.app.go_page(PROBE);
    s.env.machine.status = parse_status("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:3,0,-1>").unwrap();
    s.run(2.0);
    s.shot("z_gate");
}

fn shots6() {
    let mut s = Sim::new();
    s.online("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    s.env.rail = Some(5.02);
    s.run(6.0);
    s.shot("b_usb");
    s.env.rail = Some(3.92);
    s.run(2.0);
    s.shot("b_cell");
    s.env.rail = Some(3.52);
    s.app.settings.battery = 1;
    let mut t = Sim::new();
    t.online("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    t.env.rail = Some(3.55);
    t.run(6.0);
    t.shot("b_low");
    t.env.rail = Some(5.0);
    t.run(2.0);
    t.shot("b_charge");
    t.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724,1>");
    t.env.machine.index = Some(job());
    t.env.rail = Some(4.05);
    t.run(7.0);
    t.shot("b_job");
}

fn shots5() {
    let probe = "<Idle|MPos:0,0,0,0|WPos:0,0,0,0|S:0.0,0.0,100.0,0,30,31,0,0,0|T:999990,0,-1>";
    let mut s = Sim::new();
    s.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724,1>");
    s.env.machine.index = Some(job());
    s.env.machine.file = Some("/sd/gcodes/bracket_v3.nc".into());
    s.run(7.0);
    s.app.go_page(JOBS);
    s.run(0.3);
    s.shot("r_job0");
    s.run(2.0);
    s.shot("r_job1");
    s.touch(true, 276.0, 258.0);
    s.run(0.9);
    s.shot("r_job2");
    s.touch(false, 276.0, 258.0);
    s.run(0.5);
    s.env.machine.status = parse_status("<Pause|MPos:0,0,0|T:3,0,3|P:1700,52,724,1>").unwrap();
    s.run(2.0);
    s.shot("r_job3");
    s.tap(180.0, 316.0);
    s.run(1.0);
    s.env.machine.status = parse_status(probe).unwrap();
    s.env.machine.index = None;
    s.run(1.5);
    s.tap(180.0, 268.0);
    s.run(1.5);
    s.shot("r_job4");
    s.app.go_page(ACTIONS);
    s.run(2.0);
    s.shot("r_act0");
    s.tap(242.0, 236.0);
    s.run(1.2);
    s.shot("r_goto0");
    s.knob(1);
    s.run(0.15);
    s.shot("r_goto1");
    s.run(1.0);
    s.shot("r_goto2");
    s.tap(180.0, 316.0);
    s.run(0.5);
    s.env.machine.status = parse_status("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>").unwrap();
    s.app.go_page(PROBE);
    s.run(2.0);
    s.shot("r_gate0");
    s.touch(true, 180.0, 258.0);
    s.run(0.6);
    s.shot("r_gate1");
    s.touch(false, 180.0, 258.0);
    s.env.machine.status = parse_status(probe).unwrap();
    s.run(2.0);
    for i in 0..10 {
        s.shot(&format!("r_cat{i}"));
        s.knob(1);
        s.run(if i == 0 { 0.12 } else { 0.9 });
    }
    s.knob(-9);
    s.run(1.0);
    s.tap(180.0, 160.0);
    s.run(0.2);
    s.shot("r_var_in");
    for i in 0..4 {
        s.run(0.7 + 0.13 * i as f32);
        s.shot(&format!("r_var{i}"));
        s.knob(1);
    }
    s.knob(-3);
    s.run(1.0);
    s.tap(180.0, 160.0);
    s.run(0.25);
    s.shot("r_par_in");
    s.run(1.0);
    s.shot("r_par0");
    s.tap(180.0, 150.0);
    for _ in 0..24 { s.knob(1); s.run(0.03); }
    s.run(0.4);
    s.shot("r_par1");
    s.tap(180.0, 150.0);
    s.knob(1);
    s.run(0.5);
    s.tap(180.0, 150.0);
    for _ in 0..16 { s.knob(1); s.run(0.03); }
    s.tap(180.0, 150.0);
    s.knob(8);
    s.run(1.0);
    s.shot("r_par2");
    s.touch(true, 180.0, 258.0);
    s.run(0.7);
    s.shot("r_par3");
    s.touch(false, 180.0, 258.0);
    s.run(1.0);
    for (c, name) in [(2, "single"), (3, "bore"), (4, "boss"), (5, "angle"), (6, "tip"), (7, "cal"), (8, "fourth")] {
        s.tap(180.0, 46.0);
        s.run(0.3);
        s.tap(180.0, 46.0);
        s.run(0.6);
        s.knob(-12);
        s.knob(c);
        s.run(0.8);
        s.tap(180.0, 160.0);
        s.run(1.0);
        s.knob(1);
        s.run(0.8);
        s.shot(&format!("r_v_{name}"));
        s.tap(180.0, 160.0);
        s.run(0.9);
    }
    s.shot("r_par_fourth");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|T:999990,0,-1|P:9,5,3,1>").unwrap();
    s.run(1.5);
    s.shot("r_blocked");
}

fn shots4() {
    let idle = "<Idle|MPos:0,0,0,0|WPos:0,0,0,0|F:0.0,1000.0,100.0|S:0.0,0.0,100.0,0,33.4,47.8,0,0,0|T:1,0,-1>";
    let mut s = Sim::new();
    s.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724,1>");
    s.run(8.0);
    s.shot("q_run0");
    s.env.machine.index = Some(job());
    s.run(0.30);
    s.shot("q_run1");
    s.run(3.0);
    s.shot("q_run2");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:2460,75,1124,1>").unwrap();
    s.run(3.5);
    s.shot("q_run3");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:5,0,5|P:3201,99,2724,1>").unwrap();
    s.run(4.0);
    s.shot("q_run4");
    s.env.machine.status = parse_status("<Tool|MPos:0,0,0|T:3,0,1|P:2506,77,1324,1>").unwrap();
    s.run(1.5);
    s.tap(180.0, 318.0);
    s.run(2.0);
    s.shot("q_run5");
    let mut s = Sim::new();
    s.online(idle);
    s.run(8.0);
    s.app.go_page(SCALING);
    s.run(2.0);
    s.shot("q_sc0");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|F:1450.0,1600.0,90.0|S:11987.0,12000.0,100.0,0,33.4,47.8,0,0,0|T:1,0,-1|P:100,10,30,1>").unwrap();
    s.run(2.5);
    s.shot("q_sc1");
    s.tap(106.0, 190.0);
    for _ in 0..5 { s.knob(-1); s.run(0.1); }
    s.run(0.6);
    s.shot("q_sc2");
    s.tap(254.0, 190.0);
    for _ in 0..6 { s.knob(1); s.run(0.1); }
    s.run(0.8);
    s.shot("q_sc3");
    for _ in 0..8 { s.knob(-1); s.run(0.1); }
    s.run(1.0);
    for _ in 0..7 { s.knob(-1); s.run(0.15); }
    s.run(0.6);
    s.shot("q_sc5");
    s.env.machine.link = Link::Searching;
    s.run(2.0);
    s.shot("q_sc4");
    s.online(idle);
    s.run(1.5);
    s.tap(180.0, 268.0);
    s.run(1.0);
    s.app.go_page(ACTIONS);
    s.run(2.0);
    s.tap(105.0, 218.0);
    s.run(0.5);
    s.knob(-1);
    s.run(0.15);
    s.knob(-1);
    s.run(0.09);
    s.shot("q_pk0");
    s.run(1.0);
    s.shot("q_pk1");
    s.knob(-1);
    s.run(1.0);
    s.shot("q_pk2");
    s.knob(2);
    s.run(1.0);
    s.shot("q_pk3");
    s.app.open_settings();
    s.run(1.0);
    s.knob(3);
    s.run(0.8);
    s.tap(180.0, 178.0);
    s.run(0.8);
    s.knob(3);
    s.run(0.8);
    s.shot("q_rot0");
    s.tap(180.0, 178.0);
    s.run(0.12);
    s.shot("q_rot1");
    s.run(1.0);
    s.shot("q_rot2");
}

fn shots3() {
    let idle = "<Idle|MPos:-120.5,-82.25,-3.0,0|WPos:128.347,-20.25,-3.125,90|S:0.0,0.0,100.0,0,33.4,47.8,0,0,0|T:1,0,-1>";
    let mut s = Sim::new();
    s.online("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:3,0,3|P:1700,52,724,1>");
    s.env.machine.index = Some(job());
    s.run(9.0);
    s.shot("n_run");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:5,0,5|P:3190,99,2724,1>").unwrap();
    s.run(4.0);
    s.shot("n_run_end");
    s.env.machine.status = parse_status("<Tool|MPos:0,0,0|T:3,0,1|P:2506,77,1324,1>").unwrap();
    s.run(1.5);
    s.tap(180.0, 318.0);
    s.run(2.0);
    s.shot("n_pending");
    let mut s = Sim::new();
    s.online(idle);
    s.run(8.0);
    s.shot("n_wave0");
    for i in 1..7 {
        s.knob(1);
        s.run(0.05);
        if i % 2 == 0 {
            s.shot(&format!("n_wave{}", i / 2));
        }
    }
    for i in 4..8 {
        s.run(0.25);
        s.shot(&format!("n_wave{i}"));
    }
    s.env.machine.fans = Some([0, 35]);
    s.app.go_page(FANS);
    s.run(0.25);
    s.shot("n_fans0");
    s.run(2.0);
    s.shot("n_fans1");
    s.tap(108.0, 190.0);
    s.run(0.6);
    for _ in 0..7 {
        s.knob(1);
        s.run(0.04);
    }
    s.run(0.9);
    s.shot("n_fans2");
    s.env.machine.fans = Some([80, 35]);
    s.tap(252.0, 190.0);
    for _ in 0..20 {
        s.knob(1);
        s.run(0.03);
    }
    s.run(0.15);
    s.shot("n_fans3");
    s.env.machine.status = parse_status("<Run|S:12000.0,0.0,100.0,0,63.4,77.8,0,0,0|T:1,0,-1>").unwrap();
    s.run(7.0);
    s.shot("n_fans4");
    s.env.machine.fans = None;
    s.run(2.0);
    s.shot("n_fans5");
    s.env.machine.status = parse_status(idle).unwrap();
    s.app.go_page(ACTIONS);
    s.run(0.3);
    s.shot("n_act0");
    s.run(2.0);
    s.shot("n_act1");
    s.touch(true, 180.0, 110.0);
    s.run(0.7);
    s.shot("n_act2");
    s.run(0.6);
    s.touch(false, 180.0, 110.0);
    s.env.machine.op_seq = 1;
    s.env.machine.op = Cont::Sent;
    s.env.machine.status = parse_status("<Home|MPos:0,0,0|T:1,0,-1>").unwrap();
    s.run(1.0);
    s.shot("n_act3");
    s.env.machine.status = parse_status(idle).unwrap();
    s.run(4.0);
    s.touch(true, 255.0, 218.0);
    s.run(0.8);
    s.shot("n_act4");
    s.touch(false, 255.0, 218.0);
    s.run(1.0);
    s.env.machine.index = Some(job());
    s.tap(105.0, 218.0);
    s.run(0.25);
    s.shot("n_pick0");
    s.run(1.2);
    s.shot("n_pick1");
    s.knob(1);
    s.run(0.12);
    s.shot("n_pick2");
    s.touch(true, 180.0, 258.0);
    s.run(0.7);
    s.shot("n_pick3");
    s.touch(false, 180.0, 258.0);
    s.knob(-9);
    s.knob(-9);
    s.run(1.0);
    s.shot("n_pick4");
    s.tap(180.0, 316.0);
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|T:-1,0,-1|P:100,10,30,1>").unwrap();
    s.run(1.5);
    s.shot("n_act5");
    s.env.machine.status = parse_status(idle).unwrap();
    s.run(1.5);
    s.tap(180.0, 268.0);
    s.run(1.0);
    s.app.open_settings();
    s.run(1.0);
    s.knob(5);
    s.run(1.0);
    s.shot("n_menu");
    s.tap(150.0, 178.0);
    s.run(1.2);
    s.shot("n_scr0");
    s.knob(2);
    s.run(0.8);
    s.shot("n_scr1");
    s.tap(290.0, 178.0);
    s.run(0.8);
    s.shot("n_scr2");
    s.tap(150.0, 178.0);
    s.run(0.6);
    s.shot("n_scr3");
    s.knob(-1);
    s.run(0.10);
    s.shot("n_scr4");
    s.run(0.6);
    s.knob(2);
    s.run(0.6);
    s.shot("n_scr5");
    s.tap(150.0, 178.0);
    s.run(0.1);
    s.tap(180.0, 324.0);
    s.run(0.8);
    s.knob(-1);
    s.run(0.6);
    s.tap(150.0, 178.0);
    s.run(0.8);
    s.knob(6);
    s.run(0.8);
    s.tap(150.0, 178.0);
    s.run(0.8);
    s.shot("n_inv");
}

const IDLE: &str = "<Idle|MPos:-120.5,-82.25,-3.0,0|WPos:128.347,-20.25,-3.125,90|S:0|T:1,0|P:0,0,0,0>";

fn shots() {
    let mut s = Sim::new();
    for (i, t) in [0.45f32, 0.35, 0.4, 0.6, 0.8, 0.7, 0.6].iter().enumerate() {
        s.run(*t);
        s.shot(&format!("boot{i}"));
    }
    s.run(0.6);
    s.shot("boot7");
    s.run(0.4);
    s.shot("boot8");
    s.run(3.0);
    s.shot("status_welcome");
    s.online(IDLE);
    s.run(0.25);
    s.shot("status_morph");
    s.run(3.0);
    s.shot("status_idle");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|WPos:0,0,0|S:12000|T:2,0|P:1203,43,724,1>").unwrap();
    s.run(0.4);
    s.shot("status_tojob");
    s.run(4.0);
    s.shot("status_run");
    s.env.machine.status = parse_status("<Alarm|MPos:0,0,0|H:10>").unwrap();
    s.run(3.0);
    s.shot("status_alarm");
    s.tap(180.0, 266.0);
    s.online(IDLE);
    s.run(1.5);
    s.tap(180.0, 266.0);
    s.env.machine.link = Link::Searching;
    s.run(3.0);
    s.shot("status_offline");
    s.online(IDLE);
    s.run(2.0);
    // swipe
    s.touch(true, 280.0, 180.0);
    for i in 0..10 {
        s.touch(true, 280.0 - 14.0 * i as f32, 180.0);
        s.run(0.016);
    }
    s.shot("swipe");
    s.touch(false, 0.0, 0.0);
    s.run(2.0);
    s.shot("jog_pick");
    s.tap(143.0, 68.0);
    s.run(1.5);
    s.shot("jog_y");
    s.tap(85.0, 115.0);
    s.run(1.0);
    for _ in 0..9 {
        s.knob(1);
        s.run(0.03);
    }
    s.shot("jog_turn");
    let n = s.app.out.iter().filter(|a| matches!(a, Action::Machine(Cmd::Jog { .. }))).count();
    println!("jogs emitted: {n}");
    s.run(1.0);
    s.shot("jog_x");
    s.env.machine.status = parse_status("<Run|MPos:0,0,0|WPos:1,2,3|P:1203,43,724,1>").unwrap();
    s.run(1.5);
    s.shot("jog_locked");
    let before = s.app.out.len();
    s.tap(143.0, 68.0);
    s.knob(3);
    s.run(0.1);
    let bad = s.app.out[before..].iter().any(|a| matches!(a, Action::Machine(Cmd::Jog { .. })));
    println!("jog while locked: {bad}");
    s.online(IDLE);
    s.run(1.5);
    s.tap(180.0, 266.0);
    s.run(1.0);
    s.touch(true, 180.0, 180.0);
    s.run(2.6);
    s.shot("hold");
    s.run(2.45);
    s.shot("hold_burst");
    s.touch(false, 180.0, 180.0);
    s.run(1.5);
    s.shot("menu");
    s.knob(1);
    s.run(0.12);
    s.knob(1);
    s.run(0.05);
    s.shot("menu_scroll");
    s.knob(-2);
    s.run(1.0);
    s.env.wifi.nets = ["Workshop", "Neighbours-5G with a very long name", "Café Zürich", "Guest", "FRITZ!Box 7590", "iot"].iter().enumerate().map(|(i, n)| ScanNet { ssid: n.to_string(), rssi: -45 - 9 * i as i8, secure: i != 3 }).collect();
    s.tap(180.0, 178.0);
    s.run(0.15);
    s.shot("push");
    s.run(1.0);
    s.knob(2);
    s.run(0.8);
    s.shot("wifi");
    s.tap(180.0, 178.0);
    s.run(1.0);
    for (x, y) in [(33.0, 152.0), (180.0, 194.0), (197.0, 152.0)] {
        s.tap(x, y);
        s.run(0.05);
    }
    s.touch(true, 265.0, 194.0);
    s.run(0.2);
    s.shot("key");
    s.touch(false, 265.0, 194.0);
    s.knob(1);
    s.knob(1);
    s.run(0.5);
    s.shot("key_num");
    for _ in 0..8 {
        s.tap(180.0, 152.0);
    }
    s.tap(254.0, 278.0);
    s.env.wifi.join = Join::Working;
    s.run(1.2);
    s.shot("joining");
    s.env.wifi.join = Join::Failed("Wrong password".into());
    s.run(0.5);
    s.shot("join_fail");
    s.env.wifi.join = Join::Ok;
    s.run(0.7);
    s.shot("join_ok");
    s.run(3.0);
    s.shot("after_join");
    println!("screen {:?}", s.app.menu.screen());
    let mut s = Sim::new();
    s.online(IDLE);
    s.run(6.0);
    s.app.open_settings();
    s.run(1.0);
    s.env.machine.found = vec![Beacon { name: "Makera Z1 Pro".into(), ip: "192.168.1.60".into(), port: 2222, busy: false, state: "Idle".into() }];
    s.knob(1);
    s.run(0.5);
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.shot("machine");
    s.knob(1);
    s.run(0.5);
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.shot("ip");
    s.tap(180.0, 324.0);
    s.run(1.0);
    s.tap(180.0, 324.0);
    s.run(0.6);
    s.knob(1);
    s.run(0.6);
    s.tap(180.0, 178.0);
    s.run(0.6);
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.knob(18);
    s.run(1.0);
    s.shot("zones");
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.shot("time");
    s.tap(180.0, 324.0);
    s.run(0.6);
    s.knob(1);
    s.run(0.6);
    s.tap(180.0, 178.0);
    s.run(0.6);
    s.tap(180.0, 178.0);
    s.run(1.0);
    s.shot("dial");
    s.tap(180.0, 324.0);
    s.run(0.6);
    s.tap(180.0, 324.0);
    s.run(0.6);
    s.knob(2);
    s.run(0.6);
    s.tap(180.0, 178.0);
    s.run(0.5);
    s.knob(6);
    s.run(0.8);
    s.shot("about");
    s.tap(180.0, 178.0);
    s.run(0.8);
    s.shot("confirm");
    s.tap(180.0, 324.0);
    s.tap(110.0, 245.0);
    s.run(1.0);
    println!("city {}", s.app.settings.city);
}

fn interactive() {
    let mut win = minifb::Window::new("the knob", W, H, minifb::WindowOptions { scale: minifb::Scale::X2, ..Default::default() }).unwrap();
    win.set_target_fps(60);
    let mut s = Sim::new();
    s.app.settings = std::fs::read_to_string("settings.json").map(|j| Settings::from_json(&j)).unwrap_or_default();
    s.env.time = None;
    let view = Arc::new(Mutex::new(View::default()));
    let (tx, rx) = mpsc::channel();
    let v2 = view.clone();
    std::thread::spawn(move || Client::new(v2, rx).run());
    // The Mac is already on a network; pretend we joined it.
    s.env.wifi = WifiView { state: WifiState::Up, ssid: "Mac".into(), ip: "127.0.0.1".into(), rssi: -50, ..Default::default() };
    if s.app.settings.nets.is_empty() {
        s.app.settings.remember("Mac", "");
    }
    let _ = tx.send(Cmd::Network(true));
    let _ = tx.send(Cmd::SetTarget(s.app.settings.machine.clone()));
    let ctl = Arc::new(Control::default());
    let cam = Arc::new(Mutex::new(CamView::default()));
    let mail = Arc::new(Mailbox::default());
    if let Some(p) = std::env::var("CAM_PORT").ok().and_then(|p| p.parse().ok()) {
        ctl.port.store(p, std::sync::atomic::Ordering::Relaxed);
    }
    {
        let (c, v, m) = (ctl.clone(), cam.clone(), mail.clone());
        std::thread::spawn(move || run(c, v, m));
        let (m, v) = (mail.clone(), s.video.clone());
        std::thread::spawn(move || loop {
            if let Some(j) = m.take(Duration::from_secs(1)) {
                decode(&v, &j);
            }
        });
    }
    let mut buf = vec![0u32; W * H];
    let mut last = Instant::now();
    let mut down = false;
    while win.is_open() && !win.is_key_down(minifb::Key::Escape) {
        let now = Instant::now();
        let dt = (now - last).as_secs_f32();
        last = now;
        s.env.machine = view.lock().unwrap().clone();
        s.env.camera = *cam.lock().unwrap();
        *ctl.host.lock().unwrap() = s.app.settings.machine.as_ref().map_or(String::new(), |m| m.ip.clone());
        let m = win.get_mouse_down(minifb::MouseButton::Left);
        if let Some((x, y)) = win.get_mouse_pos(minifb::MouseMode::Clamp) {
            if m || down {
                s.app.input(Input::Touch { down: m, x, y }, &s.env, now);
            }
        }
        down = m;
        if let Some((_, y)) = win.get_scroll_wheel() {
            if y.abs() > 0.1 {
                s.app.input(Input::Knob(y.signum() as i32), &s.env, now);
            }
        }
        for a in s.app.out.drain(..).collect::<Vec<_>>() {
            match a {
                Action::Machine(c) => drop(tx.send(c)),
                Action::Camera(on) => ctl.on.store(on, std::sync::atomic::Ordering::Relaxed),
                Action::Save => drop(std::fs::write("settings.json", s.app.settings.to_json())),
                _ => {}
            }
        }
        s.app.update(dt, &s.env, now);
        s.app.draw(&mut s.p, &s.env, dt);
        s.f.load(&mut s.p);
        rasterise(&s.f, &mut buf);
        win.update_with_buffer(&buf, W, H).unwrap();
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("shots") => shots(),
        Some("shots2") => shots2(),
        Some("name") => shots_name(),
        Some("pages") => {
            // Cost of each screen, and of each kind of command on it.
            for (name, page) in [("status", STATUS), ("jog", JOG), ("tools", TOOLS), ("fans", FANS), ("fans+", FANS), ("actions", ACTIONS), ("actions+", ACTIONS), ("pick", ACTIONS)] {
                let mut s = Sim::new();
                s.online("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|S:0.0,0.0,100.0,0,30.4,30.8,0,0,0|T:1,0,-1>");
                s.run(7.0);
                s.env.machine.fans = Some([60, 35]);
                s.app.go_page(page);
                s.run(3.0);
                match name {
                    "fans+" => s.tap(108.0, 190.0),
                    "actions+" => { s.touch(true, 180.0, 110.0); s.run(0.6) }
                    "pick" => s.tap(105.0, 218.0),
                    _ => {}
                }
                if name != "actions+" { s.run(2.0); }
                s.f.load(&mut s.p);
                let mut buf = vec![0; W * H];
                let mut best = f32::MAX;
                for _ in 0..30 {
                    let t = Instant::now();
                    rasterise(&s.f, &mut buf);
                    best = best.min(t.elapsed().as_secs_f32() * 1e3);
                }
                println!("{name:9} {best:6.3} ms {:4} cmds", s.f.len());
            }
        }
        Some("shots6") => shots6(),
        Some("shots7") => shots7(),
        Some("readme") => shots_readme(),
        Some("shots5") => shots5(),
        Some("shots4") => shots4(),
        Some("shots3") => shots3(),
        Some("bench") => {
            let mut s = Sim::new();
            s.online(IDLE);
            s.run(8.0);
            let mut buf = vec![0; W * H];
            s.f.load(&mut s.p);
            let t = Instant::now();
            for _ in 0..200 {
                rasterise(&s.f, &mut buf);
            }
            println!("{:.3} ms/frame, {} cmds", t.elapsed().as_secs_f32() * 5.0, s.f.len());
        }
        _ => interactive(),
    }
}
