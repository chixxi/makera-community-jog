//! Safety and gesture behaviour of the UI, driven like a finger and a knob.
use knob_ui::app::*;
use knob_ui::env::*;
use knob_ui::machine::*;
use knob_ui::settings::*;
use std::time::{Duration, Instant};

const IDLE: &str = "<Idle|MPos:0,0,0,0|WPos:10,20,30,40|P:0,0,0,0>";
const X: (f32, f32) = (85.0, 112.0);

struct Rig {
    app: App,
    env: Env,
    now: Instant,
}
impl Rig {
    fn new() -> Rig {
        let mut s = Settings::default();
        s.remember("net", "");
        let mut env = Env::default();
        env.wifi.state = WifiState::Up;
        let mut r = Rig { app: App::new(s), env, now: Instant::now() };
        r.status(IDLE);
        r.app.skip_boot();
        r.run(2.0);
        r
    }
    fn status(&mut self, s: &str) {
        self.env.machine = View { link: Link::Online, status: parse_status(s).unwrap(), live: true, fw: Some(Fw::Community), ..Default::default() };
    }
    fn run(&mut self, secs: f32) {
        for _ in 0..(secs * 60.0).ceil() as i32 {
            self.now += Duration::from_micros(16_667);
            self.env.machine.at = Some(Instant::now());
            self.app.update(1.0 / 60.0, &self.env, self.now);
        }
    }
    fn touch(&mut self, down: bool, x: f32, y: f32) {
        self.app.input(Input::Touch { down, x, y }, &self.env, self.now);
    }
    fn tap(&mut self, p: (f32, f32)) {
        self.touch(true, p.0, p.1);
        self.run(0.06);
        self.touch(false, p.0, p.1);
        self.run(0.1);
    }
    fn swipe(&mut self, from: f32, to: f32) {
        for i in 0..=8 {
            self.touch(true, from + (to - from) * i as f32 / 8.0, 180.0);
            self.run(0.016);
        }
        self.touch(false, to, 180.0);
        self.run(1.0);
    }
    fn jog_page(&mut self) {
        // Status, Job, Jog
        self.swipe(280.0, 80.0);
        assert_eq!(self.app.page, JOBS);
        self.swipe(280.0, 80.0);
        assert_eq!(self.app.page, JOG);
    }
    fn knob(&mut self, n: i32) {
        self.app.input(Input::Knob(n), &self.env, self.now);
    }
    /// Total distance requested since the last call.
    fn moved(&mut self) -> f32 {
        let d = self.app.out.iter().map(|a| match a { Action::Machine(Cmd::Jog { dist, .. }) => *dist, _ => 0.0 }).sum();
        self.app.out.clear();
        d
    }
}

#[test]
fn nothing_moves_until_an_axis_is_chosen() {
    let mut r = Rig::new();
    r.knob(5);
    r.jog_page();
    r.knob(5);
    assert_eq!(r.moved(), 0.0);
    r.tap(X);
    r.knob(3);
    assert!((r.moved() - 0.3).abs() < 1e-5);
    r.tap(X);
    r.knob(3);
    assert_eq!(r.moved(), 0.0, "tapping again deselects");
}

#[test]
fn axis_releases_after_the_timeout_but_not_while_turning() {
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    for _ in 0..10 {
        r.run(20.0);
        r.knob(1);
        assert_eq!(r.app.jog_axis(), Some(0));
    }
    r.run(61.0);
    assert_eq!(r.app.jog_axis(), None);
    r.moved();
    r.knob(1);
    assert_eq!(r.moved(), 0.0);
}

#[test]
fn never_means_never() {
    let mut r = Rig::new();
    r.app.settings.disarm = 0;
    r.app.settings.dim_after = 0;
    r.jog_page();
    r.tap(X);
    r.run(400.0);
    assert_eq!(r.app.jog_axis(), Some(0));
}

#[test]
fn leaving_the_page_or_opening_settings_releases() {
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    r.swipe(80.0, 280.0);
    assert_eq!((r.app.page, r.app.jog_axis()), (JOBS, None));
    r.swipe(80.0, 280.0);
    r.jog_page();
    r.tap(X);
    r.app.open_settings();
    assert_eq!(r.app.jog_axis(), None);
}

#[test]
fn every_busy_state_blocks_and_releases() {
    for s in ["<Run|MPos:0,0,0|P:9,5,3,1>", "<Run|MPos:0,0,0>", "<Hold|MPos:0,0,0>", "<Alarm|MPos:0,0,0>", "<Home|MPos:0,0,0>", "<Tool|MPos:0,0,0>", "<Idle|MPos:0,0,0|C:5,0,1,1>"] {
        let mut r = Rig::new();
        r.jog_page();
        r.tap(X);
        r.status(s);
        r.moved();
        r.knob(4); // before the UI has even had a frame to react
        r.run(0.1);
        r.knob(4);
        assert_eq!(r.moved(), 0.0, "{s}");
        assert_eq!(r.app.jog_axis(), None, "{s}");
        r.tap(X);
        assert_eq!(r.app.jog_axis(), None, "{s}: cannot be selected while locked");
        r.status(IDLE);
        r.run(0.1);
        r.knob(4);
        assert_eq!(r.moved(), 0.0, "{s}: must be chosen again afterwards");
    }
}

#[test]
fn waking_the_display_never_moves() {
    let mut r = Rig::new();
    r.app.settings.dim_after = 30;
    r.app.settings.disarm = 0;
    r.jog_page();
    r.tap(X);
    r.run(31.0);
    assert_eq!(r.app.jog_axis(), None);
    r.moved();
    r.knob(3);
    r.knob(3);
    assert_eq!(r.moved(), 0.0);
    // A wake-up tap on a button is swallowed too.
    r.run(31.0);
    r.tap(X);
    assert_eq!(r.app.jog_axis(), None);
    r.tap(X);
    assert_eq!(r.app.jog_axis(), Some(0));
}

#[test]
fn spinning_hard_cannot_queue_far_ahead() {
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    r.tap((279.0, 246.0)); // 10 mm
    r.moved();
    r.knob(50);
    // 3000 mm/min = 50 mm/s: 0.3 s ahead plus the step in progress.
    let d = r.moved();
    assert!(d > 0.0 && d <= 20.0, "{d}");
}

#[test]
fn reverse_knob() {
    let mut r = Rig::new();
    r.app.settings.knob_invert = true;
    r.jog_page();
    r.tap(X);
    r.knob(2);
    assert!((r.moved() + 0.2).abs() < 1e-5);
}

