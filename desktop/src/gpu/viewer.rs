// One window: one device, its stream, the toolbar and footer, and the device
// menu and question (egui, gpu/ui.rs) drawn inside it; or the home screen
// (gpu/home.rs), egui only, until a Mac is opened. Input on the picture goes through core::input::ViewerState.
// Window events reach egui first; what egui takes never reaches the simulator.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::Window;

use crate::core::input::{HostCall, InputEvent, Mode, Mods, ViewerState};
use crate::core::layout::{Layout, RectF, Theme};
use crate::core::net::{self, LiveEvent, LiveHandle, TaskHandle};
use crate::core::ui::UiEvent;
use crate::core::video::{Stats, Toast, VideoCmd, VideoEvent};

use super::chrome::{self, Hit};
use super::home::{self, HomeAction, HomeState};
use super::platform;
use super::render::{EguiFrame, Gpu, Scene, Surface};
use super::ui::{self, Answer};
use super::video::{self, Slot};
use super::conn::MacConn;
use super::{Choice, Mac, Out, Shared};
use crate::core::config::Config;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dot {
    Idle,
    Live,
    Err,
}

struct PickerItem {
    udid: String,
    name: String,
    runtime: String,
    booted: bool,
    taken: bool,
}

pub struct Viewer {
    pub id: u32,
    pub window: Arc<Window>,
    surface: Surface,
    video_tx: std::sync::mpsc::Sender<VideoCmd>,
    slot: Slot,
    stats: Arc<Stats>,
    input: ViewerState,
    scale: f32,
    theme: Theme,
    // The Mac this window shows (its key in sh.conns); None on the home screen.
    pub mac: Option<String>,
    pub udid: Option<String>,
    want: Option<String>,
    devices: Vec<PickerItem>,
    restart_on_refresh: bool,
    quality: String,
    pub gen: u64,
    live: Option<LiveHandle>,
    live_opened: bool,
    live_fatal: Option<String>,
    live_retry: Option<Instant>,
    fallback: Option<TaskHandle>,
    landscape: Option<bool>,
    fitted: Option<(f32, bool)>,
    sim_dark: bool,
    recording: Option<Instant>,
    pasteboard_seen: Option<String>,
    status: String,
    dot: Dot,
    mode_label: String,
    fps_label: String,
    stats_due: Instant,
    // What's drawn over the picture.
    is_pad: bool,
    show_phone: bool,
    placeholder: Option<String>,
    banner: Option<String>,
    toast: Option<Toast>,
    offline: bool,
    // Pointer and keyboard state for the chrome.
    cursor: (f32, f32),
    hover: Option<Hit>,
    hover_since: Instant,
    pressed: Option<Hit>,
    on_video: bool,
    mods: Mods,
    // The device menu is open.
    menu: bool,
    // A device waiting for "this window or a new one".
    pub ask: Option<String>,
    ask_names: (String, String),
    egui: egui_winit::State,
    pub last_active: SystemTime,
    // The window shows the home screen instead of a simulator.
    pub home: Option<HomeState>,
    // A Metro this window asks about ("Expo is running for …").
    expo: Option<iosway_core::metro::FoundMetro>,
}

const TOOLTIP_AFTER: Duration = Duration::from_millis(600);

impl Viewer {
    pub fn new(sh: &Shared, id: u32, mac: Option<String>, window: Arc<Window>, surface: Surface, want: Option<String>, quality: String) -> Viewer {
        // No Mac: the home screen.
        let home = mac.is_none().then(|| HomeState::new(sh.config_error.clone()));
        let scale = window.scale_factor() as f32;
        let theme = Theme::new(super::is_dark(&window));
        let slot: Slot = Arc::new(Mutex::new(None));
        let stats = Arc::new(Stats::default());
        let video_tx = video::spawn(id, window.clone(), slot.clone(), stats.clone(), sh.ui.clone());
        let mut input = ViewerState::new();
        input.scale = scale;
        let ctx = egui::Context::default();
        ui::theme(&ctx, theme.dark);
        let egui = egui_winit::State::new(ctx, egui::ViewportId::ROOT, &window, Some(scale), None, None);
        let mut v = Viewer {
            id,
            window,
            surface,
            video_tx,
            slot,
            stats,
            input,
            scale,
            theme,
            mac,
            udid: None,
            want,
            devices: Vec::new(),
            restart_on_refresh: false,
            quality,
            gen: 0,
            live: None,
            live_opened: false,
            live_fatal: None,
            live_retry: None,
            fallback: None,
            landscape: None,
            fitted: None,
            sim_dark: theme.dark,
            recording: None,
            pasteboard_seen: None,
            status: "Connecting to the Mac…".into(),
            dot: Dot::Idle,
            mode_label: String::new(),
            fps_label: String::new(),
            stats_due: Instant::now() + Duration::from_secs(1),
            is_pad: false,
            show_phone: false,
            placeholder: Some("Connecting to the Mac…".into()),
            banner: None,
            toast: None,
            offline: false,
            cursor: (-1.0, -1.0),
            hover: None,
            hover_since: Instant::now(),
            pressed: None,
            on_video: false,
            mods: Mods::default(),
            menu: false,
            ask: None,
            ask_names: Default::default(),
            egui,
            last_active: SystemTime::now(),
            home,
            expo: None,
        };
        #[cfg(windows)]
        platform::title_bar(&v.window, v.theme.bar, v.theme.text);
        v.relayout();
        v
    }

    pub fn shut_down(&mut self) {
        self.live = None;
        self.fallback = None;
        let _ = self.video_tx.send(VideoCmd::Quit);
    }

    fn size(&self) -> (f32, f32) {
        let s = self.window.inner_size();
        (s.width as f32, s.height as f32)
    }

    fn video_area(&self) -> RectF {
        let (w, h) = self.size();
        chrome::video_area(w, h, self.scale)
    }

    fn relayout(&mut self) {
        let v = self.video_area();
        self.input.layout = Layout::compute(v.width(), v.height(), self.input.frame, self.is_pad, self.scale);
        self.input.scale = self.scale;
    }

    fn redraw(&self) {
        self.window.request_redraw();
    }

    // ---- window shape ----------------------------------------------------------
    // The window takes the device's shape when the picture's shape changes.
    // ponytail: there's no aspect lock while dragging an edge (winit has no portable hook for it); the phone just fits the space.

    fn aspect(&self) -> Option<f32> {
        let f = self.input.frame;
        (f.0 > 0 && f.1 > 0).then(|| f.0 as f32 / f.1 as f32)
    }

    // Window size minus the screen's: bars and bezel.
    fn extra(&self) -> (f32, f32) {
        let s = self.scale;
        let (cx, cy) = Layout::chrome(self.is_pad, s);
        (cx, cy + ((chrome::TITLEBAR + chrome::TOOLBAR) * s).round() + (chrome::FOOTER * s).round())
    }

