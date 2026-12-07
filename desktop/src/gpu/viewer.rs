// A window: the main window (the sessions panel, tabs and output around the
// selected session, or the home screen while a new session is set up) or a
// pop-out (one session, the whole window). It draws the session's toolbar,
// footer, phone frame and picture from the session's state. The window's own
// part is input gestures, hover, layout and size; the stream and the actions
// on the simulator are the session's (gpu/session.rs). Input on the picture
// goes through core::input::ViewerState. Window events reach egui first; what
// egui takes never reaches the simulator.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::Window;

use crate::core::input::{HostCall, InputEvent, Mods, ViewerState};
use crate::core::layout::{Layout, RectF, Theme};
use crate::core::SessionId;

use super::app_ui::{self, SessionRow};
use super::chrome::{self, Hit};
use super::home::{self, HomeAction};
#[cfg(windows)]
use super::platform;
use super::render::{rgba, EguiFrame, Gpu, Scene, Surface};
use super::session::{Dot, Session, Sessions};
use super::ui::{self, MenuItem};
use super::video;
use super::{NewSession, NewStep, Out, Shared};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Main,
    PopOut(SessionId),
}

// What the main window's egui shows, from the app's state (gpu/mod.rs).
pub struct MainUi<'a> {
    pub rows: Vec<SessionRow>,
    pub selected: Option<SessionId>,
    // The home screen, in the central part, while a new session is set up.
    pub new_session: Option<&'a mut NewSession>,
    // The simulator picker, once the new session's Mac lists its simulators.
    pub pick: Option<Pick>,
    pub quitting: bool,
    // Stop asks about this session.
    pub stop: Option<SessionId>,
    // The Metro to ask about (shown when no other question is open).
    pub metro: Option<iosway_core::metro::FoundMetro>,
}

impl MainUi<'_> {
    // A question is open over the main window.
    fn asks(&self) -> bool {
        self.quitting || self.stop.is_some() || self.pick.is_some() || self.metro.is_some()
    }
}

pub struct Pick {
    pub mac: String,
    pub items: Vec<MenuItem>,
    pub default: Option<String>,
}

pub struct View {
    pub id: u32,
    pub window: Arc<Window>,
    surface: Surface,
    input: ViewerState,
    scale: f32,
    theme: Theme,
    pub kind: Kind,
    shows: Option<SessionId>,
    // The (session, seq) of the frame last uploaded, so each frame is uploaded once.
    seen: Option<(SessionId, u64)>,
    // The main window's central part (physical pixels), from its last frame.
    central: RectF,
    // A question is open over the main window (the picker, quitting, Stop).
    modal: bool,
    // A pop-out asks whether to close.
    pub closing: bool,
    // The agents banner for the session shown (app_ui::banner_text), set by
    // the app before each event; None without agents on it.
    pub agents: Option<String>,
    fitted: Option<(f32, bool)>,
    is_pad: bool,
    // Pointer and keyboard state for the chrome.
    cursor: (f32, f32),
    hover: Option<Hit>,
    hover_since: Instant,
    pressed: Option<Hit>,
    on_video: bool,
    mods: Mods,
    egui: egui_winit::State,
}

const TOOLTIP_AFTER: Duration = Duration::from_millis(600);

impl View {
    pub fn new(id: u32, kind: Kind, window: Arc<Window>, surface: Surface) -> View {
        let scale = window.scale_factor() as f32;
        let theme = Theme::new(super::is_dark(&window));
        let mut input = ViewerState::new();
        input.scale = scale;
        let ctx = egui::Context::default();
        ui::theme(&ctx, theme.dark);
        let egui = egui_winit::State::new(ctx, egui::ViewportId::ROOT, &window, Some(scale), None, None);
        let mut v = View {
            id,
            window,
            surface,
            input,
            scale,
            theme,
            kind,
            shows: None,
            seen: None,
            central: RectF::default(),
            modal: false,
            closing: false,
            agents: None,
            fitted: None,
            is_pad: false,
            cursor: (-1.0, -1.0),
            hover: None,
            hover_since: Instant::now(),
            pressed: None,
            on_video: false,
            mods: Mods::default(),
            egui,
        };
        #[cfg(windows)]
        platform::title_bar(&v.window, v.theme.bar, v.theme.text);
        v.relayout();
        v
    }