#[test]
fn settings_need_a_full_five_second_press() {
    let mut r = Rig::new();
    r.touch(true, 180.0, 180.0);
    r.run(4.85);
    r.touch(false, 180.0, 180.0);
    r.run(0.5);
    assert_eq!(r.app.mode, Mode::Main);
    r.touch(true, 180.0, 180.0);
    r.run(5.1);
    assert_eq!(r.app.mode, Mode::Settings);
    r.touch(false, 180.0, 180.0);
    r.run(0.5);
    assert_eq!(r.app.mode, Mode::Settings, "releasing must not press anything");
    // Swipes never reach settings.
    let mut r = Rig::new();
    for _ in 0..4 {
        r.swipe(280.0, 80.0);
    }
    assert_eq!((r.app.mode, r.app.page), (Mode::Main, SCALING));
}

#[test]
fn a_long_press_on_an_axis_does_not_select_it() {
    let mut r = Rig::new();
    r.jog_page();
    r.touch(true, X.0, X.1);
    r.run(2.0);
    r.touch(false, X.0, X.1);
    r.run(0.2);
    assert_eq!(r.app.jog_axis(), None);
}

#[test]
fn settings_round_trip_and_survive_garbage() {
    let mut s = Settings::default();
    s.remember("Café \"x\"", "pä\\ss");
    s.machine = Some(Target { name: "Z1".into(), ip: "10.0.0.2".into(), port: 2222, ..Default::default() });
    assert_eq!(Settings::from_json(&s.to_json()), s);
    assert_eq!(Settings::from_json("{broken"), Settings::default());
    assert_eq!(Settings::from_json(r#"{"feed_a":60000,"theme":99}"#).feed_a, 1200);
}

#[test]
fn every_time_zone_is_well_formed() {
    for (c, z) in knob_ui::tz::ZONES {
        assert!(z.is_ascii() && z.len() > 2, "{c}");
        assert!(knob_ui::tz::offset_label(z).starts_with("UTC"), "{c}");
    }
    assert_eq!(knob_ui::tz::offset_label("IST-5:30"), "UTC+5:30");
    assert_eq!(knob_ui::tz::offset_label("<-03>3"), "UTC−3");
}

// ---- alerts ----

use knob_ui::alerts::Kind;

const TOOL: &str = "<Tool|MPos:0,0,0|T:3,0,1|P:900,40,700>";
const CONTINUE: (f32, f32) = (180.0, 258.0);

impl Rig {
    fn continues(&mut self) -> Vec<Resume> {
        let v = self.app.out.iter().filter_map(|a| match a { Action::Machine(Cmd::Continue(r)) => Some(*r), _ => None }).collect();
        self.app.out.clear();
        v
    }
    fn hold(&mut self, p: (f32, f32), secs: f32) {
        self.touch(true, p.0, p.1);
        self.run(secs);
        self.touch(false, p.0, p.1);
        self.run(0.1);
    }
    fn alert(&self) -> Option<Kind> {
        self.app.alerts.active
    }
}

#[test]
fn a_tool_change_needs_a_deliberate_hold() {
    let mut r = Rig::new();
    r.status("<Run|MPos:0,0,0|T:3,0,3|P:800,38,690>");
    r.run(0.5);
    r.status(TOOL);
    r.run(1.0);
    assert_eq!(r.alert(), Some(Kind::Tool { from: 3, to: 1 }));
    // Taps, short holds, knob turns and slides do nothing.
    r.tap(CONTINUE);
    r.hold(CONTINUE, 0.9);
    r.knob(20);
    r.touch(true, CONTINUE.0, CONTINUE.1);
    r.run(0.4);
    r.touch(true, CONTINUE.0, CONTINUE.1 - 90.0);
    r.run(2.0);
    r.touch(false, CONTINUE.0, CONTINUE.1 - 90.0);
    r.run(0.5);
    assert!(r.continues().is_empty());
    assert!(r.alert().is_some());
    r.hold(CONTINUE, 1.4);
    assert_eq!(r.continues(), vec![Resume::Tool(1)]);
    // Holding on does not send it again.
    r.hold(CONTINUE, 3.0);
    assert!(r.continues().is_empty());
    r.status("<Run|MPos:0,0,0|T:-1,0,1|P:901,40,700>");
    r.run(0.1);
    assert_eq!(r.alert(), None);
}

#[test]
fn a_refused_continue_can_be_tried_again() {
    let mut r = Rig::new();
    r.status(TOOL);
    r.run(1.0);
    r.hold(CONTINUE, 1.4);
    assert_eq!(r.continues().len(), 1);
    r.env.machine.cont = Cont::NoAnswer;
    r.env.machine.cont_seq = 1;
    r.run(0.2);
    r.hold(CONTINUE, 1.4);
    assert_eq!(r.continues().len(), 1);
}

#[test]
fn dismissing_never_continues_and_can_be_undone() {
    let mut r = Rig::new();
    r.status(TOOL);
    r.run(1.0);
    r.tap((180.0, 318.0));
    assert_eq!(r.alert(), None);
    r.run(30.0);
    assert_eq!(r.alert(), None, "stays dismissed while nothing changes");
    assert!(r.continues().is_empty());
    assert!(r.app.alerts.pending());
    r.tap((180.0, 270.0));
    assert!(r.alert().is_some());
    r.tap((180.0, 318.0));
    r.run(0.6);
    r.tap((180.0, 318.0));
    r.run(0.6);
    // The next change is a new alert.
    r.status("<Run|MPos:0,0,0|T:1,0,1|P:950,41,710>");
    r.run(0.2);
    r.status("<Tool|MPos:0,0,0|T:1,0,2|P:1200,60,900>");
    r.run(0.2);
    assert_eq!(r.alert(), Some(Kind::Tool { from: 1, to: 2 }));
}

#[test]
fn alerts_wake_the_display_release_the_axis_and_cover_settings() {
    let mut r = Rig::new();
    r.app.settings.dim_after = 30;
    r.jog_page();
    r.tap(X);
    r.status(TOOL);
    r.run(0.3);
    assert_eq!(r.app.jog_axis(), None);
    r.status(IDLE);
    r.run(1.0);
    assert_eq!(r.alert(), Some(Kind::Stopped { percent: 40 }));
    r.tap((180.0, 266.0));
    r.run(40.0);
    r.app.out.clear();
    r.status("<Alarm|MPos:0,0,0|H:11>");
    r.run(0.5);
    assert_eq!(r.alert(), Some(Kind::Alarm { code: 11 }));
    assert!(r.app.out.iter().any(|a| matches!(a, Action::Backlight(v) if *v > 0.5)));
    r.tap((180.0, 266.0));
    r.run(0.5);
    r.app.open_settings();
    r.run(1.0);
    r.status(TOOL);
    r.run(1.0);
    assert!(r.alert().is_some());
    // Touches belong to the alert, not to the menu under it.
    r.tap((180.0, 178.0));
    assert_eq!(r.app.menu.screen(), knob_ui::menu::Screen::Root);
}

#[test]
fn endings_are_told_apart() {
    let cases: [(&str, &str, Option<Kind>); 4] = [
        ("<Run|MPos:0,0,0|P:900,99,3661>", IDLE, Some(Kind::Done { secs: 3661 })),
        ("<Run|MPos:0,0,0|P:90,9,100>", IDLE, Some(Kind::Stopped { percent: 9 })),
        ("<Run|MPos:0,0,0|P:90,9,100>", "<Alarm|MPos:0,0,0|H:25>", Some(Kind::Alarm { code: 25 })),
        (IDLE, "<Idle|MPos:1,0,0>", None),
    ];
    for (a, b, want) in cases {
        let mut r = Rig::new();
        r.status(a);
        r.run(1.0);
        r.status(b);
        r.run(1.0);
        assert_eq!(r.alert(), want, "{a} -> {b}");
    }
    // Losing the connection mid-job, but not when idle.
    let mut r = Rig::new();
    r.status("<Run|MPos:0,0,0|P:90,9,100>");
    r.run(1.0);
    r.env.machine.link = Link::Searching;
    r.run(3.0);
    assert_eq!(r.alert(), None);
    r.run(5.0);
    assert_eq!(r.alert(), Some(Kind::Lost));
    r.status("<Run|MPos:0,0,0|P:95,10,110>");
    r.run(0.5);
    assert_eq!(r.alert(), None, "closes by itself when it is back");
    let mut r = Rig::new();
    r.env.machine.link = Link::Searching;
    r.run(20.0);
    assert_eq!(r.alert(), None);
}

#[test]
fn own_jogging_is_not_a_job() {
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    r.status("<Run|MPos:0,0,0>");
    r.env.machine.own_motion = true;
    r.run(1.0);
    r.status(IDLE);
    r.run(1.0);
    assert_eq!(r.alert(), None);
}

#[test]
fn camera_opens_only_while_it_is_looked_at() {
    let mut r = Rig::new();
    r.app.settings.hidden = vec![FANS as u8, ACTIONS as u8, SCALING as u8, JOBS as u8, PROBE as u8, VACUUM as u8];
    let last = |r: &mut Rig| {
        let v = r.app.out.iter().rev().find_map(|a| match a { Action::Camera(b) => Some(*b), _ => None });
        r.app.out.clear();
        v
    };
    r.run(1.0);
    r.swipe(280.0, 80.0);
    r.swipe(280.0, 80.0);
    assert_eq!(last(&mut r), None);
    r.swipe(280.0, 80.0);
    assert_eq!((r.app.page, last(&mut r)), (CAMERA, Some(true)));
    // Zoomed in, dragging looks around instead of leaving.
    r.env.camera.state = knob_ui::camera::CamState::Live;
    r.run(1.0);
    r.knob(6);
    r.run(1.0);
    r.swipe(80.0, 280.0);
    assert_eq!(r.app.page, CAMERA);
    r.tap((180.0, 180.0));
    r.run(1.0);
    r.swipe(80.0, 280.0);
    assert_eq!(r.app.page, TOOLS);
    r.run(3.0);
    assert_eq!(last(&mut r), Some(false));
    // Dimming closes it too.
    r.app.settings.dim_after = 30;
    r.swipe(280.0, 80.0);
    r.run(1.0);
    assert_eq!(last(&mut r), Some(true));
    r.run(33.0);
    assert_eq!(last(&mut r), Some(false));
}

// ---- the knob moves the machine on the jog screen and nowhere else ----

#[test]
fn the_knob_moves_nothing_on_any_other_screen() {
    let mut r = Rig::new();
    let quiet = |r: &mut Rig, what: &str| {
        for n in [1, -3, 12] {
            r.knob(n);
            r.run(0.05);
        }
        assert_eq!(r.moved(), 0.0, "{what}");
    };
    quiet(&mut r, "status");
    r.jog_page();
    r.tap(X);
    r.knob(1);
    assert!(r.moved() != 0.0);
    for p in [TOOLS, SCALING, VACUUM, FANS, ACTIONS, PROBE, CAMERA] {
        r.swipe(280.0, 80.0);
        assert_eq!(r.app.page, p);
        quiet(&mut r, "other page");
    }
    for _ in 0..9 {
        r.swipe(80.0, 280.0);
    }
    assert_eq!(r.app.page, STATUS);
    quiet(&mut r, "back on status");
    r.jog_page();
    quiet(&mut r, "jog page, axis not chosen again");
    r.tap(X);
    r.app.open_settings();
    quiet(&mut r, "settings");
}

#[test]
fn the_knob_moves_nothing_during_a_swipe_hold_or_alert() {
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    // Mid-swipe, finger still down.
    for i in 0..5 {
        r.touch(true, 280.0 - 12.0 * i as f32, 180.0);
        r.run(0.016);
    }
    r.moved();
    r.knob(4);
    assert_eq!(r.moved(), 0.0, "mid-swipe");
    // Let go towards the next page: still gliding.
    r.touch(false, 180.0, 180.0);
    r.knob(4);
    r.run(0.05);
    r.knob(4);
    assert_eq!(r.moved(), 0.0, "gliding");
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    r.touch(true, 180.0, 180.0);
    r.run(3.0);
    r.moved();
    r.knob(4);
    assert_eq!(r.moved(), 0.0, "holding for settings");
    let mut r = Rig::new();
    r.jog_page();
    r.tap(X);
    r.status("<Alarm|MPos:0,0,0|H:1>");
    r.run(0.2);
    r.moved();
    r.knob(4);
    assert_eq!(r.moved(), 0.0, "alert");
}

#[test]
fn unknown_firmware_locks_jogging() {
    let mut r = Rig::new();
    r.jog_page();
    r.env.machine.fw = None;
    r.run(0.1);
    r.tap(X);
    r.knob(3);
    assert_eq!((r.app.jog_axis(), r.moved()), (None, 0.0));
}

// ---- unlocking ----

#[test]
fn unlock_and_stay_is_a_tap_and_move_is_a_hold() {
    let (stay, mv, gone) = ((180.0, 226.0), (180.0, 275.0), (180.0, 326.0));
    let mut r = Rig::new();
    r.status("<Alarm|MPos:0,0,0|H:1>");
    r.run(1.2);
    assert_eq!(r.alert(), Some(Kind::Alarm { code: 1 }));
    r.tap(mv);
    r.hold(mv, 0.8);
    assert!(r.continues().is_empty(), "moving Z takes a full hold");
    r.hold(mv, 1.4);
    assert_eq!(r.continues(), vec![Resume::Unlock { lift: true }]);
    r.tap(stay);
    assert!(r.continues().is_empty(), "one request at a time");
    r.status(IDLE);
    r.run(0.2);
    assert_eq!(r.alert(), None);

    let mut r = Rig::new();
    r.status("<Alarm|MPos:0,0,0|H:13>");
    r.run(1.2);
    r.tap(stay);
    assert_eq!(r.continues(), vec![Resume::Unlock { lift: false }]);
    // The button is still pressed: say so and allow another try.
    r.env.machine.cont = Cont::StillLocked;
    r.env.machine.cont_seq = 1;
    r.run(0.2);
    r.tap(stay);
    assert_eq!(r.continues().len(), 1);

    let mut r = Rig::new();
    r.status("<Alarm|MPos:0,0,0|H:1>");
    r.run(1.2);
    r.tap(gone);
    assert_eq!((r.alert(), r.continues().len()), (None, 0));
}

#[test]
fn alarms_that_need_a_reset_offer_no_unlock() {
    for code in [21, 25, 41] {
        let mut r = Rig::new();
        r.status(&format!("<Alarm|MPos:0,0,0|H:{code}>"));
        r.run(1.2);
        for p in [(180.0, 226.0), (180.0, 275.0)] {
            r.hold(p, 1.5);
        }
        assert!(r.continues().is_empty());
    }
    // Not homed: unlocking is fine, moving Z is not.
    let mut r = Rig::new();
    r.status("<Alarm|MPos:0,0,0|H:15>");
    r.run(1.2);
    r.hold((180.0, 275.0), 1.5);
    assert!(r.continues().is_empty());
}

#[test]
fn jogging_on_community_firmware_raises_nothing() {
    let mut r = Rig::new();
    r.status("<Idle|MPos:0,0,0|P:4294967295,0,0,0,0>");
    r.jog_page();
    r.tap(X);
    r.knob(2);
    r.status("<Run|MPos:0,0,0|P:4294967295,0,0,0,0>");
    r.env.machine.own_motion = true;
    r.run(1.0);
    assert_eq!((r.app.jog_axis(), r.alert()), (Some(0), None));
    r.status("<Idle|MPos:0,0,0|P:4294967295,0,0,0,0>");
    r.run(1.0);
    assert_eq!((r.app.jog_axis(), r.alert()), (Some(0), None));
}

// ---- directions, screens, fans, actions ----

#[test]
fn each_axis_can_be_turned_around_on_its_own() {
    let at = [(85.0, 112.0), (143.0, 68.0), (217.0, 68.0), (275.0, 112.0)];
    for inv in 0..4 {
        let mut r = Rig::new();
        r.app.settings.axis_invert[inv] = true;
        r.jog_page();
        for (a, p) in at.iter().enumerate() {
            r.tap(*p);
            assert_eq!(r.app.jog_axis(), Some(a));
            r.moved();
            r.knob(1);
            let d = r.moved();
            assert!((d - if a == inv { -0.1 } else { 0.1 }).abs() < 1e-5, "{inv} {a} {d}");
            r.run(1.0);
        }
    }
}

#[test]
fn screens_can_be_hidden_and_sorted_and_camera_stays_last() {
    let mut s = Settings::default();
    assert!(s.toggle(TOOLS) && s.toggle(FANS) && s.toggle(SCALING) && s.toggle(VACUUM));
    assert!(!s.toggle(STATUS), "status is where dismissed alerts live");
    assert!(s.shift(2, -1) && s.shift(1, -1), "jog first");
    assert!(!s.shift(8, 1), "nothing goes past the camera");
    assert!(!s.shift(9, -1), "the camera does not move");
    let s = Settings::from_json(&s.to_json());
    assert_eq!(s.slots().all(), [JOG, STATUS, JOBS, ACTIONS, PROBE, CAMERA]);
    // Nonsense in storage is repaired, not fatal.
    let f = Settings::from_json(r#"{"order":[3,9,1,1],"hidden":[0,1,2,3,4,5,6,7,8,9,77],"city":"Berlin"}"#);
    assert_eq!((f.slots().all(), f.city.as_str()), (&[STATUS][..], "Berlin"));
    assert_eq!(*f.order.last().unwrap() as usize, CAMERA);

    let mut r = Rig::new();
    r.app.settings = s;
    r.app.go_page(STATUS);
    r.swipe(280.0, 80.0);
    assert_eq!(r.app.page, JOBS);
    r.swipe(280.0, 80.0);
    assert_eq!(r.app.page, ACTIONS);
    r.swipe(280.0, 80.0);
    r.swipe(280.0, 80.0);
    r.swipe(280.0, 80.0);
    assert_eq!(r.app.page, CAMERA);
    for _ in 0..5 {
        r.swipe(80.0, 280.0);
    }
    assert_eq!(r.app.page, JOG);
    // Jogging follows the screen to its new place.
    r.tap(X);
    r.knob(1);
    assert!(r.moved() != 0.0);
    // Hiding the screen one stands on lands somewhere that exists.
    r.app.open_settings();
    r.run(1.0);
    r.app.settings.toggle(JOG);
    r.swipe(80.0, 280.0);
    r.run(1.0);
    assert_eq!((r.app.mode, r.app.page), (Mode::Main, STATUS));
    r.knob(3);
    assert_eq!(r.moved(), 0.0);
}

#[test]
fn sorting_screens_with_the_knob() {
    let mut r = Rig::new();
    r.app.open_settings();
    r.run(1.0);
    r.knob(5);
    r.run(0.8);
    r.tap((150.0, 178.0));
    r.run(0.8);
    assert_eq!(r.app.menu.screen(), knob_ui::menu::Screen::Screens);
    r.knob(2);
    r.run(0.6);
    r.tap((150.0, 178.0)); // pick up Jog
    r.knob(2);
    r.run(0.6);
    assert_eq!(r.app.settings.order[4] as usize, JOG);
    r.knob(9);
    r.run(0.6);
    assert_eq!(r.app.settings.order[8] as usize, JOG, "stops before the camera");
    r.tap((150.0, 178.0)); // drop
    r.knob(-1);
    assert_eq!(r.app.settings.order[8] as usize, JOG, "dropped: the knob only scrolls");
    r.knob(1);
    r.run(0.6);
    r.tap((285.0, 178.0)); // switch
    assert!(!r.app.settings.shown(JOG));
    assert!(r.app.out.iter().any(|a| matches!(a, Action::Save)));
}

fn fan_cmds(r: &mut Rig) -> Vec<(usize, u8)> {
    let v = r.app.out.iter().filter_map(|a| match a { Action::Machine(Cmd::Fan { fan, percent }) => Some((*fan, *percent)), _ => None }).collect();
    r.app.out.clear();
    v
}

#[test]
fn a_fan_is_set_once_after_the_hand_rests() {
    let mut r = Rig::new();
    r.app.go_page(FANS);
    r.run(0.5);
    assert!(r.app.out.iter().any(|a| matches!(a, Action::Machine(Cmd::WatchFans(true)))));
    r.tap((108.0, 190.0));
    assert_eq!(r.app.fans.selected(), None, "speeds not known yet");
    r.env.machine.fans = Some([0, 30]);
    r.knob(3);
    r.run(0.6);
    assert!(fan_cmds(&mut r).is_empty(), "none chosen");
    r.tap((108.0, 190.0));
    assert_eq!(r.app.fans.selected(), Some(0));
    for _ in 0..4 {
        r.knob(1);
        r.run(0.05);
    }
    assert!(fan_cmds(&mut r).is_empty());
    r.run(0.5);
    assert_eq!(fan_cmds(&mut r), vec![(0, 20)]);
    r.run(0.5);
    // On the right the arc runs the other way: clockwise is less.
    r.tap((252.0, 190.0));
    r.knob(1);
    r.run(0.5);
    assert_eq!(fan_cmds(&mut r), vec![(1, 25)]);
    // An alarm takes the fans out of our hands.
    r.status("<Alarm|MPos:0,0,0|H:30>");
    r.env.machine.fans = Some([20, 25]);
    r.run(1.0);
    assert_eq!(r.app.fans.selected(), None);
    assert!(fan_cmds(&mut r).is_empty());
    r.status(IDLE);
    r.run(1.0);
    r.swipe(80.0, 280.0);
    r.run(2.0);
    assert!(r.app.out.iter().any(|a| matches!(a, Action::Machine(Cmd::WatchFans(false)))));
}

fn ops(r: &mut Rig) -> Vec<Op> {
    let v = r.app.out.iter().filter_map(|a| match a { Action::Machine(Cmd::Operate(o)) => Some(o.clone()), _ => None }).collect();
    r.app.out.clear();
    v
}
const HOME_B: (f32, f32) = (118.0, 122.0);
const CHANGE_B: (f32, f32) = (242.0, 122.0);
const CAL_B: (f32, f32) = (118.0, 236.0);
const GOTO_B: (f32, f32) = (242.0, 236.0);
const GO_B: (f32, f32) = (180.0, 258.0);

fn actions(st: &str) -> Rig {
    let mut r = Rig::new();
    r.status(st);
    r.app.go_page(ACTIONS);
    r.run(0.5);
    r
}

#[test]
fn actions_take_a_full_hold() {
    const T1: &str = "<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>";
    for (b, op) in [(HOME_B, Op::Home), (CAL_B, Op::Calibrate)] {
        let mut r = actions(T1);
        r.tap(b);
        r.hold(b, 0.8);
        assert!(ops(&mut r).is_empty());
        // Sliding off, or turning the knob, calls it off.
        r.touch(true, b.0, b.1);
        r.run(0.4);
        r.touch(true, b.0, b.1 - 30.0);
        r.run(1.5);
        r.touch(false, b.0, b.1 - 30.0);
        r.touch(true, b.0, b.1);
        r.run(0.4);
        r.knob(1);
        r.run(1.5);
        r.touch(false, b.0, b.1);
        assert!(ops(&mut r).is_empty());
        r.run(0.6);
        r.touch(true, b.0, b.1);
        r.run(7.0);
        assert_eq!(ops(&mut r), vec![op], "once, however long it is held");
        assert_eq!(r.app.mode, Mode::Main, "and it never turns into the settings press");
        r.touch(false, b.0, b.1);
    }
}

#[test]
fn changing_tools_from_the_picker() {
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.hold(CHANGE_B, 0.2);
    assert_eq!(r.app.actions.picking(), Some(2));
    r.knob(2);
    r.run(0.5);
    assert_eq!((r.app.actions.picking(), r.moved()), (Some(4), 0.0));
    r.tap(GO_B);
    assert!(ops(&mut r).is_empty());
    r.hold(GO_B, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Change(4)]);
    r.env.machine.op_seq = 1;
    r.env.machine.op = Cont::Sent;
    r.run(0.1);
    assert_eq!(r.app.actions.picking(), None);
    // The tool already there cannot be asked for.
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.tap(CHANGE_B);
    r.knob(-1);
    r.run(0.4);
    r.hold(GO_B, 1.4);
    assert!(ops(&mut r).is_empty());
    r.tap((180.0, 316.0));
    assert_eq!(r.app.actions.picking(), None);
}

#[test]
fn actions_are_refused_whenever_the_machine_is_busy() {
    for st in ["<Run|MPos:0,0,0|T:1,0|P:9,5,3,1>", "<Run|MPos:0,0,0|T:1,0>", "<Hold|MPos:0,0,0|T:1,0>", "<Home|MPos:0,0,0|T:1,0>", "<Sleep|MPos:0,0,0|T:1,0>"] {
        let mut r = actions(st);
        for b in [HOME_B, CAL_B] {
            r.hold(b, 1.5);
        }
        r.tap(CHANGE_B);
        r.hold(GO_B, 1.5);
        assert!(ops(&mut r).is_empty(), "{st}");
    }
    let mut r = actions("<Idle|MPos:0,0,0|T:-1,0>");
    r.hold(CAL_B, 1.5);
    assert!(ops(&mut r).is_empty(), "no tool to measure");
    // Starting a job mid-hold stops the hold.
    let mut r = actions("<Idle|MPos:0,0,0|T:1,0>");
    r.touch(true, HOME_B.0, HOME_B.1);
    r.run(0.6);
    r.status("<Run|MPos:0,0,0|T:1,0|P:9,5,3,1>");
    r.run(1.5);
    r.touch(false, HOME_B.0, HOME_B.1);
    assert!(ops(&mut r).is_empty());
    // On other screens the same spot does nothing.
    let mut r = Rig::new();
    r.hold(HOME_B, 1.6);
    assert!(ops(&mut r).is_empty());
}

#[test]
fn being_busy_without_a_job_raises_nothing() {
    let mut r = Rig::new();
    for st in ["<Home|MPos:0,0,0>", "<Run|MPos:0,0,0>", IDLE] {
        r.status(st);
        r.run(1.5);
        assert_eq!(r.alert(), None, "{st}");
    }
}

// ---- scaling, 3D probe, rotation ----

const SCALED: &str = "<Idle|MPos:0,0,0,0|WPos:0,0,0,0|F:0.0,1000.0,80.0|S:0.0,12000.0,100.0,0,30,31,0,0,0|T:1,0,-1>";

fn scales(r: &mut Rig) -> Vec<(bool, u8)> {
    let v = r.app.out.iter().filter_map(|a| match a { Action::Machine(Cmd::Scale { spindle, percent }) => Some((*spindle, *percent)), _ => None }).collect();
    r.app.out.clear();
    v
}

#[test]
fn scaling_has_a_floor_a_stop_at_100_and_a_ceiling() {
    let mut r = Rig::new();
    r.app.go_page(SCALING);
    r.status(SCALED);
    r.run(0.5);
    r.knob(3);
    r.run(0.6);
    assert!(scales(&mut r).is_empty(), "none chosen");
    r.tap((106.0, 190.0));
    r.knob(-2);
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 70)]);
    for _ in 0..20 {
        r.knob(1);
    }
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 100)]);
    for _ in 0..40 {
        r.knob(-1);
    }
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 10)], "what the machine itself allows");
    // The right side turns the other way round.
    r.tap((254.0, 190.0));
    r.run(2.0);
    r.knob(1);
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(true, 95)]);
    // Above 100 only on purpose: rest at the stop, then turn on.
    r.tap((106.0, 190.0));
    r.run(5.0);
    r.status("<Run|MPos:0,0,0,0|WPos:0,0,0,0|F:900.0,1000.0,95.0|S:9000.0,12000.0,100.0,0,30,31,0,0,0|T:1,0,-1|P:9,5,3,1>");
    r.run(1.0);
    for _ in 0..30 {
        r.knob(1);
        r.run(0.02);
    }
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 100)], "spinning on stops at 100");
    r.run(0.5);
    r.knob(1);
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 105)]);
    for _ in 0..60 {
        r.knob(1);
    }
    r.run(0.5);
    assert_eq!(scales(&mut r), vec![(false, 200)]);
    for _ in 0..60 {
        r.knob(-1);
        if r.app.out.len() > 400 { break; }
    }
    r.run(0.5);
    assert_eq!(scales(&mut r).len(), 1);
    // Set higher still elsewhere: only downwards from here.
    r.run(6.0);
    r.status("<Run|MPos:0,0,0,0|WPos:0,0,0,0|F:900.0,1000.0,300.0|S:9000.0,12000.0,100.0,0,30,31,0,0,0|T:1,0,-1|P:9,5,3,1>");
    r.run(6.0);
    r.tap((106.0, 190.0));
    if r.app.scaling.selected().is_none() {
        r.tap((106.0, 190.0));
    }
    r.knob(1);
    r.run(0.5);
    assert!(scales(&mut r).is_empty());
    r.knob(-1);
    r.run(0.5);
    assert_eq!(scales(&mut r).len(), 1);
    r.status("<Tool|MPos:0,0,0,0|F:0,0,100|S:0,0,100,0,30,31,0,0,0|T:1,0,2>");
    r.run(0.5);
    r.knob(-1);
    r.run(0.5);
    assert!(scales(&mut r).is_empty());
}