    fn min_screen(&self, a: f32) -> (f32, f32) {
        let s = self.scale;
        let (ex, _) = self.extra();
        let mut sw = (300.0 * s - ex).max(1.0);
        let mut sh = sw / a;
        let short = 180.0 * s;
        if sw.min(sh) < short {
            let k = short / sw.min(sh);
            (sw, sh) = (sw * k, sh * k);
        }
        (sw, sh)
    }

    fn fit_window(&mut self) {
        let Some(a) = self.aspect() else { return };
        if self.fitted.is_some_and(|(f, _)| (f - a).abs() < 0.01) || self.window.is_minimized() == Some(true) || self.window.is_maximized() {
            return;
        }
        let (before, was_pad) = self.fitted.unwrap_or((1206.0 / 2622.0, false));
        let (cx, cy) = Layout::chrome(was_pad, self.scale);
        let v = self.video_area();
        let (aw, ah) = ((v.width() - cx).max(1.0), (v.height() - cy).max(1.0));
        let sw0 = aw.min(ah * before);
        let long = sw0.max(sw0 / before);
        self.fitted = Some((a, self.is_pad));
        let (mut sw, mut sh) = if a <= 1.0 { (long * a, long) } else { (long, long / a) };
        let (ex, ey) = self.extra();
        if let Some(m) = self.window.current_monitor() {
            let size = m.size();
            let k = ((size.width as f32 * 0.95 - ex) / sw).min((size.height as f32 * 0.9 - ey) / sh).min(1.0);
            (sw, sh) = (sw * k, sh * k);
        }
        let (mw, mh) = self.min_screen(a);
        if sw < mw || sh < mh {
            (sw, sh) = (mw, mh);
        }
        let (w, h) = ((sw + ex).ceil(), (sh + ey).ceil());
        let (mw, mh) = ((mw + ex).ceil(), (mh + ey).ceil());
        self.window.set_min_inner_size(Some(PhysicalSize::new(mw as u32, mh as u32)));
        let _ = self.window.request_inner_size(PhysicalSize::new(w as u32, h as u32));
        self.relayout();
        self.redraw();
    }

    // ---- state shown in the window ---------------------------------------------

    fn set_status(&mut self, text: impl Into<String>, dot: Dot) {
        self.status = text.into();
        self.dot = dot;
        self.redraw();
    }

    pub fn toast(&mut self, text: impl Into<String>, err: bool) {
        if let Some(h) = &mut self.home {
            h.note = Some(text.into());
            return self.redraw();
        }
        let until = Instant::now() + Duration::from_millis(if err { 4500 } else { 1600 });
        self.toast = Some(Toast { text: text.into(), err, until });
        self.redraw();
    }

    fn set_placeholder(&mut self, text: impl Into<String>) {
        if !self.show_phone {
            self.placeholder = Some(text.into());
        }
        self.redraw();
    }