    pub fn session(&self) -> Option<SessionId> {
        self.shows
    }

    fn size(&self) -> (f32, f32) {
        let s = self.window.inner_size();
        (s.width as f32, s.height as f32)
    }

    // The session's part of the window: the main window's central part, or
    // all of a pop-out below macOS's title strip.
    fn area(&self) -> RectF {
        if self.kind == Kind::Main {
            return self.central;
        }
        let (w, h) = self.size();
        RectF { left: 0.0, top: chrome::TITLEBAR * self.scale, right: w, bottom: h }
    }

    fn video_area(&self) -> RectF {
        chrome::video_area(self.area(), self.scale)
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
    // A pop-out takes the device's shape when the picture's shape changes; the
    // main window keeps its size.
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

    // ---- the session shown ---------------------------------------------------------

    // Copies the session's picture state into the window's input state, before
    // drawing or feeding input; a new picture shape lays out and fits the window.
    fn sync(&mut self, sh: &Shared, s: &Session) {
        self.input.points = s.points;
        self.input.mode = s.mode;
        self.input.has_picture = s.has_picture;
        self.input.online = s.online(sh);
        if self.input.frame != s.frame || self.is_pad != s.is_pad() {
            self.input.frame = s.frame;
            self.is_pad = s.is_pad();
            self.relayout();
            if self.kind != Kind::Main {
                self.fit_window();
            }
        }
    }

    // Shows another session (or none: the main window's home screen): a
    // gesture in progress lets go on the old one, and the new one's kept frame
    // is uploaded at once.
    pub fn show(&mut self, sh: &Shared, sessions: &mut Sessions, shows: Option<SessionId>) {
        match self.session().and_then(|id| sessions.get_mut(id)) {
            Some(old) => {
                let calls = self.input.cancel();
                self.run_calls(sh, old, calls);
                old.unwatch(&self.window);
            }
            None => _ = self.input.cancel(),
        }
        self.shows = shows;
        self.seen = None;
        (self.hover, self.pressed, self.on_video) = (None, None, false);
        self.input.frame = (0, 0);
        if let Some(s) = self.session().and_then(|id| sessions.get(id)) {
            s.watch(self.window.clone());
        }
        self.update_title(sessions);
        self.relayout();
        self.redraw();
    }

    // Lets go of a touch in progress without telling the Mac (it went away).
    pub fn drop_gesture(&mut self) {
        let _ = self.input.cancel();
        self.redraw();
    }

    pub fn update_title(&self, sessions: &Sessions) {
        self.window.set_title(&match self.session().and_then(|id| sessions.get(id)).filter(|_| self.kind != Kind::Main) {
            Some(s) => format!("{} — iosway", s.name),
            None => "iosway".to_string(),
        });
    }

    pub fn apply_theme(&mut self) {
        self.theme = Theme::new(super::is_dark(&self.window));
        ui::theme(self.egui.egui_ctx(), self.theme.dark);
        #[cfg(windows)]
        platform::title_bar(&self.window, self.theme.bar, self.theme.text);
        self.redraw();
    }

    pub fn redraw_now(&self) {
        self.redraw();
    }

    pub fn bring_to_front(&mut self) {
        self.window.set_minimized(false);
        self.window.focus_window();
    }

    // ---- painting --------------------------------------------------------------

    // The main window's egui (panels, home screen, questions) runs first: it
    // says where the session goes. Then the session's chrome and picture in
    // that part, with egui drawn on top.
    pub fn paint(&mut self, gpu: &mut Gpu, sh: &Shared, sess: Option<&Session>, main: Option<&mut MainUi>) {
        let sess = sess.filter(|_| self.session().is_some());
        let empty = std::collections::VecDeque::new();
        let output = sess.map_or(&empty, |s| &s.output).as_slices().0;
        let mac_banner = sess.is_some_and(|s| s.banner.is_some());
        let (frame, central) = self.run_egui(sh, sess.map_or("", |s| s.name.as_str()), output, mac_banner, main);
        if let Some(c) = central.filter(|c| *c != self.central) {
            self.central = c;
            self.relayout();
        }
        let Some(s) = sess else {
            gpu.forget_picture(&mut self.surface);
            gpu.render(&mut self.surface, &Scene::new(self.theme.bg), frame);
            return;
        };
        self.sync(sh, s);
        // The session's newest frame, if this window hasn't drawn it; it's kept
        // for the session's other windows and for when this one shows it again.
        let fresh = {
            let l = s.latest.lock().unwrap();
            if l.gen == s.gen {
                video::fresh(&l, s.id, self.seen)
            } else {
                None
            }
        };
        if let Some((seq, frame)) = fresh {
            gpu.upload(&mut self.surface, &frame);
            self.seen = Some((s.id, seq));
            if s.stats.shown_seq.fetch_max(seq, Ordering::Relaxed) < seq {
                s.stats.presented.fetch_add(1, Ordering::Relaxed);
            }
        }
        if !s.show_phone {
            gpu.forget_picture(&mut self.surface);
        }
        let (w, _) = self.size();
        let (t, sc_s) = (self.theme, self.scale);
        gpu.fonts.scale = sc_s;
        let mut sc = Scene::new(t.bg);
        let area = self.area();
        // macOS's title strip reads as part of a pop-out's toolbar (the main window's panels cover it).
        if self.kind != Kind::Main {
            sc.rect(RectF { left: 0.0, top: 0.0, right: w, bottom: area.top }, rgba(t.bar, 1.0));
        }
        let v = self.video_area();
        let toast = s.toast.as_ref().map(|t| (t.text.as_str(), t.err));
        // Where an agent last acted, fading; frames keep coming while it does.
        let agent_tap = s.points.zip(s.tap_dot(Instant::now())).map(|(points, (at, a))| {
            let (x, y) = chrome::tap_px(self.input.layout.screen, points, at);
            (x, y, a)
        });
        if agent_tap.is_some() {
            self.redraw();
        }
        chrome::picture(
            &mut sc,
            &mut gpu.fonts,
            &t,
            sc_s,
            v,
            &self.input.layout,
            &chrome::Picture { show_phone: s.show_phone, placeholder: s.placeholder.as_deref(), banner: s.banner.as_deref(), toast, touch: self.input.touch, offline: s.offline, agent_tap },
        );
        let dot = match s.dot {
            Dot::Live => t.ok,
            Dot::Err => t.danger,
            Dot::Idle => t.muted,
        };
        let recording = s.recording.map(|at| {
            let secs = at.elapsed().as_secs();
            format!("REC {}:{:02}", secs / 60, secs % 60)
        });
        let blocked = self.popup();
        chrome::bars(
            &mut sc,
            &mut gpu.fonts,
            &t,
            sc_s,
            area,
            &chrome::Bars {
                device: (&s.name, &s.runtime),
                hover: if blocked { None } else { self.hover },
                pressed: self.pressed,
                recording,
                status: &s.status,
                dot,
                mode: &s.mode_label,
                fps: &s.fps_label,
            },
        );
        let buttons = chrome::toolbar(area, sc_s);
        if let Some(hit) = self.hover.filter(|_| !blocked && self.pressed.is_none() && self.hover_since.elapsed() >= TOOLTIP_AFTER) {
            if let Some(i) = chrome::BUTTONS.iter().position(|b| *b == hit) {
                chrome::tooltip(&mut sc, &mut gpu.fonts, &t, sc_s, &chrome::tooltip_text(hit), buttons[i], w);
            }
        }
        gpu.render(&mut self.surface, &sc, frame);
    }

    // One egui frame. The main window: its panels, the home screen while a
    // new session is set up, and its questions (the Metro popup among them); a
    // pop-out: the close question. Both: the agents banner over the video area
    // (below the Mac's banner when that shows). The main window's central part (physical pixels).
    fn run_egui(&mut self, sh: &Shared, device: &str, output: &[iosway_core::run_ios::RunLine], mac_banner: bool, mut main: Option<&mut MainUi>) -> (EguiFrame, Option<RectF>) {
        let ctx = self.egui.egui_ctx().clone();
        if let Some(m) = &main {
            self.modal = m.asks();
        }
        let was_open = self.popup();
        let input = self.egui.take_egui_input(&self.window);
        let (mut central, mut closing) = (None, None);
        // Not over a question: that has the pointer.
        let banner = self.agents.clone().zip(self.session()).filter(|_| !self.popup());
        let (s, popout_area) = (self.scale, self.area());
        let empty = iosway_core::macs::MacList { paired: Vec::new(), nearby: Vec::new(), before: Vec::new() };
        let out = ctx.run_pass(input, |ctx| {
            if let Some(m) = main.as_deref_mut() {
                let (action, rect) = app_ui::main_ui(ctx, &m.rows, m.selected, output, chrome::TITLEBAR);
                central = Some(rect);
                if let Some(a) = action {
                    sh.out(Out::Main(a));
                }
                if let Some(ns) = m.new_session.as_deref_mut() {
                    ns.home.loading = sh.macs.is_none();
                    if let Some(a) = home::home(ctx, &mut ns.home, sh.macs.as_ref().unwrap_or(&empty), rect) {
                        sh.out(Out::NewSession(NewStep::Home(a)));
                    }
                }
                if let Some(p) = &m.pick {
                    if let Some(a) = app_ui::pick_simulator(ctx, &p.mac, &p.items, p.default.as_deref()) {
                        sh.out(Out::NewSession(NewStep::Pick(a)));
                    }
                }
                if m.quitting {
                    if let Some(q) = app_ui::quit_question(ctx, m.rows.len()) {
                        sh.out(Out::Quit(q));
                    }
                }
                if let Some(r) = m.stop.and_then(|id| m.rows.iter().find(|r| r.id == id)) {
                    if let Some(yes) = app_ui::stop_question(ctx, &r.sim, &r.mac) {
                        sh.out(Out::Stop(yes));
                    }
                }
                if let Some(f) = &m.metro {
                    if let Some(answer) = app_ui::metro_popup(ctx, &super::project_name(&f.root), f.port, &m.rows, app_ui::preselect(&m.rows)) {
                        sh.out(Out::Metro { metro: f.clone(), answer });
                    }
                }
            } else if self.closing {
                closing = app_ui::popout_close(ctx, device);
            }
            if let Some((text, id)) = &banner {
                let area = central.map_or(popout_area, |r| RectF { left: r.left() * s, top: r.top() * s, right: r.right() * s, bottom: r.bottom() * s });
                let v = chrome::video_area(area, s);
                let v = egui::Rect::from_min_max(egui::pos2(v.left / s, v.top / s), egui::pos2(v.right / s, v.bottom / s));
                if app_ui::agent_banner(ctx, v, text, mac_banner) {
                    sh.out(Out::StopAgents(*id));
                }
            }
        });
        if let Some(answer) = closing {
            self.closing = false;
            sh.out(Out::PopOutClose { win: self.id, answer });
        }
        self.egui.handle_platform_output(&self.window, out.platform_output);
        // egui asks for another frame while it animates (and to draw a new area
        // after sizing it); a pop-out with nothing open has nothing to animate.
        // A popup answered in this pass is still in the frame just drawn: draw once more without it.
        if was_open && !self.popup() {
            self.redraw();
        }
        if self.egui_shown() && out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.repaint_delay.is_zero()) {
            self.redraw();
        }
        let jobs = ctx.tessellate(out.shapes, out.pixels_per_point);
        let central = central.map(|r| RectF { left: r.left() * s, top: r.top() * s, right: r.right() * s, bottom: r.bottom() * s });
        (EguiFrame { jobs, textures: out.textures_delta, pixels_per_point: out.pixels_per_point }, central)
    }