#[test]
fn the_3d_probe_is_on_the_wheel() {
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.tap(CHANGE_B);
    assert_eq!(r.app.actions.picking(), Some(2));
    r.knob(-1);
    r.knob(-1);
    r.run(0.5);
    assert_eq!(r.app.actions.picking(), Some(999_990));
    r.hold(GO_B, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Change(999_990)]);
    // Makera's own firmware numbers it differently.
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.env.machine.fw = Some(Fw::Stock);
    r.tap(CHANGE_B);
    r.knob(-1);
    r.knob(-1);
    r.run(0.5);
    assert_eq!(r.app.actions.picking(), Some(9999));
    r.knob(-1);
    assert_eq!(r.app.actions.picking(), Some(0));
    // Already there, or unknown firmware: no.
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:999990,0,-1>");
    r.tap(CHANGE_B);
    assert_eq!(r.app.actions.picking(), Some(1));
    r.knob(-1);
    r.run(0.4);
    r.hold(GO_B, 1.4);
    assert!(ops(&mut r).is_empty());
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.env.machine.fw = None;
    r.tap(CHANGE_B);
    r.knob(-2);
    r.run(0.4);
    r.hold(GO_B, 1.4);
    assert!(ops(&mut r).is_empty());
    assert_eq!(tool_label(999_990), "3D probe");
}