    fn conn<'a>(&self, sh: &'a Shared) -> Option<&'a MacConn> {
        self.mac.as_deref().and_then(|k| sh.conns.get(k))
    }

    fn online(&self, sh: &Shared) -> bool {
        self.conn(sh).is_some_and(|c| c.state == Mac::Online)
    }

    // The Mac's HTTP client and config, for calls to it.
    fn http(&self, sh: &Shared) -> Option<(reqwest::Client, Config)> {
        self.conn(sh).map(|c| (c.client.clone(), c.cfg.clone()))
    }

    pub fn device_name(&self, sh: &Shared) -> String {
        self.udid.as_ref().and_then(|u| self.conn(sh)?.devices.iter().find(|d| &d.udid == u)).map(|d| d.name.clone()).unwrap_or_else(|| "simulator".into())
    }

    fn update_title(&self, sh: &Shared) {
        self.window.set_title(&match &self.udid {
            Some(_) if self.home.is_none() => format!("{} — iosway", self.device_name(sh)),
            _ => "iosway".to_string(),
        });
        self.redraw();
    }

    pub fn apply_theme(&mut self) {
        self.theme = Theme::new(super::is_dark(&self.window));
        ui::theme(self.egui.egui_ctx(), self.theme.dark);
        #[cfg(windows)]
        platform::title_bar(&self.window, self.theme.bar, self.theme.text);
        self.redraw();
    }

    pub fn bring_to_front(&mut self) {
        self.last_active = SystemTime::now();
        self.window.set_minimized(false);
        self.window.focus_window();
    }

    fn sync_input(&mut self, sh: &Shared) {
        self.input.online = self.online(sh);
    }

    // ---- painting --------------------------------------------------------------

    pub fn paint(&mut self, gpu: &mut Gpu, sh: &Shared) {
        let fresh = self.slot.lock().unwrap().take();
        if let Some((gen, frame)) = fresh {
            if gen == self.gen {
                gpu.upload(&mut self.surface, &frame);
                self.stats.presented.fetch_add(1, Ordering::Relaxed);
            }
        }
        if !self.show_phone || self.home.is_some() {
            gpu.forget_picture(&mut self.surface);
        }
        if self.home.is_some() {
            let (frame, _, _, action) = self.run_egui(sh, egui::Rect::NOTHING);
            gpu.render(&mut self.surface, &Scene::new(self.theme.bg), frame);
            if let Some(action) = action {
                sh.out(Out::Home { win: self.id, action });
            }
            return;
        }
        let (w, h) = self.size();
        let (t, s) = (self.theme, self.scale);
        gpu.fonts.scale = s;
        let mut sc = Scene::new(t.bg);
        let v = self.video_area();
        let toast = self.toast.as_ref().map(|t| (t.text.as_str(), t.err));
        chrome::picture(
            &mut sc,
            &mut gpu.fonts,
            &t,
            s,
            v,
            &self.input.layout,
            &chrome::Picture {
                show_phone: self.show_phone,
                placeholder: self.placeholder.as_deref(),
                banner: self.banner.as_deref(),
                toast,
                touch: self.input.touch,
                offline: self.offline,
            },
        );
        let (name, runtime) = match self.udid.as_ref().and_then(|u| self.devices.iter().find(|d| &d.udid == u)) {
            Some(d) => (d.name.clone(), d.runtime.clone()),
            None => ("Choose a simulator".into(), String::new()),
        };
        let dot = match self.dot {
            Dot::Live => t.ok,
            Dot::Err => t.danger,
            Dot::Idle => t.muted,
        };
        let recording = self.recording.map(|at| {
            let secs = at.elapsed().as_secs();
            format!("REC {}:{:02}", secs / 60, secs % 60)
        });
        let blocked = self.popup();
        chrome::bars(
            &mut sc,
            &mut gpu.fonts,
            &t,
            s,
            w,
            h,
            &chrome::Bars {
                picker: (&name, &runtime),
                hover: if blocked { None } else { self.hover },
                pressed: if self.menu { Some(Hit::Picker) } else { self.pressed },
                recording,
                status: &self.status,
                dot,
                mode: &self.mode_label,
                fps: &self.fps_label,
            },
        );
        let (macs, picker, buttons) = chrome::toolbar(w, s);
        if let Some(hit) = self.hover.filter(|_| !blocked && self.pressed.is_none() && self.hover_since.elapsed() >= TOOLTIP_AFTER) {
            let under = match hit {
                Hit::Macs => macs,
                Hit::Picker => picker,
                _ => chrome::BUTTONS.iter().position(|b| *b == hit).map(|i| buttons[i]).unwrap_or(picker),
            };
            chrome::tooltip(&mut sc, &mut gpu.fonts, &t, s, &chrome::tooltip_text(hit), under, w);
        }
        let (frame, picked, answer, _) = self.run_egui(sh, egui::Rect::from_min_max(egui::pos2(picker.left / s, picker.top / s), egui::pos2(picker.right / s, picker.bottom / s)));
        gpu.render(&mut self.surface, &sc, frame);
        if let Some(udid) = picked {
            self.pick(sh, udid);
        }
        if let Some(a) = answer {
            self.answer(sh, a);
        }
    }

    // One egui frame: the home screen, or the menu under `picker` (in points) and the question, if open.
    fn run_egui(&mut self, sh: &Shared, picker: egui::Rect) -> (EguiFrame, Option<String>, Option<Answer>, Option<HomeAction>) {
        let ctx = self.egui.egui_ctx().clone();
        let was_open = self.popup();
        let input = self.egui.take_egui_input(&self.window);
        let items = if self.menu { self.menu_items() } else { Vec::new() };
        let (mut picked, mut answer, mut action, mut expo) = (None, None, None, None);
        let empty = iosway_core::macs::MacList { paired: Vec::new(), nearby: Vec::new(), before: Vec::new() };
        let device = self.device_name(sh);
        let out = ctx.run_pass(input, |ctx| {
            if let Some(h) = &mut self.home {
                h.loading = sh.macs.is_none();
                action = home::home(ctx, h, sh.macs.as_ref().unwrap_or(&empty));
            }
            if self.menu {
                picked = ui::device_menu(ctx, picker, &items, self.udid.as_deref());
            }
            if self.ask.is_some() {
                answer = ui::ask(ctx, &self.ask_names.0, &self.ask_names.1);
            }
            if let (Some(m), None) = (&self.expo, &self.home) {
                expo = ui::expo_prompt(ctx, &m.root, &device);
            }
        });
        if let Some(run) = expo {
            if let Some(metro) = self.expo.take() {
                sh.out(Out::Expo { win: self.id, metro, run });
            }
        }
        self.egui.handle_platform_output(&self.window, out.platform_output);
        // egui asks for another frame while it animates (and to draw a new area
        // after sizing it); with nothing open there's nothing to animate.
        // A popup answered in this pass is still in the frame just drawn: draw once more without it.
        if was_open && !self.popup() {
            self.redraw();
        }
        if self.popup() && out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.repaint_delay.is_zero()) {
            self.redraw();
        }
        let jobs = ctx.tessellate(out.shapes, out.pixels_per_point);
        (EguiFrame { jobs, textures: out.textures_delta, pixels_per_point: out.pixels_per_point }, picked, answer, action)
    }

    pub fn resized(&mut self, gpu: &Gpu, size: PhysicalSize<u32>) {
        gpu.resize(&mut self.surface, size.width, size.height);
        self.relayout();
        self.redraw();
    }

    // ---- the device menu and the question --------------------------------------

    fn menu_items(&self) -> Vec<ui::MenuItem> {
        self.devices
            .iter()
            .map(|d| ui::MenuItem {
                udid: d.udid.clone(),
                name: d.name.clone(),
                note: if d.taken {
                    " · open in another window"
                } else if d.booted && self.udid.as_ref() != Some(&d.udid) {
                    " · running"
                } else {
                    ""
                },
                runtime: d.runtime.clone(),
            })
            .collect()
    }

    fn set_menu(&mut self, open: bool) {
        self.menu = open;
        self.redraw();
    }

    // A device picked in the menu.
    fn pick(&mut self, sh: &Shared, udid: String) {
        self.set_menu(false);
        if self.udid.as_ref() != Some(&udid) {
            sh.out(Out::Choose { win: self.id, udid });
        }
    }

    pub fn open_ask(&mut self, sh: &Shared, udid: String) {
        let new = self.conn(sh).and_then(|c| c.devices.iter().find(|d| d.udid == udid)).map(|d| d.name.clone()).unwrap_or_default();
        self.ask_names = (self.device_name(sh), new);
        self.ask = Some(udid);
        self.set_menu(false);
    }

    // Free to ask about a Metro: it shows a simulator and nothing else is open.
    pub fn can_prompt(&self) -> bool {
        self.udid.is_some() && !self.popup()
    }

    pub fn expo_prompt(&mut self, m: iosway_core::metro::FoundMetro) {
        self.expo = Some(m);
        self.redraw();
    }

    fn answer(&mut self, sh: &Shared, a: Answer) {
        let choice = match a {
            Answer::ThisWindow => Choice::ThisWindow,
            Answer::NewWindow => Choice::NewWindow,
            Answer::Cancel => Choice::Cancel,
        };
        if let Some(udid) = self.ask.take() {
            sh.out(Out::Answer { win: self.id, udid, choice });
        }
        self.redraw();
    }

    // ---- connection state --------------------------------------------------------

    pub fn on_mac_online(&mut self, sh: &Shared, was: Mac) {
        self.banner = None;
        self.offline = false;
        if was == Mac::Offline {
            self.toast("Reconnected to the Mac", false);
        }
        self.sync_input(sh);
        self.redraw();
    }

    pub fn on_mac_lost(&mut self, sh: &Shared, refused: bool, msg: &str) {
        self.stop_streams();
        let calls = self.input.cancel();
        self.run_calls(sh, calls);
        self.input.online = false;
        self.offline = true;
        self.banner = Some(if refused { msg.to_string() } else { format!("{msg} Reconnecting…") });
        self.set_status(if refused { "Not allowed by the Mac" } else { "Mac disconnected · reconnecting…" }, Dot::Err);
        if self.recording.is_some() {
            self.recording = None;
            self.toast("Recording stopped: the Mac disconnected", true);
        }
        if !self.input.has_picture {
            self.set_placeholder(if refused { msg.to_string() } else { "Waiting for the Mac…".into() });
        }
    }

    pub fn on_devices_error(&mut self, e: &str) {
        self.set_placeholder(e.to_string());
        self.set_status(format!("Couldn't list simulators: {e}"), Dot::Err);
    }

    pub fn fill_picker(&mut self, sh: &Shared, taken: &[String]) {
        self.devices = self
            .conn(sh)
            .map_or(&[][..], |c| &c.devices)
            .iter()
            .map(|d| PickerItem { udid: d.udid.clone(), name: d.name.clone(), runtime: d.runtime.clone(), booted: d.state == "Booted", taken: taken.contains(&d.udid) })
            .collect();
        self.redraw();
    }

    pub fn on_devices(&mut self, sh: &Shared, taken: &[String]) {
        self.fill_picker(sh, taken);
        if self.home.is_some() {
            return;
        }
        let Some(conn) = self.conn(sh) else { return };
        let free = |d: &&net::Device| !taken.contains(&d.udid);
        let keep = self.udid.clone().filter(|u| conn.devices.iter().any(|d| &d.udid == u));
        let pick = keep
            .or_else(|| self.want.as_deref().and_then(|q| conn.match_device(q)).filter(|d| !taken.contains(&d.udid)).map(|d| d.udid))
            .or_else(|| conn.devices.iter().filter(free).find(|d| d.state == "Booted").map(|d| d.udid.clone()))
            .or_else(|| conn.devices.iter().filter(free).find(|d| d.name.starts_with("iPhone")).map(|d| d.udid.clone()))
            .or_else(|| conn.devices.iter().find(free).map(|d| d.udid.clone()));
        let none_left = conn.devices.is_empty();
        self.want = None;
        match pick {
            Some(udid) => {
                let restart = std::mem::take(&mut self.restart_on_refresh);
                if self.udid.as_deref() != Some(udid.as_str()) {
                    self.connect(sh, udid);
                } else if restart || !self.stream_active() {
                    self.live = None;
                    self.fallback = None;
                    self.live_retry = None;
                    self.start_live(sh);
                }
                self.update_title(sh);
            }
            None => {
                let msg = if none_left { "No iOS simulators on the Mac." } else { "Every simulator is already open in another window." };
                self.set_placeholder(msg);
                self.set_status("No simulator for this window", Dot::Err);
            }
        }
    }

    fn stream_active(&self) -> bool {
        match self.input.mode {
            Mode::Live => self.live.is_some(),
            Mode::Fallback => self.fallback.is_some(),
            Mode::None => false,
        }
    }

    pub fn refresh(&mut self, quality: Option<&str>) {
        if let Some(q) = quality {
            if q != self.quality {
                self.quality = q.to_string();
                self.restart_on_refresh = true;
            }
        }
        if self.input.mode == Mode::Fallback {
            self.restart_on_refresh = true;
        }
        self.redraw();
    }

    fn stop_streams(&mut self) {
        self.live = None;
        self.fallback = None;
        self.live_retry = None;
    }

    // Stops showing the device (the Mac changed, or the window goes home). The
    // device is wanted back, so the same Mac with a new address or token
    // reopens it; another Mac's devices don't match it.
    pub fn forget_device(&mut self, sh: &Shared) {
        self.finish_recording(sh);
        self.stop_streams();
        let calls = self.input.cancel();
        self.run_calls(sh, calls);
        self.want = self.udid.take().or(self.want.take());
        self.gen = sh.next_gen();
        let _ = self.video_tx.send(VideoCmd::Reset { gen: self.gen });
        self.input.frame = (0, 0);
        self.input.has_picture = false;
        self.input.points = None;
        self.input.mode = Mode::None;
        self.landscape = None;
        self.show_phone = false;
        self.banner = None;
        self.offline = false;
        self.placeholder = Some("Connecting to the Mac…".into());
        self.mode_label.clear();
        self.fps_label.clear();
        self.set_status("Connecting to the Mac…", Dot::Idle);
        self.update_title(sh);
    }

    // The "Macs" button: this window shows the home screen; the Mac's
    // connection stays while another window uses it.
    pub fn go_home(&mut self, sh: &Shared) {
        self.forget_device(sh);
        self.mac = None;
        self.menu = false;
        self.ask = None;
        (self.hover, self.pressed) = (None, None);
        self.home = Some(HomeState::new(sh.config_error.clone()));
        self.update_title(sh);
        sh.out(Out::DeviceChanged);
        sh.out(Out::Home { win: self.id, action: HomeAction::Refresh });
    }

    // A Mac was opened from the home screen: back to the simulator view's size.
    pub fn leave_home(&mut self) {
        if self.home.take().is_none() {
            return;
        }
        self.fitted = None;
        place(&self.window);
        self.relayout();
        self.redraw();
    }

    pub fn replace_with(&mut self, sh: &Shared, udid: String) {
        if let Some(old) = self.udid.clone().filter(|o| *o != udid) {
            let name = self.device_name(sh);
            let (http, ui, win) = (self.http(sh), sh.ui.clone(), self.id);
            sh.rt.spawn(async move {
                let Some((client, cfg)) = http else { return };
                if let Err(e) = net::post_json(&client, &cfg, "/sim", json!({ "action": "shutdown", "device": old })).await {
                    ui.toast(Some(win), format!("Couldn't shut down {name}: {e}"), true);
                }
            });
        }
        self.connect(sh, udid);
        self.update_title(sh);
    }

    fn connect(&mut self, sh: &Shared, udid: String) {
        self.stop_streams();
        let calls = self.input.cancel();
        self.run_calls(sh, calls);
        self.finish_recording(sh);
        self.udid = Some(udid);
        self.pasteboard_seen = None;
        self.pull_pasteboard(sh, false);
        self.gen = sh.next_gen();
        let _ = self.video_tx.send(VideoCmd::Reset { gen: self.gen });
        self.input.frame = (0, 0);
        self.input.has_picture = false;
        self.input.points = None;
        self.landscape = None;
        let name = self.device_name(sh);
        self.show_phone = false;
        self.is_pad = name.starts_with("iPad");
        self.placeholder = Some(format!("Connecting to {name}…"));
        self.relayout();
        self.update_title(sh);
        sh.out(Out::DeviceChanged);
        self.start_live(sh);
    }

    fn start_live(&mut self, sh: &Shared) {
        let (Some(udid), Some((_, cfg))) = (self.udid.clone(), self.http(sh)) else { return };
        self.fallback = None;
        self.input.mode = Mode::Live;
        self.mode_label = "Live".into();
        self.live_opened = false;
        self.live_fatal = None;
        self.live = Some(net::spawn_live(sh.rt.handle(), cfg, udid, self.quality.clone(), self.gen, sh.ui.clone(), self.video_tx.clone()));
        if !self.input.has_picture {
            self.set_status(format!("Connecting to {}…", self.device_name(sh)), Dot::Idle);
        }
    }

    fn start_fallback(&mut self, sh: &Shared, reason: &str) {
        let (Some(udid), Some((client, cfg))) = (self.udid.clone(), self.http(sh)) else { return };
        self.live = None;
        self.input.mode = Mode::Fallback;
        self.mode_label = "Fallback".into();
        self.fallback = Some(net::spawn_fallback(sh.rt.handle(), cfg, client, udid, self.gen, sh.ui.clone(), self.video_tx.clone()));
        self.set_status(format!("{} · fallback view ({reason})", self.device_name(sh)), Dot::Idle);
    }

    fn send_live(&self, v: Value) {
        if let Some(l) = &self.live {
            l.send(&v);
        }
    }

    // Returns the reason if the Mac refused this computer.
    pub fn on_live(&mut self, sh: &Shared, ev: LiveEvent) -> Option<String> {
        if self.input.mode != Mode::Live {
            return None;
        }
        match ev {
            LiveEvent::Opened => self.live_opened = true,
            LiveEvent::Text(v) => {
                let msg = v["msg"].as_str().unwrap_or_default().to_string();
                match v["t"].as_str().unwrap_or_default() {
                    "info" => {
                        let (w, h) = (v["points"]["w"].as_f64().unwrap_or(0.0), v["points"]["h"].as_f64().unwrap_or(0.0));
                        self.input.points = (w > 0.0 && h > 0.0).then_some((w, h));
                        if !self.input.has_picture {
                            self.set_status(format!("{} · waiting for the screen", self.device_name(sh)), Dot::Live);
                        }
                    }
                    "status" => {
                        if !self.input.has_picture {
                            self.set_placeholder(msg.clone());
                        }
                        self.set_status(msg, Dot::Idle);
                    }
                    "warn" => {
                        if self.input.has_picture {
                            self.toast(msg, false);
                        } else {
                            self.set_placeholder(msg);
                        }
                    }
                    "error" => self.toast(msg, true),
                    "fatal" => self.live_fatal = Some(msg),
                    _ => {}
                }
            }
            LiveEvent::Closed { code, reason } => {
                self.live = None;
                if code == 4003 {
                    return Some(reason);
                }
                if code == 4000 || !self.online(sh) {
                    self.set_status("Mac disconnected · reconnecting…", Dot::Err);
                    self.live_retry = Some(Instant::now() + Duration::from_millis(2000));
                } else if self.live_fatal.is_some() || !self.live_opened {
                    let why = self.live_fatal.clone().unwrap_or_else(|| "Live view unavailable.".into());
                    self.toast(format!("{why} Using the slower fallback view."), true);
                    self.start_fallback(sh, &why);
                } else {
                    self.set_status("Reconnecting…", Dot::Err);
                    self.live_retry = Some(Instant::now() + Duration::from_millis(1500));
                }
            }
        }
        None
    }

    pub fn on_fallback_error(&mut self, sh: &Shared, msg: &str) {
        if self.input.mode == Mode::Fallback && self.online(sh) {
            self.set_status(format!("Disconnected: {msg}. Retrying…"), Dot::Err);
        }
    }

    pub fn on_video(&mut self, sh: &Shared, v: VideoEvent) {
        match v {
            VideoEvent::FrameSize { gen, width, height } if gen == self.gen => {
                if (width, height) != self.input.frame {
                    self.input.frame = (width, height);
                    self.relayout();
                    self.fit_window();
                    let landscape = width > height;
                    if self.landscape != Some(landscape) {
                        self.landscape = Some(landscape);
                        if self.input.mode == Mode::Live {
                            self.send_live(json!({ "t": "orientation", "landscape": landscape }));
                        }
                    }
                }
            }
            VideoEvent::FirstFrame { gen } if gen == self.gen => {
                self.input.has_picture = true;
                self.input.online = self.online(sh);
                self.show_phone = true;
                self.placeholder = None;
                let name = self.device_name(sh);
                if self.input.mode == Mode::Live {
                    self.set_status(name, Dot::Live);
                } else {
                    self.set_status(format!("{name} · fallback view"), Dot::Live);
                }
            }
            VideoEvent::DecodeFailed { gen, msg } if gen == self.gen && self.input.mode == Mode::Live => {
                let why = format!("This computer couldn't decode the video ({msg}).");
                self.toast(format!("{why} Using the slower fallback view."), true);
                self.start_fallback(sh, &why);
            }
            VideoEvent::InitFailed(msg) => {
                self.set_placeholder(format!("Couldn't start video on this computer: {msg}"));
                self.set_status("Video unavailable", Dot::Err);
            }
            _ => {}
        }
    }

    // ---- timed work --------------------------------------------------------------

    pub fn next_deadline(&self) -> Option<Instant> {
        let tooltip = self.hover.filter(|_| self.hover_since.elapsed() < TOOLTIP_AFTER).map(|_| self.hover_since + TOOLTIP_AFTER);
        [self.input.next_deadline(), self.toast.as_ref().map(|t| t.until), tooltip, self.live_retry, Some(self.stats_due)].into_iter().flatten().min()
    }

    pub fn tick(&mut self, sh: &Shared, now: Instant) {
        self.input.online = self.online(sh);
        let calls = self.input.tick(now);
        self.run_calls(sh, calls);
        if self.toast.as_ref().is_some_and(|t| t.until <= now) {
            self.toast = None;
            self.redraw();
        }
        if self.hover.is_some() && self.hover_since + TOOLTIP_AFTER <= now && self.hover_since + TOOLTIP_AFTER + Duration::from_millis(100) > now {
            self.redraw();
        }
        if self.live_retry.is_some_and(|t| t <= now) {
            self.live_retry = None;
            if self.input.mode == Mode::Live && self.online(sh) && self.live.is_none() {
                self.start_live(sh);
            }
        }
        if self.stats_due <= now {
            self.stats_due = now + Duration::from_secs(1);
            let fps = self.stats.presented.swap(0, Ordering::Relaxed);
            let ms = self.stats.decode_us.load(Ordering::Relaxed) as f32 / 1000.0;
            let label = if !self.input.has_picture || !self.online(sh) {
                String::new()
            } else if self.input.mode == Mode::Live {
                format!("{fps} fps · {ms:.1} ms")
            } else {
                format!("{fps} fps")
            };
            if label != self.fps_label || self.recording.is_some() {
                self.fps_label = label;
                self.redraw();
            }
        }
    }

    // ---- input -------------------------------------------------------------------

    fn run_calls(&mut self, sh: &Shared, calls: Vec<HostCall>) {
        for c in calls {
            match c {
                HostCall::Live(v) => self.send_live(v),
                HostCall::Input(v) => self.fallback_input(sh, v),
                HostCall::Toast(t, err) => self.toast(t, err),
                HostCall::Screenshot => self.screenshot(sh),
                HostCall::Paste => self.paste(sh),
                HostCall::PullPasteboard => self.pull_pasteboard(sh, true),
            }
        }
        if self.input.touch.is_some() || self.on_video {
            self.redraw();
        }
    }

    fn feed(&mut self, sh: &Shared, ev: InputEvent) {
        self.input.online = self.online(sh);
        let calls = self.input.handle(ev);
        self.run_calls(sh, calls);
    }

    fn fallback_input(&self, sh: &Shared, mut ev: Value) {
        if let (Some(u), Some(c)) = (&self.udid, self.conn(sh)) {
            ev["device"] = json!(u);
            let _ = c.input_tx.send(ev);
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let (w, _) = self.size();
        let (macs, picker, buttons) = chrome::toolbar(w, self.scale);
        if macs.contains(x, y) {
            return Some(Hit::Macs);
        }
        if picker.contains(x, y) {
            return Some(Hit::Picker);
        }
        chrome::BUTTONS.iter().zip(buttons).find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn activate(&mut self, sh: &Shared, hit: Hit) {
        match hit {
            Hit::Macs => self.go_home(sh),
            Hit::Picker => self.set_menu(true),
            Hit::Home => {
                let mut out = Vec::new();
                self.input.online = self.online(sh);
                self.input.press_button("HOME", &mut out);
                self.run_calls(sh, out);
            }
            Hit::Rotate => self.rotate(sh, "left"),
            Hit::Dark => self.toggle_appearance(sh),
            Hit::Shot => self.screenshot(sh),
            Hit::Record => self.toggle_recording(sh),
        }
    }

    // Returns true when the window should close.
    pub fn on_event(&mut self, sh: &Shared, gpu: &mut Gpu, ev: WindowEvent) -> bool {
        let r = self.egui.on_window_event(&self.window, &ev);
        // Only the menu and the question are egui's, so nothing to redraw without them.
        // egui says "repaint" for a redraw too: that one is being drawn now (redrawing again would never stop).
        if r.repaint && self.popup() && !matches!(ev, WindowEvent::RedrawRequested) {
            self.redraw();
        }
        if r.consumed {
            return false;
        }
        match ev {
            WindowEvent::Resized(size) => self.resized(gpu, size),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                self.relayout();
                self.redraw();
            }
            WindowEvent::ThemeChanged(_) => self.apply_theme(),
            WindowEvent::Focused(true) => {
                self.last_active = SystemTime::now();
                sh.out(Out::Activated);
            }
            WindowEvent::Focused(false) => {
                // Leaving for another app: bring along anything copied in iOS.
                self.pull_pasteboard(sh, false);
            }
            WindowEvent::RedrawRequested => self.paint(gpu, sh),
            WindowEvent::ModifiersChanged(m) => {
                let st = m.state();
                self.mods = Mods { shift: st.shift_key(), alt: st.alt_key(), primary: if cfg!(target_os = "macos") { st.super_key() } else { st.control_key() } };
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => self.pointer_moved(sh, x as f32, y as f32),
            WindowEvent::CursorLeft { .. } => {
                if self.hover.take().is_some() {
                    self.redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse(sh, state, button),
            WindowEvent::MouseWheel { delta, .. } => {
                let s = self.scale;
                let (dx, dy) = match delta {
                    // One notch is about 100 px of scrolling, as in the browser.
                    MouseScrollDelta::LineDelta(x, y) => (-x * 100.0 * s, -y * 100.0 * s),
                    MouseScrollDelta::PixelDelta(p) => (-p.x as f32, -p.y as f32),
                };
                if !self.popup() {
                    let v = self.video_area();
                    let (x, y) = (self.cursor.0 - v.left, self.cursor.1 - v.top);
                    self.feed(sh, InputEvent::Wheel { x, y, dx, dy });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => return self.key(sh, event),
            _ => {}
        }
        false
    }

    // The menu, a question or the home screen is up: pointer and keys are egui's.
    fn popup(&self) -> bool {
        self.menu || self.ask.is_some() || self.home.is_some() || self.expo.is_some()
    }

    fn pointer_moved(&mut self, sh: &Shared, x: f32, y: f32) {
        self.cursor = (x, y);
        if self.popup() {
            return;
        }
        if self.on_video {
            let v = self.video_area();
            self.feed(sh, InputEvent::PointerMove { x: x - v.left, y: y - v.top });
            return;
        }
        let hover = self.hit(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.hover_since = Instant::now();
            self.redraw();
        }
    }

    fn mouse(&mut self, sh: &Shared, state: ElementState, button: MouseButton) {
        let (x, y) = self.cursor;
        let down = state == ElementState::Pressed;
        if self.popup() {
            // A press outside the menu closes it. egui's own "consumed" lags a
            // frame behind the pointer, so ask egui what's under it now.
            let s = self.scale;
            if self.menu && down && self.egui.egui_ctx().layer_id_at(egui::pos2(x / s, y / s)).is_none() {
                self.set_menu(false);
            }
            return;
        }
        if button == MouseButton::Right {
            if down && self.hit(x, y) == Some(Hit::Rotate) {
                self.rotate(sh, "right");
            }
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        if down {
            let hit = self.hit(x, y);
            if hit.is_some() {
                self.pressed = hit;
                self.redraw();
                return;
            }
            let v = self.video_area();
            if v.contains(x, y) {
                self.on_video = true;
                self.feed(sh, InputEvent::PointerDown { x: x - v.left, y: y - v.top });
            } else if y < v.top {
                // The empty part of the toolbar moves the window, like a title bar.
                let _ = self.window.drag_window();
            }
        } else {
            if let Some(p) = self.pressed.take() {
                if self.hit(x, y) == Some(p) {
                    self.activate(sh, p);
                }
                self.redraw();
            }
            if std::mem::take(&mut self.on_video) {
                let v = self.video_area();
                self.feed(sh, InputEvent::PointerUp { x: x - v.left, y: y - v.top });
                self.redraw();
            }
        }
    }

    fn key(&mut self, sh: &Shared, ev: KeyEvent) -> bool {
        let PhysicalKey::Code(code) = ev.physical_key else { return false };
        let down = ev.state == ElementState::Pressed;
        // ⌘W closes the window on a Mac, as everywhere there (Windows has Alt+F4).
        if cfg!(target_os = "macos") && down && self.mods.primary && !self.mods.shift && code == KeyCode::KeyW {
            return true;
        }
        if self.popup() {
            // The question answers its own keys (ui::ask); Escape closes the menu.
            if self.menu && down && code == KeyCode::Escape {
                self.set_menu(false);
            }
            return false;
        }
        if let Some(hid) = crate::keys::hid_from_winit(code) {
            self.feed(sh, InputEvent::Key { hid, down, mods: self.mods });
        }
        if down && !self.mods.primary && !self.mods.alt {
            if let Some(t) = ev.text.filter(|t| !t.is_empty()) {
                self.feed(sh, InputEvent::Text(t.to_string()));
            }
        }
        false
    }

    // ---- actions on the Mac ------------------------------------------------------

    fn toggle_appearance(&mut self, sh: &Shared) {
        let (Some(udid), Some((client, cfg))) = (self.udid.clone(), self.http(sh)) else { return };
        self.sim_dark = !self.sim_dark;
        let action = if self.sim_dark { "dark" } else { "light" };
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            match net::post_json(&client, &cfg, "/sim", json!({ "action": action, "device": udid })).await {
                Ok(()) => ui.toast(Some(win), if action == "dark" { "Dark mode" } else { "Light mode" }, false),
                Err(e) => ui.toast(Some(win), e, true),
            }
        });
    }

    fn screenshot(&mut self, sh: &Shared) {
        let Some(udid) = self.udid.clone() else { return };
        let file = platform::downloads_dir().join(format!("Simulator {}.png", platform::timestamp()));
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            let r = net::get_screenshot(&client, &cfg, &udid).await.and_then(|png| std::fs::write(&file, png).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(win), "Screenshot saved to Downloads", false),
                Err(e) => ui.toast(Some(win), format!("Screenshot failed: {e}"), true),
            }
        });
    }

    // Primary+V: puts this computer's clipboard on the simulator's pasteboard and
    // presses ⌘V; in fallback mode, or against an old host, the text is typed.
    fn paste(&mut self, sh: &Shared) {
        let Some(text) = platform::clipboard().filter(|t| !t.is_empty()) else {
            return self.toast("The clipboard has no text", false);
        };
        let live = self.live.as_ref().filter(|_| self.input.mode == Mode::Live).map(|l| l.tx.clone());
        let (Some(udid), Some(tx)) = (self.udid.clone(), live) else {
            let text: String = text.chars().take(2000).collect();
            return self.fallback_input(sh, json!({ "kind": "text", "text": text }));
        };
        self.pasteboard_seen = Some(text.clone());
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            let msg = match net::set_pasteboard(&client, &cfg, &udid, &text).await {
                Ok(()) => json!({ "t": "key", "code": 25, "shift": false, "meta": true, "alt": false }),
                Err(e) => return ui.toast(Some(win), format!("Paste failed: {e}"), true),
            };
            let _ = tx.send(msg.to_string());
        });
    }

    fn pull_pasteboard(&self, sh: &Shared, copied: bool) {
        let Some(udid) = self.udid.clone().filter(|_| self.online(sh)) else { return };
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            match net::get_pasteboard(&client, &cfg, &udid).await {
                Ok(text) => ui.send(UiEvent::Pasteboard { win, text, copied }),
                Err(e) if copied => ui.toast(Some(win), format!("Couldn't read the iOS clipboard: {e}"), true),
                Err(_) => {}
            }
        });
    }

    pub fn on_pasteboard(&mut self, text: String, copied: bool) {
        let first = self.pasteboard_seen.is_none();
        let changed = self.pasteboard_seen.as_deref() != Some(text.as_str());
        self.pasteboard_seen = Some(text.clone());
        if text.is_empty() || !(copied || (changed && !first)) {
            return;
        }
        if platform::set_clipboard(&text) {
            if copied {
                self.toast("Copied to the clipboard", false);
            }
        } else {
            self.toast("Couldn't put the iOS copy on the clipboard", true);
        }
    }

    fn rotate(&mut self, sh: &Shared, dir: &'static str) {
        let Some(udid) = self.udid.clone() else { return };
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            if let Err(e) = net::post_json(&client, &cfg, "/sim", json!({ "action": format!("rotate-{dir}"), "device": udid })).await {
                ui.toast(Some(win), e, true);
            }
        });
    }

    fn toggle_recording(&mut self, sh: &Shared) {
        if self.recording.is_some() {
            return self.finish_recording(sh);
        }
        let (Some(udid), Some((client, cfg))) = (self.udid.clone(), self.http(sh)) else { return };
        self.recording = Some(Instant::now());
        self.redraw();
        let (ui, win) = (sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            if let Err(e) = net::record(&client, &cfg, &udid, true).await {
                ui.send(UiEvent::RecordingEnded { win });
                ui.toast(Some(win), format!("Couldn't start recording: {e}"), true);
            }
        });
    }

    // Stops a running recording and saves it to Downloads (also when the window
    // switches device or closes, and before the app quits).
    pub fn finish_recording(&mut self, sh: &Shared) {
        let (Some(_), Some(udid)) = (self.recording.take(), self.udid.clone()) else { return };
        self.redraw();
        self.toast("Saving the recording…", false);
        let file = platform::downloads_dir().join(format!("Simulator Recording {}.mp4", platform::timestamp()));
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, win) = (sh.ui.clone(), self.id);
        let task = sh.rt.spawn(async move {
            let r = net::record(&client, &cfg, &udid, false).await.and_then(|mp4| std::fs::write(&file, mp4.unwrap_or_default()).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(win), "Recording saved to Downloads", false),
                Err(e) => ui.toast(Some(win), format!("Recording failed: {e}"), true),
            }
        });
        sh.saves.borrow_mut().push(task);
    }

    // Debug builds: IOSWAY_VIEW_SCRIPT drives the window through the same path
    // the OS events take (egui first; coordinates in points from the window's
    // top left), for checking the window where nothing can click it. Steps:
    // move X Y, down, up, tap X Y, type TEXT, key HID [cmd] [shift] [alt];
    // menu (opens the device menu), pick N (its Nth row, from 1; the menu
    // needn't be open), answer this|new|cancel (the question), which call
    // what the egui answers call; home screen: macs (the Macs button), open
    // NAME (a paired Mac), pair HOST PORT (the code box for that address),
    // code DIGITS (typed into the code box); expo run|no (the Expo prompt). A frame is drawn after each step and
    // between tap's move, press and release: egui judges a press by the
    // pointer and layers of the frame before (a question just answered still
    // takes the next press until a frame without it is drawn).
    #[cfg(debug_assertions)]
    pub fn script(&mut self, sh: &Shared, gpu: &mut Gpu, step: &str) {
        let w: Vec<&str> = step.split_whitespace().collect();
        let n = |i: usize| w.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) * self.scale as f64;
        let device_id = winit::event::DeviceId::dummy();
        let moved = |x, y| WindowEvent::CursorMoved { device_id, position: PhysicalPosition::new(x, y) };
        let button = |state| WindowEvent::MouseInput { device_id, state, button: MouseButton::Left };
        match w.first().copied() {
            Some("move") => _ = self.on_event(sh, gpu, moved(n(1), n(2))),
            Some("down") => _ = self.on_event(sh, gpu, button(ElementState::Pressed)),
            Some("up") => _ = self.on_event(sh, gpu, button(ElementState::Released)),
            Some("tap") => {
                for ev in [moved(n(1), n(2)), button(ElementState::Pressed), button(ElementState::Released)] {
                    self.on_event(sh, gpu, ev);
                    self.paint(gpu, sh);
                }
            }
            Some("menu") => self.activate(sh, Hit::Picker),
            Some("macs") => self.activate(sh, Hit::Macs),
            Some("open") => {
                let q = w[1..].join(" ").to_lowercase();
                let found = sh.macs.iter().flat_map(|l| &l.paired).find(|r| home::name(&r.cfg).to_lowercase() == q || iosway_core::config::key(&r.cfg).to_lowercase() == q);
                match found {
                    Some(r) => sh.out(Out::Home { win: self.id, action: HomeAction::Open(iosway_core::config::key(&r.cfg)) }),
                    None => eprintln!("iosway-agent: script: no paired Mac {q:?} on the home screen"),
                }
            }
            Some("pair") => {
                let (host, port) = (w.get(1).copied().unwrap_or_default(), w.get(2).and_then(|p| p.parse().ok()).unwrap_or(7878));
                if let Some(h) = &mut self.home {
                    h.pair_with(host.to_string(), host.to_string(), port);
                }
            }
            Some("code") => self.egui.egui_input_mut().events.push(egui::Event::Text(w[1..].concat())),
            Some("pick") => {
                let row = w.get(1).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                match self.devices.get(row.wrapping_sub(1)).map(|d| d.udid.clone()) {
                    Some(udid) => self.pick(sh, udid),
                    None => eprintln!("iosway-agent: script: no menu row {row} ({} rows)", self.devices.len()),
                }
            }
            Some("answer") if self.ask.is_some() => match w.get(1).copied() {
                Some("this") => self.answer(sh, Answer::ThisWindow),
                Some("new") => self.answer(sh, Answer::NewWindow),
                _ => self.answer(sh, Answer::Cancel),
            },
            Some("expo") => match self.expo.take() {
                Some(metro) => sh.out(Out::Expo { win: self.id, metro, run: w.get(1) == Some(&"run") }),
                None => eprintln!("iosway-agent: script: no Expo prompt in this window"),
            },
            Some("type") => self.feed(sh, InputEvent::Text(w[1..].join(" "))),
            Some("key") => {
                let hid = w.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                let mods = Mods { primary: w.contains(&"cmd"), shift: w.contains(&"shift"), alt: w.contains(&"alt") };
                self.feed(sh, InputEvent::Key { hid, down: true, mods });
                self.feed(sh, InputEvent::Key { hid, down: false, mods });
            }
            _ => eprintln!("iosway-agent: unknown script step {step:?}"),
        }
        self.paint(gpu, sh);
    }

    pub fn recording_ended(&mut self) {
        self.recording = None;
        self.redraw();
    }
}

