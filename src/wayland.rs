use crate::config::{
    LauncherConfig, end4_config_path, scss_colors_path, shell_json_path, socket_path, xdg_data_home,
};
use crate::desktop::AppRegistry;
use crate::render::{UiLayout, UiState, render_frame};
use crate::search::{
    ActionKind, BuiltinAction, ResultItem, SearchMode, apply_wallpaper, copy_to_clipboard,
    default_actions, detect_mode, eval_qalc, scan_wallpapers, search_actions, search_apps,
    search_wallpapers,
};
use pangocairo::cairo::{Context, Format, ImageSurface};
use smithay_client_toolkit::reexports::calloop::channel::{self, Sender};
use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use wayland_client::{Connection, QueueHandle};

enum AsyncMsg {
    CalcResult { seq: u64, expr: String, output: String },
}

enum AnimPhase {
    Closed,
    Opening(Instant),
    Open,
    Closing(Instant),
}

struct ActiveSurface {
    layer: LayerSurface,
    pool: SlotPool,
    width: u32,
    height: u32,
    scale: i32,
    configured: bool,
    full_clear: bool,
}

struct LauncherApp {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    qh: QueueHandle<Self>,
    loop_handle: LoopHandle<'static, Self>,

    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    modifiers: Modifiers,
    pointer_pos: (f64, f64),

    cfg: LauncherConfig,
    registry: AppRegistry,
    actions: Vec<BuiltinAction>,
    wallpapers: Vec<(String, PathBuf)>,
    wallpapers_loaded: bool,

    ui: UiState,
    layout: UiLayout,
    surface: Option<ActiveSurface>,
    phase: AnimPhase,
    anim_timer_active: bool,
    needs_redraw: bool,

    calc_seq: u64,
    async_tx: Sender<AsyncMsg>,
    exit: bool,
}

impl LauncherApp {
    fn open_or_toggle(&mut self, force_open: Option<bool>) {
        let should_open = match force_open {
            Some(v) => v,
            None => matches!(self.phase, AnimPhase::Closed | AnimPhase::Closing(_)),
        };

        if should_open {
            if matches!(self.phase, AnimPhase::Open | AnimPhase::Opening(_)) {
                return;
            }
            if self.surface.is_none() {
                self.create_surface();
            }
            self.reset_search();
            self.phase = AnimPhase::Opening(Instant::now());
            self.ui.anim_progress = 0.0;
            self.start_anim_timer();
            self.needs_redraw = true;
            if let Some(ref s) = self.surface
                && s.configured
            {
                self.draw();
            }
        } else {
            if matches!(self.phase, AnimPhase::Closed | AnimPhase::Closing(_)) {
                return;
            }
            self.phase = AnimPhase::Closing(Instant::now());
            self.start_anim_timer();
        }
    }