#[test]
fn rotating_turns_the_picture_once_it_has_faded() {
    let turns = |r: &mut Rig| -> Vec<u8> {
        let v = r.app.out.iter().filter_map(|a| match a { Action::Rotate(q) => Some(*q), _ => None }).collect();
        r.app.out.clear();
        v
    };
    let mut r = Rig::new();
    r.run(1.0);
    assert!(turns(&mut r).is_empty());
    r.app.settings.rotation = 2;
    r.run(0.05);
    assert!(turns(&mut r).is_empty());
    r.run(0.4);
    assert_eq!(turns(&mut r), vec![2]);
    r.run(1.0);
    assert!(turns(&mut r).is_empty());
    assert_eq!(Settings::from_json(&r.app.settings.to_json()).rotation, 2);
    assert!(Settings::from_json(r#"{"rotation":9}"#).rotation < 4);
}

// ---- go to, the job screen, probing ----

#[test]
fn go_to_is_a_wheel_and_a_hold() {
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.hold(GOTO_B, 0.2);
    assert!(r.app.actions.going());
    r.knob(1);
    r.run(0.4);
    r.tap(GO_B);
    assert!(ops(&mut r).is_empty(), "a tap is not enough");
    r.hold(GO_B, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Goto(Goto::WorkOrigin)]);
    // With a job known, its lower left corner is a place too.
    let mut r = actions("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    let mut ix = knob_ui::job::Indexer::new("a.nc");
    ix.feed(b"G90\nG0 X5 Y7\nG1 X-2.5 Y3\nG91\nG1 X-100\nG90\nG53 G0 X-300 Y-300\nG1 Y1.5\n");
    let ix = ix.finish();
    assert_eq!(ix.origin, Some((-2.5, 1.5)));
    r.env.machine.index = Some(std::sync::Arc::new(ix));
    r.hold(GOTO_B, 0.2);
    r.knob(2);
    r.run(0.4);
    r.hold(GO_B, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Goto(Goto::PathOrigin(-2.5, 1.5))]);
    // Never while a job runs.
    let mut r = actions("<Run|MPos:0,0,0,0|T:1,0,-1|P:9,5,3,1>");
    r.hold(GOTO_B, 0.2);
    assert!(!r.app.actions.going());
}

const MAIN_B: (f32, f32) = (180.0, 176.0);
const FEEDHOLD_B: (f32, f32) = (84.0, 258.0);
const STOP_B: (f32, f32) = (276.0, 258.0);

#[test]
fn the_job_screen_pauses_with_a_tap_and_stops_with_a_hold() {
    let mut r = Rig::new();
    r.app.go_page(JOBS);
    r.run(0.5);
    r.tap(MAIN_B);
    r.hold(STOP_B, 2.0);
    assert!(ops(&mut r).is_empty(), "no job, nothing to do");
    r.status("<Run|MPos:0,0,0|T:1,0,-1|P:9,5,3,1>");
    r.run(1.0);
    r.tap(STOP_B);
    r.hold(STOP_B, 1.0);
    assert!(ops(&mut r).is_empty(), "stopping takes a long hold");
    r.tap(MAIN_B);
    assert_eq!(ops(&mut r), vec![Op::Job(JobAct::Pause)]);
    // Paused from here: no pop-up about it, the screen says it already.
    r.env.machine.op_seq = 1;
    r.env.machine.op = Cont::Sent;
    r.status("<Pause|MPos:0,0,0|T:1,0,-1|P:9,5,3,0>");
    r.env.machine.op_seq = 1;
    r.env.machine.op = Cont::Sent;
    r.run(1.0);
    assert_eq!(r.alert(), None);
    r.tap(MAIN_B);
    assert!(ops(&mut r).is_empty(), "going on takes a hold");
    r.hold(MAIN_B, 1.3);
    assert_eq!(ops(&mut r), vec![Op::Job(JobAct::Resume)]);
    r.env.machine.op_seq = 2;
    r.run(1.0);
    r.status("<Run|MPos:0,0,0|T:1,0,-1|P:9,5,3,1>");
    r.run(1.0);
    r.tap(FEEDHOLD_B);
    r.run(0.2);
    // The machine took it.
    r.env.machine.op_seq += 1;
    r.env.machine.op = Cont::Sent;
    r.run(0.2);
    r.hold(STOP_B, 1.7);
    assert_eq!(ops(&mut r), vec![Op::Job(JobAct::Hold), Op::Job(JobAct::Stop)]);
    assert_eq!(r.app.mode, Mode::Main);
}

const PROBE_GO: (f32, f32) = (180.0, 258.0);
const PROBED: &str = "<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:999990,0,-1>";

fn probing(st: &str) -> Rig {
    let mut r = Rig::new();
    r.status(st);
    r.app.go_page(PROBE);
    r.run(0.6);
    r
}

#[test]
fn without_the_3d_probe_the_screen_offers_to_put_it_in() {
    let mut r = probing("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:1,0,-1>");
    r.tap((180.0, 160.0));
    r.knob(2);
    r.hold(PROBE_GO, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Change(999_990)]);
    assert_eq!(r.app.probing.level(), 0);
    // Blocked while a job runs, whatever is in the spindle.
    for st in ["<Run|MPos:0,0,0|T:999990,0,-1|P:9,5,3,1>", "<Run|MPos:0,0,0|T:1,0,-1|P:9,5,3,1>"] {
        let mut r = probing(st);
        r.tap((180.0, 160.0));
        r.hold(PROBE_GO, 1.4);
        assert!(ops(&mut r).is_empty());
        assert_eq!(r.app.probing.level(), 0);
    }
    // And with Makera's own firmware, which has no probing cycles.
    let mut r = probing(PROBED);
    r.env.machine.fw = Some(Fw::Stock);
    r.run(0.2);
    r.tap((180.0, 160.0));
    r.hold(PROBE_GO, 1.4);
    assert!(ops(&mut r).is_empty());
}