// A simulator window is 460 x 960 points, a home screen 460 x 600, no taller than 90% of the screen.
fn size_on(m: Option<&winit::monitor::MonitorHandle>, home: bool) -> LogicalSize<f64> {
    let mut size = LogicalSize::new(460.0f64, if home { 600.0 } else { 960.0 });
    if let Some(m) = m {
        let logical = m.size().to_logical::<f64>(m.scale_factor());
        size.height = size.height.min(logical.height * 0.9);
    }
    size
}

// A window turned from the home screen into a simulator view takes that size
// (on Windows, inside the work area).
fn place(window: &Window) {
    let m = window.current_monitor();
    let size = size_on(m.as_ref(), false);
    #[cfg(windows)]
    if let (Some(m), Ok(pos)) = (&m, window.outer_position()) {
        if let Some(work) = super::platform::work_area(m) {
            let (h, (x, y)) = fit(work, m.scale_factor(), (size.width, size.height), Some((pos.x, pos.y)));
            window.set_outer_position(PhysicalPosition::new(x, y));
            let _ = window.request_inner_size(LogicalSize::new(size.width, h));
            return;
        }
    }
    let _ = window.request_inner_size(size);
}

// New windows: the size above, inside the screen, beside `near` if given.
// On Windows, inside the work area too (the taskbar would hide the footer).
pub fn attributes(event_loop: &winit::event_loop::ActiveEventLoop, near: Option<&Window>, home: bool) -> winit::window::WindowAttributes {
    let primary = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next());
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut size = size_on(primary.as_ref(), home);
    let mut at = None;
    if let Some(other) = near {
        if let (Ok(pos), Some(m)) = (other.outer_position(), other.current_monitor()) {
            let w = other.outer_size().width as i32;
            let step = (32.0 * other.scale_factor()) as i32;
            let right = m.position().x + m.size().width as i32;
            let x = if pos.x + 2 * w <= right { pos.x + w } else { pos.x + step };
            at = Some((x, pos.y + if pos.x + 2 * w <= right { 0 } else { step }));
        }
    }
    #[cfg(windows)]
    if let Some(m) = near.and_then(|o| o.current_monitor()).or(primary) {
        if let Some(work) = super::platform::work_area(&m) {
            let (h, pos) = fit(work, m.scale_factor(), (size.width, size.height), at);
            size.height = h;
            at = Some(pos);
        }
    }
    let mut a = Window::default_attributes().with_title("iosway").with_inner_size(size).with_min_inner_size(LogicalSize::new(320.0, 520.0)).with_visible(true);
    if let Some((x, y)) = at {
        a = a.with_position(PhysicalPosition::new(x, y));
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        a = a.with_titlebar_transparent(true).with_fullsize_content_view(true);
    }
    #[cfg(windows)]
    {
        // The exe's icon (resource 1) at the sizes Windows asks for, so the
        // title bar gets the 16 px design rather than a shrunk one.
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON};
        use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
        let icon = |w, h| {
            let size = unsafe { winit::dpi::PhysicalSize::new(GetSystemMetrics(w) as u32, GetSystemMetrics(h) as u32) };
            winit::window::Icon::from_resource(1, Some(size)).ok()
        };
        a = a.with_window_icon(icon(SM_CXSMICON, SM_CYSMICON)).with_taskbar_icon(icon(SM_CXICON, SM_CYICON));
    }
    a
}