    fn create_surface(&mut self) {
        let wl_surf = self.compositor.create_surface(&self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl_surf,
            Layer::Overlay,
            Some("maple-launcher"),
            None,
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        layer.commit();

        let pool = SlotPool::new(1920 * 1080 * 4, &self.shm).expect("create wl_shm pool");
        self.layout.prev_damage_top_y = 0.0;
        self.surface = Some(ActiveSurface {
            layer,
            pool,
            width: 1920,
            height: 1080,
            scale: 1,
            configured: false,
            full_clear: true,
        });
    }

    fn destroy_surface(&mut self) {
        self.surface = None;
        self.phase = AnimPhase::Closed;
        self.ui.anim_progress = 0.0;
        self.ui.hovered = None;
        // Free thumbnail cache when closed to keep idle RSS minimal
        self.ui.wallpaper_thumbs.clear();
    }

    fn reset_search(&mut self) {
        self.ui.query.clear();
        self.ui.cursor = 0;
        self.ui.selected = 0;
        self.ui.hovered = None;
        self.ui.scroll = 0;
        self.ui.calc_result.clear();
        self.ui.calc_pending = false;
        self.refresh_results();
    }

    fn refresh_results(&mut self) {
        self.ui.mode = detect_mode(&self.ui.query, &self.cfg);
        match self.ui.mode {
            SearchMode::Apps => {
                self.ui.results = search_apps(&self.ui.query, &self.registry.apps, &self.cfg);
            }
            SearchMode::Actions => {
                self.ui.results = search_actions(&self.ui.query, &self.actions, &self.cfg);
            }
            SearchMode::Calc => {
                let prefix = format!("{}calc", self.cfg.action_prefix);
                let expr = self
                    .ui
                    .query
                    .strip_prefix(&prefix)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                self.ui.results = vec![ResultItem::Calc {
                    expr: expr.clone(),
                    result: self.ui.calc_result.clone(),
                }];
                if expr.is_empty() {
                    self.ui.calc_result.clear();
                    self.ui.calc_pending = false;
                } else {
                    self.calc_seq += 1;
                    let seq = self.calc_seq;
                    self.ui.calc_pending = true;
                    let tx = self.async_tx.clone();
                    thread::spawn(move || {
                        let out = eval_qalc(&expr);
                        let _ = tx.send(AsyncMsg::CalcResult {
                            seq,
                            expr,
                            output: out,
                        });
                    });
                }
            }
            SearchMode::Wallpaper => {
                if !self.wallpapers_loaded {
                    self.wallpapers = scan_wallpapers(&self.cfg.wallpaper_dir);
                    self.wallpapers_loaded = true;
                }
                self.ui.results = search_wallpapers(&self.ui.query, &self.wallpapers, &self.cfg);
            }
        }
        self.ui.selected = 0;
        self.ui.scroll = 0;
        self.needs_redraw = true;
    }

    fn start_anim_timer(&mut self) {
        if self.anim_timer_active {
            return;
        }
        self.anim_timer_active = true;
        let _ = self.loop_handle.insert_source(
            Timer::from_duration(Duration::from_millis(8)),
            |_, _, app| app.tick_animation(),
        );
    }

    fn tick_animation(&mut self) -> TimeoutAction {
        const DURATION_SECS: f64 = 0.16;
        match self.phase {
            AnimPhase::Opening(started) => {
                let t = (started.elapsed().as_secs_f64() / DURATION_SECS).clamp(0.0, 1.0);
                self.ui.anim_progress = 1.0 - (1.0 - t).powi(3);
                self.draw();
                if t >= 1.0 {
                    self.phase = AnimPhase::Open;
                    self.ui.anim_progress = 1.0;
                    self.anim_timer_active = false;
                    TimeoutAction::Drop
                } else {
                    TimeoutAction::ToDuration(Duration::from_millis(8))
                }
            }
            AnimPhase::Closing(started) => {
                let t = (started.elapsed().as_secs_f64() / (DURATION_SECS * 0.8)).clamp(0.0, 1.0);
                self.ui.anim_progress = (1.0 - t).powi(3);
                self.draw();
                if t >= 1.0 {
                    self.destroy_surface();
                    self.anim_timer_active = false;
                    TimeoutAction::Drop
                } else {
                    TimeoutAction::ToDuration(Duration::from_millis(8))
                }
            }
            AnimPhase::Open | AnimPhase::Closed => {
                self.anim_timer_active = false;
                TimeoutAction::Drop
            }
        }
    }

    fn draw(&mut self) {
        let Some(ref mut surf) = self.surface else {
            return;
        };
        if !surf.configured || surf.width == 0 || surf.height == 0 {
            return;
        }

        let scale = surf.scale.max(1);
        let phys_w = (surf.width as i32) * scale;
        let phys_h = (surf.height as i32) * scale;
        let stride = phys_w * 4;

        let Ok((buffer, canvas)) =
            surf.pool
                .create_buffer(phys_w, phys_h, stride, wl_shm::Format::Argb8888)
        else {
            return;
        };

        let full_clear = surf.full_clear;
        surf.full_clear = false;

        let (dx, dy, dw, dh) = {
            let Ok(cairo_surf) = (unsafe {
                ImageSurface::create_for_data_unsafe(
                    canvas.as_mut_ptr(),
                    Format::ARgb32,
                    phys_w,
                    phys_h,
                    stride,
                )
            }) else {
                return;
            };
            let Ok(cr) = Context::new(&cairo_surf) else {
                return;
            };
            if scale > 1 {
                cr.scale(scale as f64, scale as f64);
            }
            render_frame(
                &cr,
                surf.width as f64,
                surf.height as f64,
                &self.cfg,
                &mut self.ui,
                &mut self.registry,
                &mut self.layout,
                full_clear,
            )
        };

        if full_clear {
            surf.layer.wl_surface().damage_buffer(0, 0, phys_w, phys_h);
        } else {
            surf.layer
                .wl_surface()
                .damage_buffer(dx * scale, dy * scale, dw * scale, dh * scale);
        }
        let _ = buffer.attach_to(surf.layer.wl_surface());
        surf.layer.commit();
        self.needs_redraw = false;
    }

    fn activate_index(&mut self, idx: usize) {
        let Some(item) = self.ui.results.get(idx).cloned() else {
            return;
        };
        match item {
            ResultItem::App { app_idx, .. } => {
                self.registry.launch(app_idx, &self.cfg);
                self.open_or_toggle(Some(false));
            }
            ResultItem::Action(act) => match act.kind {
                ActionKind::Autocomplete(sub) => {
                    self.ui.query = format!("{}{} ", self.cfg.action_prefix, sub);
                    self.ui.cursor = self.ui.query.len();
                    self.refresh_results();
                    self.draw();
                }
                ActionKind::Command(cmd) => {
                    crate::desktop::launch_isolated(&cmd, None);
                    self.open_or_toggle(Some(false));
                }
            },
            ResultItem::Calc { result, .. } => {
                if !result.is_empty() {
                    copy_to_clipboard(&result);
                    self.open_or_toggle(Some(false));
                }
            }
            ResultItem::Wallpaper { path, .. } => {
                apply_wallpaper(&path);
                self.open_or_toggle(Some(false));
            }
        }
    }

    fn handle_key(&mut self, event: KeyEvent) {
        let ctrl = self.modifiers.ctrl;
        let shift = self.modifiers.shift;
        let alt = self.modifiers.alt;

        match event.keysym {
            Keysym::Escape => {
                self.open_or_toggle(Some(false));
                return;
            }
            Keysym::Return | Keysym::KP_Enter => {
                self.activate_index(self.ui.selected);
                return;
            }
            Keysym::Down | Keysym::KP_Down => {
                if !self.ui.results.is_empty() {
                    self.ui.selected = (self.ui.selected + 1) % self.ui.results.len();
                    self.draw();
                }
                return;
            }
            Keysym::Up | Keysym::KP_Up => {
                if !self.ui.results.is_empty() {
                    self.ui.selected = if self.ui.selected == 0 {
                        self.ui.results.len() - 1
                    } else {
                        self.ui.selected - 1
                    };
                    self.draw();
                }
                return;
            }
            Keysym::Tab => {
                if !self.ui.results.is_empty() {
                    if shift {
                        self.ui.selected = if self.ui.selected == 0 {
                            self.ui.results.len() - 1
                        } else {
                            self.ui.selected - 1
                        };
                    } else {
                        self.ui.selected = (self.ui.selected + 1) % self.ui.results.len();
                    }
                    self.draw();
                }
                return;
            }
            Keysym::ISO_Left_Tab => {
                if !self.ui.results.is_empty() {
                    self.ui.selected = if self.ui.selected == 0 {
                        self.ui.results.len() - 1
                    } else {
                        self.ui.selected - 1
                    };
                    self.draw();
                }
                return;
            }
            Keysym::Page_Down => {
                if !self.ui.results.is_empty() {
                    let h = self.surface.as_ref().map(|s| s.height as f64).unwrap_or(1080.0);
                    let cap = self.ui.visible_cap(&self.cfg, h);
                    self.ui.selected = (self.ui.selected + cap).min(self.ui.results.len() - 1);
                    self.draw();
                }
                return;
            }
            Keysym::Page_Up => {
                if !self.ui.results.is_empty() {
                    let h = self.surface.as_ref().map(|s| s.height as f64).unwrap_or(1080.0);
                    let cap = self.ui.visible_cap(&self.cfg, h);
                    self.ui.selected = self.ui.selected.saturating_sub(cap);
                    self.draw();
                }
                return;
            }
            Keysym::BackSpace => {
                if self.ui.cursor > 0 {
                    if ctrl {
                        let before = &self.ui.query[..self.ui.cursor];
                        let trimmed = before.trim_end();
                        let new_pos = trimmed
                            .rfind(char::is_whitespace)
                            .map(|i| i + 1)
                            .unwrap_or(0);
                        self.ui.query.drain(new_pos..self.ui.cursor);
                        self.ui.cursor = new_pos;
                    } else {
                        let prev = self.ui.query[..self.ui.cursor]
                            .char_indices()
                            .last()
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        self.ui.query.drain(prev..self.ui.cursor);
                        self.ui.cursor = prev;
                    }
                    self.refresh_results();
                    self.draw();
                }
                return;
            }
            Keysym::Delete => {
                if self.ui.cursor < self.ui.query.len() {
                    let next = self.ui.query[self.ui.cursor..]
                        .chars()
                        .next()
                        .map(|c| self.ui.cursor + c.len_utf8())
                        .unwrap_or(self.ui.cursor);
                    self.ui.query.drain(self.ui.cursor..next);
                    self.refresh_results();
                    self.draw();
                }
                return;
            }
            Keysym::Left => {
                if self.ui.cursor > 0 {
                    self.ui.cursor = self.ui.query[..self.ui.cursor]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    self.draw();
                }
                return;
            }
            Keysym::Right => {
                if self.ui.cursor < self.ui.query.len() {
                    if let Some(ch) = self.ui.query[self.ui.cursor..].chars().next() {
                        self.ui.cursor += ch.len_utf8();
                        self.draw();
                    }
                }
                return;
            }
            Keysym::Home => {
                self.ui.cursor = 0;
                self.draw();
                return;
            }
            Keysym::End => {
                self.ui.cursor = self.ui.query.len();
                self.draw();
                return;
            }
            _ => {}
        }

        if ctrl {
            if event.keysym == Keysym::u || event.keysym == Keysym::U {
                if !self.ui.query.is_empty() {
                    self.reset_search();
                    self.draw();
                }
                return;
            }
            if event.keysym == Keysym::n || event.keysym == Keysym::N
                || (self.cfg.vim_keybinds && (event.keysym == Keysym::j || event.keysym == Keysym::J))
            {
                if !self.ui.results.is_empty() {
                    self.ui.selected = (self.ui.selected + 1) % self.ui.results.len();
                    self.draw();
                }
                return;
            }
            if event.keysym == Keysym::p || event.keysym == Keysym::P
                || (self.cfg.vim_keybinds && (event.keysym == Keysym::k || event.keysym == Keysym::K))
            {
                if !self.ui.results.is_empty() {
                    self.ui.selected = if self.ui.selected == 0 {
                        self.ui.results.len() - 1
                    } else {
                        self.ui.selected - 1
                    };
                    self.draw();
                }
                return;
            }
            return;
        }

        if alt {
            return;
        }

        if let Some(txt) = event.utf8 {
            let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
            if !clean.is_empty() {
                self.ui.query.insert_str(self.ui.cursor, &clean);
                self.ui.cursor += clean.len();
                self.refresh_results();
                self.draw();
            }
        }
    }

    fn reload_all(&mut self) {
        self.cfg.reload_shell();
        self.actions = default_actions(&self.cfg);
        self.registry.reload(&self.cfg);
        self.wallpapers_loaded = false;
        if self.surface.is_some() {
            self.refresh_results();
            self.draw();
        }
    }

    fn reload_theme(&mut self) {
        self.cfg.reload_theme();
        if self.surface.is_some() {
            self.draw();
        }
    }
}

impl CompositorHandler for LauncherApp {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(ref mut s) = self.surface
            && s.layer.wl_surface() == surface
        {
            s.scale = new_factor.max(1);
            let _ = s.layer.set_buffer_scale(s.scale as u32);
            s.full_clear = true;
            self.draw();
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        if self.needs_redraw {
            self.draw();
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for LauncherApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for LauncherApp {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.destroy_surface();
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(ref mut s) = self.surface {
            let w = if configure.new_size.0 > 0 {
                configure.new_size.0
            } else {
                1920
            };
            let h = if configure.new_size.1 > 0 {
                configure.new_size.1
            } else {
                1080
            };
            if w != s.width || h != s.height || !s.configured {
                s.width = w;
                s.height = h;
                s.configured = true;
                s.full_clear = true;
                let need = (w as usize) * (h as usize) * ((s.scale.max(1) as usize).pow(2)) * 4;
                if need > s.pool.len() {
                    let _ = s.pool.resize(need);
                }
            }
        }
        self.draw();
    }
}

impl SeatHandler for LauncherApp {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            if let Ok(kbd) = self.seat_state.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.loop_handle.clone(),
                Box::new(|app, _, event| {
                    app.handle_key(event);
                }),
            ) {
                self.keyboard = Some(kbd);
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(ptr) = self.seat_state.get_pointer(qh, &seat) {
                self.pointer = Some(ptr);
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
        if capability == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            p.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for LauncherApp {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.handle_key(event);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.handle_key(event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl PointerHandler for LauncherApp {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for ev in events {
            self.pointer_pos = ev.position;
            match ev.kind {
                PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                    let (px, py) = ev.position;
                    let new_hover = self
                        .layout
                        .items
                        .iter()
                        .find(|(_, r)| r.contains(px, py))
                        .map(|(i, _)| *i);
                    if new_hover != self.ui.hovered {
                        self.ui.hovered = new_hover;
                        self.draw();
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if self.ui.hovered.is_some() {
                        self.ui.hovered = None;
                        self.draw();
                    }
                }
                PointerEventKind::Press { button: 272, .. } => {
                    let (px, py) = ev.position;
                    if !self.layout.dock.contains(px, py) {
                        self.open_or_toggle(Some(false));
                        return;
                    }
                    if self.layout.clear_btn.contains(px, py) && !self.ui.query.is_empty() {
                        self.reset_search();
                        self.draw();
                        return;
                    }
                    if let Some((idx, _)) = self
                        .layout
                        .items
                        .iter()
                        .find(|(_, r)| r.contains(px, py))
                        .copied()
                    {
                        self.ui.selected = idx;
                        self.activate_index(idx);
                        return;
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let delta = if vertical.discrete != 0 {
                        vertical.discrete
                    } else if vertical.absolute > 0.0 {
                        1
                    } else if vertical.absolute < 0.0 {
                        -1
                    } else {
                        0
                    };
                    if delta != 0 && !self.ui.results.is_empty() {
                        let h = self.surface.as_ref().map(|s| s.height as f64).unwrap_or(1080.0);
                        let cap = self.ui.visible_cap(&self.cfg, h);
                        let max_scroll = self.ui.results.len().saturating_sub(cap);
                        if delta > 0 {
                            self.ui.scroll = (self.ui.scroll + 1).min(max_scroll);
                        } else {
                            self.ui.scroll = self.ui.scroll.saturating_sub(1);
                        }
                        if self.ui.selected < self.ui.scroll {
                            self.ui.selected = self.ui.scroll;
                        } else if self.ui.selected >= self.ui.scroll + cap {
                            self.ui.selected = self.ui.scroll + cap - 1;
                        }
                        self.draw();
                    }
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for LauncherApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_compositor!(LauncherApp);
delegate_output!(LauncherApp);
delegate_shm!(LauncherApp);
delegate_seat!(LauncherApp);
delegate_keyboard!(LauncherApp);
delegate_pointer!(LauncherApp);
delegate_layer!(LauncherApp);
delegate_registry!(LauncherApp);

impl ProvidesRegistryState for LauncherApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

struct InotifyWatch {
    fd: OwnedFd,
    wd_theme: Vec<i32>,
    wd_apps: Vec<i32>,
}

impl InotifyWatch {
    fn new() -> Option<Self> {
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut watch = Self {
            fd,
            wd_theme: Vec::new(),
            wd_apps: Vec::new(),
        };

        let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE | libc::IN_DELETE;
        for p in [scss_colors_path(), end4_config_path(), shell_json_path()] {
            if let Some(parent) = p.parent()
                && let Some(wd) = add_watch(&watch.fd, parent, mask)
            {
                watch.wd_theme.push(wd);
            }
        }
        for dir in [
            xdg_data_home().join("applications"),
            PathBuf::from("/usr/share/applications"),
            PathBuf::from("/usr/local/share/applications"),
        ] {
            if dir.is_dir()
                && let Some(wd) = add_watch(&watch.fd, &dir, mask)
            {
                watch.wd_apps.push(wd);
            }
        }
        Some(watch)
    }

    fn drain(&self) -> (bool, bool) {
        let mut buf = [0u8; 4096];
        let mut theme_changed = false;
        let mut apps_changed = false;

        loop {
            let n = unsafe {
                libc::read(
                    self.fd.as_raw_fd(),
                    buf.as_mut_ptr() as *mut libc::c_void,
                    buf.len(),
                )
            };
            if n <= 0 {
                break;
            }
            let mut offset = 0usize;
            let n = n as usize;
            while offset + std::mem::size_of::<libc::inotify_event>() <= n {
                let ev = unsafe { &*(buf.as_ptr().add(offset) as *const libc::inotify_event) };
                if self.wd_theme.contains(&ev.wd) {
                    theme_changed = true;
                }
                if self.wd_apps.contains(&ev.wd) {
                    apps_changed = true;
                }
                offset += std::mem::size_of::<libc::inotify_event>() + ev.len as usize;
            }
        }
        (theme_changed, apps_changed)
    }
}

fn add_watch(fd: &OwnedFd, path: &Path, mask: u32) -> Option<i32> {
    let c_path = std::ffi::CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c_path.as_ptr(), mask) };
    if wd >= 0 { Some(wd) } else { None }
}

pub fn run_daemon() -> Result<(), Box<dyn std::error::Error>> {
    let sock = socket_path();
    let _ = fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    listener.set_nonblocking(true)?;

    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();

    let mut event_loop: EventLoop<LauncherApp> = EventLoop::try_new()?;
    let loop_handle = event_loop.handle();
    WaylandSource::new(conn.clone(), event_queue).insert(loop_handle.clone())?;

    let (async_tx, async_rx) = channel::channel::<AsyncMsg>();
    loop_handle.insert_source(async_rx, |ev, _, app| {
        if let channel::Event::Msg(AsyncMsg::CalcResult { seq, expr, output }) = ev
            && seq == app.calc_seq
        {
            app.ui.calc_pending = false;
            app.ui.calc_result = output;
            app.ui.results = vec![ResultItem::Calc {
                expr,
                result: app.ui.calc_result.clone(),
            }];
            if app.surface.is_some() {
                app.draw();
            }
        }
    })?;

    loop_handle.insert_source(
        Generic::new(listener, Interest::READ, Mode::Level),
        |_, listener, app| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_ok() {
                            match line.trim() {
                                "toggle" => app.open_or_toggle(None),
                                "open" => app.open_or_toggle(Some(true)),
                                "close" => app.open_or_toggle(Some(false)),
                                "reload" => app.reload_all(),
                                "quit" => app.exit = true,
                                _ => {}
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            Ok(PostAction::Continue)
        },
    )?;

    if let Some(watch) = InotifyWatch::new() {
        let fd = watch.fd.try_clone()?;
        loop_handle.insert_source(
            Generic::new(fd, Interest::READ, Mode::Level),
            move |_, _, app| {
                let (theme_changed, apps_changed) = watch.drain();
                if apps_changed {
                    app.reload_all();
                } else if theme_changed {
                    app.reload_theme();
                }
                Ok(PostAction::Continue)
            },
        )?;
    }

    let cfg = LauncherConfig::load();
    let registry = AppRegistry::load(&cfg, &crate::config::apps_db_path());
    let actions = default_actions(&cfg);

    let mut app = LauncherApp {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        layer_shell: LayerShell::bind(&globals, &qh)?,
        shm: Shm::bind(&globals, &qh)?,
        qh,
        loop_handle,
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        pointer_pos: (0.0, 0.0),
        cfg,
        registry,
        actions,
        wallpapers: Vec::new(),
        wallpapers_loaded: false,
        ui: UiState::new(),
        layout: UiLayout::default(),
        surface: None,
        phase: AnimPhase::Closed,
        anim_timer_active: false,
        needs_redraw: false,
        calc_seq: 0,
        async_tx,
        exit: false,
    };

    while !app.exit {
        event_loop.dispatch(None, &mut app)?;
    }

    let _ = fs::remove_file(&sock);
    Ok(())
}