#[test]
fn a_probing_cycle_is_chosen_set_and_held() {
    let mut r = probing(PROBED);
    // Outside corner (second on the wheel, after Z height), back right
    r.knob(1);
    r.run(0.9);
    r.tap((180.0, 160.0));
    assert_eq!(r.app.probing.level(), 1);
    r.knob(1);
    r.run(0.3);
    r.tap((180.0, 160.0));
    assert_eq!(r.app.probing.level(), 2);
    r.hold(PROBE_GO, 1.4);
    assert!(ops(&mut r).is_empty(), "X and Y are required");
    // X: tap the row to edit, turn up 20 steps of 0.5
    r.tap((180.0, 150.0));
    for _ in 0..20 {
        r.knob(1);
        r.run(0.05);
    }
    r.tap((180.0, 150.0));
    r.knob(1);
    r.run(0.3);
    r.tap((180.0, 150.0));
    for _ in 0..10 {
        r.knob(1);
        r.run(0.05);
    }
    r.tap((180.0, 150.0));
    r.hold(PROBE_GO, 1.4);
    let o = ops(&mut r);
    let Some(Op::Probe(l)) = o.first() else { panic!("{o:?}") };
    // Back right probes X− and Y−; S1 zeroes X/Y, as the Controller sends it.
    assert!(l.starts_with("M464 X-") && l.contains(" Y-") && l.ends_with(" S1"), "{l}");
    assert!(r.app.settings.probe.contains_key("0X"), "values are kept");
    // Back from the numbers to the wheel.
    r.tap((180.0, 46.0));
    r.tap((180.0, 46.0));
    assert_eq!(r.app.probing.level(), 0);
    // Turning a value below zero hands it back to the firmware.
    r.app.settings.set_probe_value("0F".into(), Some(10.0));
    assert!(knob_ui::probe::gcode(1, 0, &|c| r.app.settings.probe_value(&format!("0{c}"))).unwrap().contains(" F10"));
}