    pub fn resized(&mut self, gpu: &Gpu, size: PhysicalSize<u32>) {
        gpu.resize(&mut self.surface, size.width, size.height);
        self.relayout();
        self.redraw();
    }

    // ---- timed work --------------------------------------------------------------

    pub fn next_deadline(&self) -> Option<Instant> {
        let tooltip = self.hover.filter(|_| self.hover_since.elapsed() < TOOLTIP_AFTER).map(|_| self.hover_since + TOOLTIP_AFTER);
        [self.input.next_deadline(), tooltip].into_iter().flatten().min()
    }

    pub fn tick(&mut self, sh: &Shared, sess: Option<&mut Session>, now: Instant) {
        if let Some(s) = sess {
            self.input.online = s.online(sh);
            let calls = self.input.tick(now);
            self.run_calls(sh, s, calls);
        }
        if self.hover.is_some() && self.hover_since + TOOLTIP_AFTER <= now && self.hover_since + TOOLTIP_AFTER + Duration::from_millis(100) > now {
            self.redraw();
        }
    }

    // ---- input -------------------------------------------------------------------

    fn run_calls(&mut self, sh: &Shared, s: &mut Session, calls: Vec<HostCall>) {
        for c in calls {
            match c {
                HostCall::Live(v) => s.send_live(v),
                HostCall::Input(v) => s.fallback_input(sh, v),
                HostCall::Toast(t, err) => s.toast(t, err),
                HostCall::Screenshot => s.screenshot(sh),
                HostCall::Paste => s.paste(sh),
                HostCall::PullPasteboard => s.pull_pasteboard(sh, true),
            }
        }
        if self.input.touch.is_some() || self.on_video {
            self.redraw();
        }
    }