// Windows' title bar and borders around the inner size, in points (Windows 11:
// a 31-point caption with a 1-point border; 7-point invisible resize borders
// left, right and below).
// ponytail: fixed, not measured with AdjustWindowRectExForDpi; good while the
// window keeps the standard frame.
#[cfg(any(windows, test))]
const FRAME: (f64, f64) = (16.0, 40.0);

// A window of `inner` points fitted into `work` (physical x, y, width, height)
// at `scale`: its inner height, cut so the frame fits, and its outer top left,
// `at` (or centred) moved so the frame stays inside.
#[cfg(any(windows, test))]
fn fit(work: (i32, i32, i32, i32), scale: f64, inner: (f64, f64), at: Option<(i32, i32)>) -> (f64, (i32, i32)) {
    let (wx, wy, ww, wh) = work;
    let h = inner.1.min(wh as f64 / scale - FRAME.1);
    let (ow, oh) = (((inner.0 + FRAME.0) * scale).ceil() as i32, ((h + FRAME.1) * scale).ceil() as i32);
    let (x, y) = at.unwrap_or((wx + (ww - ow) / 2, wy + (wh - oh) / 2));
    (h, (x.min(wx + ww - ow).max(wx), y.min(wy + wh - oh).max(wy)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Outer frame of `fit`'s result inside `work`.
    fn inside(work: (i32, i32, i32, i32), scale: f64, (h, (x, y)): (f64, (i32, i32))) -> bool {
        let (ow, oh) = (((460.0 + FRAME.0) * scale).ceil() as i32, ((h + FRAME.1) * scale).ceil() as i32);
        x >= work.0 && y >= work.1 && x + ow <= work.0 + work.2 && y + oh <= work.1 + work.3
    }

    #[test]
    fn fit_keeps_the_window_in_the_work_area() {
        // 2560 x 1440 at 125 % with a 48 px taskbar: the full height fits, centred.
        let work = (0, 0, 2560, 1392);
        let r = fit(work, 1.25, (460.0, 960.0), None);
        assert_eq!(r.0, 960.0);
        assert!(inside(work, 1.25, r), "{r:?}");
        // Beside another window low on the screen: moved up, not cut off.
        let r = fit(work, 1.25, (460.0, 960.0), Some((1200, 300)));
        assert!(inside(work, 1.25, r) && r.1 .0 == 1200, "{r:?}");
        // 1920 x 1080 at 150 % (1032 px work area): shorter, still inside.
        let work = (0, 0, 1920, 1032);
        let r = fit(work, 1.5, (460.0, 960.0), None);
        assert!(r.0 < 960.0 && inside(work, 1.5, r), "{r:?}");
        // A second monitor left of the primary, taskbar on top.
        let work = (-1920, 40, 1920, 1040);
        let r = fit(work, 1.0, (460.0, 960.0), Some((-100, 900)));
        assert!(inside(work, 1.0, r), "{r:?}");
    }
}