#[test]
fn every_probing_cycle_says_what_the_controller_would() {
    use knob_ui::probe::gcode;
    let set = |pairs: &'static [(char, f32)]| move |c: char| pairs.iter().find(|p| p.0 == c).map(|p| p.1);
    let xy: &[(char, f32)] = &[('X', 10.0), ('Y', 8.0), ('Z', 5.0), ('E', 3.0), ('R', 6.0), ('H', 4.0)];
    let cases = [
        (1, 0, "M464 X10 Y-8 E3 H4 R6 S1"),
        (1, 3, "M464 X10 Y8 E3 H4 R6 S1"),
        (2, 1, "M463 X-10 Y-8 H4 R6 S1"),
        (3, 0, "M466 Y-8 R6 S2"),
        (3, 2, "M466 Z-5 R6 S2"),
        (3, 3, "M466 X-10 R6 S2"),
        (4, 0, "M461 X10 H4 R6 S1"),
        (4, 2, "M461 X10 Y8 H4 R6 S1"),
        (5, 1, "M462 Y8 E3 H4 R6 S1"),
        (6, 0, "M465 X10 E-3 H4 R6 S1"),
        (6, 1, "M465 Y8 E3 H4 R6 S1"),
        (7, 0, "M460.1 X10 E3 H4 R6"),
        (7, 2, "M460.2 Y8 E3 H4 R6"),
        (8, 1, "M469.5 X10 H4 R6"),
        (8, 2, "M469.1"),
        (9, 0, "M465.1 Y8 H4 R6 V1 S1"),
        (10, 0, "M491"),
    ];
    for (c, v, want) in cases {
        assert_eq!(gcode(c, v, &set(xy)).unwrap(), want, "{c}/{v}");
    }
    assert!(gcode(1, 0, &|_| None).is_err());
    assert_eq!(gcode(6, 1, &set(&[('Y', 4.0)])).unwrap(), "M465 Y4 E2 S1", "probe depth defaults to 2");
    assert_eq!(gcode(2, 0, &set(&[('X', 1.0), ('Y', 1.0), ('I', 1.0)])).unwrap(), "M463 X1 Y-1 S1 I1");
    // Z height: the firmware's own Z probe, where the probe is or at the work origin.
    assert_eq!(gcode(0, 0, &set(&[('x', 12.5), ('y', -3.25)])).unwrap(), "M495 X12.5 Y-3.25 O0 F0");
    assert_eq!(gcode(0, 1, &|_| None).unwrap(), "M495 X0 Y0 O0 F0");
    assert!(gcode(0, 0, &|_| None).is_err(), "no position, no probing here");
    assert!(is_probe_line("M495 X12.5 Y-3.25 O0 F0"));
    assert!(!is_probe_line("M495 X1 Y1 A10 B10 I3 J3 H5"), "never auto-levelling");
}