    fn feed(&mut self, sh: &Shared, s: &mut Session, ev: InputEvent) {
        self.sync(sh, s);
        let calls = self.input.handle(ev);
        self.run_calls(sh, s, calls);
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let buttons = chrome::toolbar(self.area(), self.scale);
        chrome::BUTTONS.iter().zip(buttons).find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
    }

    fn activate(&mut self, sh: &Shared, s: &mut Session, hit: Hit) {
        match hit {
            Hit::Home => {
                let mut out = Vec::new();
                self.sync(sh, s);
                self.input.press_button("HOME", &mut out);
                self.run_calls(sh, s, out);
            }
            Hit::Rotate => s.rotate(sh, "left"),
            Hit::Dark => s.toggle_appearance(sh),
            Hit::Shot => s.screenshot(sh),
            Hit::Record => s.toggle_recording(sh),
        }
    }

    // Returns true when the window should close.
    pub fn on_event(&mut self, sh: &Shared, gpu: &mut Gpu, mut sess: Option<&mut Session>, main: Option<&mut MainUi>, ev: WindowEvent) -> bool {
        // Whether a question is open is the app's state now, not as of the last
        // frame: a Metro popup queued since then already has the keys and pointer.
        if let Some(m) = &main {
            self.set_modal(sh, sess.as_deref_mut(), m.asks());
        }
        let r = self.egui.on_window_event(&self.window, &ev);
        // A pop-out with nothing open has no egui, so nothing to redraw for it.
        // egui says "repaint" for a redraw too: that one is being drawn now (redrawing again would never stop).
        if r.repaint && self.egui_shown() && !matches!(ev, WindowEvent::RedrawRequested) {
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
            WindowEvent::Focused(true) => sh.out(Out::Activated),
            WindowEvent::Focused(false) => {
                // Leaving for another app: bring along anything copied in iOS.
                if let Some(s) = &sess {
                    s.pull_pasteboard(sh, false);
                }
            }
            WindowEvent::RedrawRequested => self.paint(gpu, sh, sess.as_deref(), main),
            WindowEvent::ModifiersChanged(m) => {
                let st = m.state();
                self.mods = Mods { shift: st.shift_key(), alt: st.alt_key(), primary: if cfg!(target_os = "macos") { st.super_key() } else { st.control_key() } };
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => self.pointer_moved(sh, sess, x as f32, y as f32),
            WindowEvent::CursorLeft { .. } => {
                if self.hover.take().is_some() {
                    self.redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => self.mouse(sh, sess, state, button),
            WindowEvent::MouseWheel { delta, .. } => {
                let s = self.scale;
                let (dx, dy) = match delta {
                    // One notch is about 100 px of scrolling, as in the browser.
                    MouseScrollDelta::LineDelta(x, y) => (-x * 100.0 * s, -y * 100.0 * s),
                    MouseScrollDelta::PixelDelta(p) => (-p.x as f32, -p.y as f32),
                };
                if let Some(sess) = sess.as_deref_mut().filter(|_| !self.popup()) {
                    let v = self.video_area();
                    let (x, y) = (self.cursor.0 - v.left, self.cursor.1 - v.top);
                    self.feed(sh, sess, InputEvent::Wheel { x, y, dx, dy });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => return self.key(sh, sess, event),
            _ => {}
        }
        false
    }

    // A question opening lets go of a touch or button press in progress on the session.
    fn set_modal(&mut self, sh: &Shared, sess: Option<&mut Session>, open: bool) {
        if open && !self.modal {
            if let Some(s) = sess {
                let calls = self.input.cancel();
                self.run_calls(sh, s, calls);
            }
            (self.hover, self.pressed, self.on_video) = (None, None, false);
        }
        self.modal = open;
    }

    // The home screen or a question is up: pointer and keys are egui's.
    fn popup(&self) -> bool {
        self.session().is_none() || self.modal || self.closing
    }

    // egui draws something: the main window's panels always, a pop-out only a question or the agents banner.
    fn egui_shown(&self) -> bool {
        self.kind == Kind::Main || self.popup() || self.agents.is_some()
    }

    fn pointer_moved(&mut self, sh: &Shared, sess: Option<&mut Session>, x: f32, y: f32) {
        self.cursor = (x, y);
        let Some(s) = sess.filter(|_| !self.popup()) else { return };
        if self.on_video {
            let v = self.video_area();
            self.feed(sh, s, InputEvent::PointerMove { x: x - v.left, y: y - v.top });
            return;
        }
        let hover = self.hit(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.hover_since = Instant::now();
            self.redraw();
        }
    }

    fn mouse(&mut self, sh: &Shared, sess: Option<&mut Session>, state: ElementState, button: MouseButton) {
        let (x, y) = self.cursor;
        let down = state == ElementState::Pressed;
        let Some(s) = sess.filter(|_| !self.popup()) else { return };
        if button == MouseButton::Right {
            if down && self.hit(x, y) == Some(Hit::Rotate) {
                s.rotate(sh, "right");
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
                self.feed(sh, s, InputEvent::PointerDown { x: x - v.left, y: y - v.top });
            } else if y < v.top && self.kind != Kind::Main {
                // The empty part of a pop-out's toolbar moves the window, like a title bar.
                let _ = self.window.drag_window();
            }
        } else {
            if let Some(p) = self.pressed.take() {
                if self.hit(x, y) == Some(p) {
                    self.activate(sh, s, p);
                }
                self.redraw();
            }
            if std::mem::take(&mut self.on_video) {
                let v = self.video_area();
                self.feed(sh, s, InputEvent::PointerUp { x: x - v.left, y: y - v.top });
                self.redraw();
            }
        }
    }

    fn key(&mut self, sh: &Shared, sess: Option<&mut Session>, ev: KeyEvent) -> bool {
        let PhysicalKey::Code(code) = ev.physical_key else { return false };
        let down = ev.state == ElementState::Pressed;
        // ⌘W closes the window on a Mac, as everywhere there (Windows has Alt+F4).
        if cfg!(target_os = "macos") && down && self.mods.primary && !self.mods.shift && code == KeyCode::KeyW {
            return true;
        }
        let Some(s) = sess.filter(|_| !self.popup()) else { return false };
        if let Some(hid) = crate::keys::hid_from_winit(code) {
            self.feed(sh, s, InputEvent::Key { hid, down, mods: self.mods });
        }
        if down && !self.mods.primary && !self.mods.alt {
            if let Some(t) = ev.text.filter(|t| !t.is_empty()) {
                self.feed(sh, s, InputEvent::Text(t.to_string()));
            }
        }
        false
    }

    // Debug builds: IOSWAY_VIEW_SCRIPT drives the main window through the
    // same path the OS events take (egui first; coordinates in points from the
    // window's top left), for checking the window where nothing can click it.
    // Steps: move X Y, down, up, tap X Y, type TEXT, key HID [cmd] [shift]
    // [alt]; home screen: open NAME (a paired Mac), pair HOST PORT (the code
    // box for that address), code DIGITS (typed into the code box). The
    // app's own steps (the Metro popup's among them) are in gpu/mod.rs
    // (app_step). A frame is drawn after each step and between tap's move,
    // press and release: egui judges a press by the pointer and layers of the
    // frame before (a prompt just answered still takes the next press until a
    // frame without it is drawn).
    #[cfg(debug_assertions)]
    pub fn script(&mut self, sh: &Shared, gpu: &mut Gpu, mut sess: Option<&mut Session>, mut main: Option<&mut MainUi>, step: &str) {
        let w: Vec<&str> = step.split_whitespace().collect();
        let n = |i: usize| w.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) * self.scale as f64;
        let device_id = winit::event::DeviceId::dummy();
        let moved = |x, y| WindowEvent::CursorMoved { device_id, position: PhysicalPosition::new(x, y) };
        let button = |state| WindowEvent::MouseInput { device_id, state, button: MouseButton::Left };
        match w.first().copied() {
            Some("move") => _ = self.on_event(sh, gpu, sess.as_deref_mut(), main.as_deref_mut(), moved(n(1), n(2))),
            Some("down") => _ = self.on_event(sh, gpu, sess.as_deref_mut(), main.as_deref_mut(), button(ElementState::Pressed)),
            Some("up") => _ = self.on_event(sh, gpu, sess.as_deref_mut(), main.as_deref_mut(), button(ElementState::Released)),
            Some("tap") => {
                for ev in [moved(n(1), n(2)), button(ElementState::Pressed), button(ElementState::Released)] {
                    self.on_event(sh, gpu, sess.as_deref_mut(), main.as_deref_mut(), ev);
                    self.paint(gpu, sh, sess.as_deref(), main.as_deref_mut());
                }
            }
            Some("open") => {
                let q = w[1..].join(" ").to_lowercase();
                let found = sh.macs.iter().flat_map(|l| &l.paired).find(|r| home::name(&r.cfg).to_lowercase() == q || iosway_core::config::key(&r.cfg).to_lowercase() == q);
                match found {
                    Some(r) => sh.out(Out::NewSession(NewStep::Home(HomeAction::Open(iosway_core::config::key(&r.cfg))))),
                    None => eprintln!("iosway-agent: script: no paired Mac {q:?} on the home screen"),
                }
            }
            Some("pair") => {
                let (host, port) = (w.get(1).copied().unwrap_or_default(), w.get(2).and_then(|p| p.parse().ok()).unwrap_or(7878));
                if let Some(ns) = main.as_deref_mut().and_then(|m| m.new_session.as_deref_mut()) {
                    ns.home.pair_with(host.to_string(), host.to_string(), port);
                }
            }
            Some("code") => self.egui.egui_input_mut().events.push(egui::Event::Text(w[1..].concat())),
            Some("type") | Some("key") if sess.is_none() => eprintln!("iosway-agent: script: no simulator in this window"),
            Some("type") => self.feed(sh, sess.as_deref_mut().unwrap(), InputEvent::Text(w[1..].join(" "))),
            Some("key") => {
                let s = sess.as_deref_mut().unwrap();
                let hid = w.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                let mods = Mods { primary: w.contains(&"cmd"), shift: w.contains(&"shift"), alt: w.contains(&"alt") };
                self.feed(sh, s, InputEvent::Key { hid, down: true, mods });
                self.feed(sh, s, InputEvent::Key { hid, down: false, mods });
            }
            _ => eprintln!("iosway-agent: unknown script step {step:?}"),
        }
        self.paint(gpu, sh, sess.as_deref(), main);
    }
}

// The main window is 1100 x 760 points, a pop-out 460 x 960; neither taller than 90% of the screen.
fn size_on(m: Option<&winit::monitor::MonitorHandle>, kind: Kind) -> LogicalSize<f64> {
    let mut size = match kind {
        Kind::Main => LogicalSize::new(1100.0f64, 760.0),
        Kind::PopOut(_) => LogicalSize::new(460.0f64, 960.0),
    };
    if let Some(m) = m {
        let logical = m.size().to_logical::<f64>(m.scale_factor());
        size.height = size.height.min(logical.height * 0.9);
    }
    size
}

// New windows: the size above, inside the screen, beside `near` if given.
// On Windows, inside the work area too (the taskbar would hide the footer).
pub fn attributes(event_loop: &winit::event_loop::ActiveEventLoop, near: Option<&Window>, kind: Kind) -> winit::window::WindowAttributes {
    let primary = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next());
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut size = size_on(primary.as_ref(), kind);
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
    let min = if kind == Kind::Main { LogicalSize::new(760.0, 520.0) } else { LogicalSize::new(320.0, 520.0) };
    let mut a = Window::default_attributes().with_title("iosway").with_inner_size(size).with_min_inner_size(min).with_visible(true);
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