#[test]
fn z_height_works_with_the_wired_probe_too() {
    // The wired probe (tool 0) is in: Z height, here, straight down.
    let mut r = probing("<Idle|MPos:0,0,0,0|WPos:12.5,-3.25,4,0|T:0,0,-1>");
    r.tap((180.0, 160.0));
    r.run(0.5);
    r.tap((180.0, 160.0));
    r.run(0.5);
    assert_eq!(r.app.probing.level(), 2);
    r.hold(PROBE_GO, 1.4);
    assert_eq!(ops(&mut r), vec![Op::Probe("M495 X12.5 Y-3.25 O0 F0".into())]);
    // The corner cycles need the 3D probe: nothing is sent with the wired one.
    let mut r = probing("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|T:0,0,-1>");
    r.knob(1);
    r.run(0.9);
    r.tap((180.0, 160.0));
    r.run(0.5);
    r.tap((180.0, 160.0));
    r.run(0.5);
    r.app.settings.set_probe_value("0X".into(), Some(5.0));
    r.app.settings.set_probe_value("0Y".into(), Some(5.0));
    r.hold(PROBE_GO, 1.4);
    assert!(ops(&mut r).is_empty());
    // And the machine side refuses a 3D cycle with the wired probe anyway.
    let st = parse_status("<Idle|MPos:0,0,0|T:0,0,-1>").unwrap();
    assert!(Op::Probe("M464 X5 Y5".into()).refused(&st).is_some());
    assert!(Op::Probe("M495 X0 Y0 O0 F0".into()).refused(&st).is_none());
}

#[test]
fn the_display_turns_off_and_the_waking_turn_moves_nothing() {
    let mut r = Rig::new();
    r.app.settings.dim_after = 30;
    r.app.settings.off_after = 60;
    r.jog_page();
    r.tap(X);
    r.knob(1);
    assert!(r.moved() != 0.0);
    r.run(31.0);
    assert!(!r.app.dark(), "dimmed, not off");
    assert_eq!(r.app.jog_axis(), None, "dimming lets go of the axis");
    r.run(31.0);
    assert!(r.app.dark(), "off after a minute");
    let bl = r.app.out.iter().rev().find_map(|a| match a { Action::Backlight(b) => Some(*b), _ => None });
    assert_eq!(bl, Some(0.0));
    // The turn that wakes it only wakes it.
    r.knob(3);
    assert_eq!(r.moved(), 0.0);
    r.run(1.0);
    assert!(!r.app.dark());
    r.knob(3);
    assert_eq!(r.moved(), 0.0, "no axis is chosen any more");
    // Never: it only dims.
    let mut r = Rig::new();
    r.app.settings.off_after = 0;
    r.app.settings.dim_after = 30;
    r.run(4000.0);
    assert!(!r.app.dark());
}

fn vac_cmds(r: &mut Rig) -> Vec<Cmd> {
    let v = r.app.out.iter().filter_map(|a| match a {
        Action::Machine(c @ (Cmd::Vacuum(_) | Cmd::Light(_))) => Some(c.clone()),
        _ => None,
    });
    let v = v.collect();
    r.app.out.clear();
    v
}

#[test]
fn vacuum_goes_off_auto_power_and_the_light_switches() {
    let mut r = Rig::new();
    r.status("<Idle|MPos:0,0,0,0|WPos:0,0,0,0|S:0,0,100,0,30,31,0,0,0|T:1,0,-1>");
    r.env.machine.version = "2.3.0c".into();
    r.env.machine.extras = Some(Extras { light: false, vac: Some(0) });
    r.app.go_page(VACUUM);
    r.run(0.6);
    r.knob(1);
    r.run(0.6);
    assert!(vac_cmds(&mut r).is_empty(), "turning does nothing until the vacuum is chosen");
    r.tap((108.0, 190.0));
    r.knob(1);
    r.run(0.6);
    assert!(matches!(vac_cmds(&mut r)[..], [Cmd::Vacuum(Vac::Auto)]));
    r.knob(1);
    r.run(0.6);
    assert!(matches!(vac_cmds(&mut r)[..], [Cmd::Vacuum(Vac::Level(10))]));
    r.knob(-2);
    r.run(0.6);
    assert!(matches!(vac_cmds(&mut r)[..], [Cmd::Vacuum(Vac::Off)]), "back past auto to off");
    // The light is one tap.
    r.tap((252.0, 190.0));
    assert!(matches!(vac_cmds(&mut r)[..], [Cmd::Light(true)]));
    // Offline, nothing at all.
    r.env.machine.link = Link::Searching;
    r.run(0.5);
    r.tap((252.0, 190.0));
    r.tap((108.0, 190.0));
    r.knob(3);
    r.run(0.6);
    assert!(vac_cmds(&mut r).is_empty());
}

#[test]
fn vacuum_and_light_as_the_firmware_says_them() {
    assert_eq!(vac_lines(Vac::Auto, Fw::Community), ["M852", "M331.3"]);
    assert_eq!(vac_lines(Vac::Level(60), Fw::Community), ["M332.3", "M851 S60"]);
    assert_eq!(vac_lines(Vac::Off, Fw::Community), ["M332.3", "M852"]);
    assert_eq!(vac_lines(Vac::Auto, Fw::Stock), ["M852", "M331"]);
    assert_eq!((light_line(true), light_line(false)), ("M821", "M822"));
    let x = parse_extras("{S:0,0|V:1,30|F:0,0|G:1,0,0,1,80|T:0}").unwrap();
    assert_eq!(x, Extras { light: true, vac: Some(80) });
    assert_eq!(parse_extras("{V:1,30|F:0,0|G:0,0,0,0,80}").unwrap().vac, Some(0), "off reads as 0");
    assert_eq!(parse_extras("{V:1,30|F:0,0|G:0}").unwrap().vac, None);
    let s = parse_status("<Idle|MPos:0,0,0|S:0.0,0.0,100.0,0,30.0,31.0,0,0,1>").unwrap();
    assert_eq!((s.ext_mode, vac_auto(Fw::Community, &s)), (Some(true), Some(true)));
    assert!(!vac_auto_supported(Fw::Community, "2.1.0c"));
    assert!(vac_auto_supported(Fw::Community, "2.3.0c-RC2"));
}
