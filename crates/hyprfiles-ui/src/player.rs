//! Embedded audio/video player backed by libmpv and GTK4's GLArea.
//!
//! Video frames are rendered by libmpv's OpenGL render API directly into a
//! `GtkGLArea`; audio-only files use libmpv's audio output with the same
//! transport controls. No external player process or window is spawned.

use crate::dialogs;
use gtk::glib;
use gtk::prelude::*;
use hyprfiles_preview::MediaKind;
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;

const MPV_END_FILE_REASON_EOF: c_int = 0;
const MPV_END_FILE_REASON_ERROR: c_int = 4;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;

enum MpvHandle {}
enum MpvRenderContext {}

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenglInitParams {
    get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenglFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[link(name = "mpv")]
unsafe extern "C" {
    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_set_option_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_set_property_string(
        ctx: *mut MpvHandle,
        name: *const c_char,
        data: *const c_char,
    ) -> c_int;
    fn mpv_set_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_get_property(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int;
    fn mpv_command(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int;
    fn mpv_error_string(error: c_int) -> *const c_char;
    fn mpv_wait_event(ctx: *mut MpvHandle, timeout: c_double) -> *mut MpvEvent;

    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
    fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        callback: Option<unsafe extern "C" fn(*mut c_void)>,
        callback_ctx: *mut c_void,
    );
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
}

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
}

#[link(name = "c")]
unsafe extern "C" {
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
}

const LC_NUMERIC: c_int = 1;

fn ensure_c_numeric_locale() {
    // libmpv refuses to initialize while LC_NUMERIC is not "C", which is the
    // default on French and many other locales. Rust formatting is unaffected.
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        setlocale(LC_NUMERIC, c"C".as_ptr());
    });
}

unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() {
        return ptr::null_mut();
    }
    unsafe { eglGetProcAddress(name) }
}

fn gl_get_integerv(name: &CStr, pname: u32) -> Option<i32> {
    unsafe {
        let symbol = eglGetProcAddress(name.as_ptr());
        if symbol.is_null() {
            return None;
        }
        let func: unsafe extern "C" fn(u32, *mut c_int) = std::mem::transmute(symbol);
        let mut value: c_int = 0;
        func(pname, &mut value);
        Some(value)
    }
}

const GL_FRAMEBUFFER_BINDING: u32 = 0x8ca6;

struct UpdateCtx {
    weak: glib::SendWeakRef<gtk::GLArea>,
    pending: Arc<AtomicBool>,
}

unsafe extern "C" fn render_update_callback(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &*(ctx as *const UpdateCtx) };
    if ctx.pending.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = ctx.weak.clone();
    let pending = ctx.pending.clone();
    glib::MainContext::default().invoke(move || {
        pending.store(false, Ordering::SeqCst);
        if let Some(area) = weak.upgrade() {
            area.queue_render();
        }
    });
}

fn mpv_error(code: c_int) -> String {
    unsafe {
        let ptr = mpv_error_string(code);
        if ptr.is_null() {
            format!("mpv error {code}")
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

fn format_time(seconds: Option<f64>) -> String {
    let Some(total) = seconds.filter(|s| s.is_finite() && *s >= 0.0) else {
        return "0:00".to_string();
    };
    let total = total.floor() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// One embedded player widget and its libmpv backend.
pub struct MediaPlayer {
    root: gtk::Box,
    state: Rc<PlayerState>,
}

impl MediaPlayer {
    /// The GTK widget to add to an inspector or player window.
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Toggle play/pause.
    pub fn toggle_play(&self) {
        self.state.toggle_play();
    }

    /// Stop playback and release libmpv resources.
    pub fn shutdown(&self) {
        self.state.shutdown();
    }
}

impl Drop for MediaPlayer {
    fn drop(&mut self) {
        self.state.shutdown();
    }
}

struct PlayerState {
    handle: Cell<*mut MpvHandle>,
    render_ctx: Cell<*mut MpvRenderContext>,
    update_ctx: RefCell<Option<Box<UpdateCtx>>>,
    gl_area: RefCell<Option<gtk::GLArea>>,
    path: PathBuf,
    desired_paused: Cell<bool>,
    load_started: Cell<bool>,
    updating_ui: Cell<bool>,
    ended: Cell<bool>,
    failed: Cell<bool>,
    ticker: RefCell<Option<glib::SourceId>>,
    play_button: gtk::Button,
    seek_scale: gtk::Scale,
    time_label: gtk::Label,
    status_label: gtk::Label,
    pending_update: Arc<AtomicBool>,
}

impl PlayerState {
    fn handle(&self) -> *mut MpvHandle {
        self.handle.get()
    }

    fn set_property_string(&self, name: &CStr, value: &str) {
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        let Ok(value) = CString::new(value) else {
            return;
        };
        unsafe {
            mpv_set_property_string(handle, name.as_ptr(), value.as_ptr());
        }
    }

    fn set_property_double(&self, name: &CStr, value: f64) {
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        let mut value = value;
        unsafe {
            mpv_set_property(
                handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut value as *mut _ as *mut c_void,
            );
        }
    }

    fn get_flag(&self, name: &CStr) -> Option<bool> {
        let handle = self.handle();
        if handle.is_null() {
            return None;
        }
        let mut value: c_int = 0;
        let rc = unsafe {
            mpv_get_property(
                handle,
                name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut value as *mut _ as *mut c_void,
            )
        };
        (rc >= 0).then_some(value != 0)
    }

    fn get_double(&self, name: &CStr) -> Option<f64> {
        let handle = self.handle();
        if handle.is_null() {
            return None;
        }
        let mut value: c_double = 0.0;
        let rc = unsafe {
            mpv_get_property(
                handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut value as *mut _ as *mut c_void,
            )
        };
        (rc >= 0 && value.is_finite()).then_some(value)
    }

    fn set_pause(&self, paused: bool) {
        self.desired_paused.set(paused);
        self.set_property_string(c"pause", if paused { "yes" } else { "no" });
        self.update_play_button();
    }

    fn load_file(&self) {
        if self.load_started.replace(true) {
            return;
        }
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        let Ok(path) = CString::new(self.path.to_string_lossy().as_bytes()) else {
            self.show_error("This media path cannot be passed to the player.");
            return;
        };
        self.set_property_string(
            c"pause",
            if self.desired_paused.get() {
                "yes"
            } else {
                "no"
            },
        );
        let args = [
            c"loadfile".as_ptr(),
            path.as_ptr(),
            c"replace".as_ptr(),
            ptr::null(),
        ];
        let rc = unsafe { mpv_command(handle, args.as_ptr()) };
        if rc < 0 {
            self.show_error(&format!("Could not start playback: {}", mpv_error(rc)));
        }
    }

    fn toggle_play(&self) {
        if self.handle().is_null() {
            return;
        }
        if self.failed.get() {
            return;
        }
        let at_end = self.ended.get() || self.get_flag(c"eof-reached").unwrap_or(false);
        if at_end {
            self.ended.set(false);
            self.set_status("");
            self.seek_fraction(0.0);
            self.set_pause(false);
            return;
        }
        let paused = self.get_flag(c"pause").unwrap_or(self.desired_paused.get());
        self.set_pause(!paused);
    }

    fn seek_fraction(&self, fraction: f64) {
        let Some(duration) = self.get_double(c"duration") else {
            return;
        };
        if duration <= 0.0 {
            return;
        }
        let target = (fraction.clamp(0.0, 1.0) * duration).clamp(0.0, duration);
        self.ended.set(false);
        self.set_property_double(c"time-pos", target);
    }

    fn seek_scale_changed(&self, value: f64) {
        if self.updating_ui.get() {
            return;
        }
        self.seek_fraction(value);
    }

    fn volume_changed(&self, value: f64) {
        self.set_property_double(c"volume", value.clamp(0.0, 100.0));
    }

    fn show_error(&self, message: &str) {
        self.failed.set(true);
        self.set_status(message);
        self.update_play_button();
    }

    fn set_status(&self, message: &str) {
        self.status_label.set_label(message);
        self.status_label.set_visible(!message.is_empty());
    }

    fn update_play_button(&self) {
        let paused = self.get_flag(c"pause").unwrap_or(self.desired_paused.get());
        let at_end = self.ended.get() || self.get_flag(c"eof-reached").unwrap_or(false);
        let (icon, tip) = if self.failed.get() {
            ("media-playback-start-symbolic", "Playback failed")
        } else if at_end {
            ("view-refresh-symbolic", "Replay")
        } else if paused {
            ("media-playback-start-symbolic", "Play")
        } else {
            ("media-playback-pause-symbolic", "Pause")
        };
        self.play_button.set_icon_name(icon);
        self.play_button.set_tooltip_text(Some(tip));
    }

    fn process_events(&self) {
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        let mut processed = 0usize;
        loop {
            let event = unsafe { mpv_wait_event(handle, 0.0) };
            if event.is_null() {
                break;
            }
            let event = unsafe { &*event };
            if event.event_id == MPV_EVENT_NONE {
                break;
            }
            processed += 1;
            if processed > 256 {
                break;
            }
            match event.event_id {
                MPV_EVENT_FILE_LOADED => {
                    if !self.failed.get() {
                        self.set_status("");
                    }
                }
                MPV_EVENT_END_FILE if !event.data.is_null() => {
                    let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                    if end.reason == MPV_END_FILE_REASON_ERROR {
                        self.show_error(&format!(
                            "Unable to play this media: {}",
                            mpv_error(end.error)
                        ));
                    } else if end.reason == MPV_END_FILE_REASON_EOF {
                        self.ended.set(true);
                        self.set_status("Finished");
                    }
                }
                MPV_EVENT_SHUTDOWN => break,
                _ => {}
            }
        }
    }

    fn refresh_ui(&self) {
        self.process_events();
        if self.handle().is_null() {
            return;
        }
        let paused = self.get_flag(c"pause").unwrap_or(self.desired_paused.get());
        let eof = self.get_flag(c"eof-reached").unwrap_or(false);
        if eof && !self.ended.get() && !self.failed.get() {
            self.ended.set(true);
        }
        let _ = paused;
        self.update_play_button();
        let duration = self.get_double(c"duration");
        let position = self.get_double(c"time-pos");
        if let Some(total) = duration.filter(|value| *value > 0.0) {
            self.seek_scale.set_sensitive(true);
            let fraction = (position.unwrap_or(0.0) / total).clamp(0.0, 1.0);
            self.updating_ui.set(true);
            self.seek_scale.set_value(fraction);
            self.updating_ui.set(false);
            self.time_label.set_label(&format!(
                "{} / {}",
                format_time(position),
                format_time(Some(total))
            ));
        } else {
            self.seek_scale.set_sensitive(false);
            self.updating_ui.set(true);
            self.seek_scale.set_value(0.0);
            self.updating_ui.set(false);
            self.time_label
                .set_label(&format!("{} / 0:00", format_time(position)));
        }
    }

    fn init_render_context(self: &Rc<Self>, area: &gtk::GLArea) {
        if !self.render_ctx.get().is_null() {
            return;
        }
        let handle = self.handle();
        if handle.is_null() {
            return;
        }
        area.make_current();
        let mut init = MpvOpenglInitParams {
            get_proc_address: Some(get_proc_address),
            get_proc_address_ctx: ptr::null_mut(),
        };
        let api = c"opengl".as_ptr() as *mut c_void;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_API_TYPE,
                data: api,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: &mut init as *mut _ as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
        let rc = unsafe { mpv_render_context_create(&mut render_ctx, handle, params.as_mut_ptr()) };
        if rc < 0 || render_ctx.is_null() {
            tracing::debug!(rc, "mpv render context create failed");
            self.show_error(&format!("Video output unavailable: {}", mpv_error(rc)));
            return;
        }
        tracing::debug!("mpv render context created");
        self.render_ctx.set(render_ctx);
        *self.gl_area.borrow_mut() = Some(area.clone());
        let weak: glib::SendWeakRef<gtk::GLArea> = area.downgrade().into();
        let mut update_ctx = Box::new(UpdateCtx {
            weak,
            pending: self.pending_update.clone(),
        });
        let update_ptr = &mut *update_ctx as *mut UpdateCtx as *mut c_void;
        *self.update_ctx.borrow_mut() = Some(update_ctx);
        unsafe {
            mpv_render_context_set_update_callback(
                render_ctx,
                Some(render_update_callback),
                update_ptr,
            );
        }
        self.load_file();
        area.queue_render();
    }

    fn render(&self, area: &gtk::GLArea) {
        let render_ctx = self.render_ctx.get();
        if render_ctx.is_null() {
            return;
        }
        area.make_current();
        let scale = area.scale_factor().max(1);
        let width = (area.width().max(1)) * scale;
        let height = (area.height().max(1)) * scale;
        // GTK4's GLArea renders through an internal offscreen framebuffer
        // (usually not FBO 0), so mpv must draw into the currently bound FBO.
        let bound_fbo = gl_get_integerv(c"glGetIntegerv", GL_FRAMEBUFFER_BINDING)
            .filter(|value| *value >= 0)
            .unwrap_or(0);
        let mut fbo = MpvOpenglFbo {
            fbo: bound_fbo,
            w: width,
            h: height,
            internal_format: 0,
        };
        let mut flip_y: c_int = 1;
        let mut params = [
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_OPENGL_FBO,
                data: &mut fbo as *mut _ as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_FLIP_Y,
                data: &mut flip_y as *mut _ as *mut c_void,
            },
            MpvRenderParam {
                type_: MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];
        let rc = unsafe { mpv_render_context_render(render_ctx, params.as_mut_ptr()) };
        if rc < 0 {
            tracing::debug!(rc, "mpv render failed");
        }
    }

    fn shutdown_render(&self) {
        if let Some(ticker) = self.ticker.borrow_mut().take() {
            ticker.remove();
        }
        let render_ctx = self.render_ctx.replace(ptr::null_mut());
        if !render_ctx.is_null() {
            unsafe {
                mpv_render_context_set_update_callback(render_ctx, None, ptr::null_mut());
            }
            if let Some(area) = self.gl_area.borrow().as_ref()
                && area.is_realized()
            {
                area.make_current();
            }
            unsafe {
                mpv_render_context_free(render_ctx);
            }
        }
        self.update_ctx.borrow_mut().take();
        self.gl_area.borrow_mut().take();
    }

    fn shutdown(&self) {
        self.shutdown_render();
        let handle = self.handle.replace(ptr::null_mut());
        if !handle.is_null() {
            unsafe {
                mpv_terminate_destroy(handle);
            }
        }
    }
}

impl Drop for PlayerState {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn configure_mpv(is_video: bool, paused: bool) -> Result<*mut MpvHandle, String> {
    ensure_c_numeric_locale();
    let handle = unsafe { mpv_create() };
    if handle.is_null() {
        return Err("libmpv could not be initialized".to_string());
    }
    let options: &[(&CStr, &str)] = &[
        (c"config", "no"),
        (c"terminal", "no"),
        (c"input-default-bindings", "no"),
        (c"input-vo-keyboard", "no"),
        (c"osc", "no"),
        (c"osd-level", "0"),
        (c"idle", "yes"),
        (c"keep-open", "yes"),
        (c"force-window", "no"),
        (c"hwdec", "no"),
        (c"pause", if paused { "yes" } else { "no" }),
        (c"audio", "yes"),
        (c"vo", "libmpv"),
        (c"vid", "auto"),
        (c"volume", "100"),
    ];
    for (name, value) in options {
        let value = CString::new(*value).expect("static mpv option");
        // Non-fatal option errors are ignored; required options below are
        // checked by mpv_initialize itself.
        let _ = unsafe { mpv_set_option_string(handle, name.as_ptr(), value.as_ptr()) };
    }
    if !is_video {
        unsafe {
            mpv_set_option_string(handle, c"vid".as_ptr(), c"no".as_ptr());
            mpv_set_option_string(handle, c"vo".as_ptr(), c"null".as_ptr());
        }
    }
    let rc = unsafe { mpv_initialize(handle) };
    if rc < 0 {
        unsafe { mpv_terminate_destroy(handle) };
        return Err(format!("libmpv initialization failed: {}", mpv_error(rc)));
    }
    Ok(handle)
}

/// Build an embedded audio/video player. When `expand` is true the widget is
/// suitable for a dedicated window; otherwise it fits in the inspector.
pub fn build_player(
    path: PathBuf,
    kind: MediaKind,
    autoplay: bool,
    video_height: i32,
    expand: bool,
) -> Result<MediaPlayer, String> {
    let is_video = matches!(kind, MediaKind::Video);
    let paused = !autoplay;
    let handle = configure_mpv(is_video, paused)?;
    let display_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Audio".to_string());

    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.add_css_class("hyprfiles-player");
    if expand {
        root.set_vexpand(true);
    }

    let play_button = gtk::Button::from_icon_name("media-playback-start-symbolic");
    play_button.add_css_class("flat");
    play_button.set_tooltip_text(Some("Play"));
    let seek_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
    seek_scale.set_draw_value(false);
    seek_scale.set_hexpand(true);
    seek_scale.set_valign(gtk::Align::Center);
    seek_scale.set_sensitive(false);
    let time_label = gtk::Label::new(Some("0:00 / 0:00"));
    time_label.add_css_class("dim-label");
    time_label.set_width_chars(13);
    let volume_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    volume_scale.set_draw_value(false);
    volume_scale.set_value(100.0);
    volume_scale.set_size_request(110, -1);
    volume_scale.set_tooltip_text(Some("Volume"));
    let status_label = gtk::Label::new(None);
    status_label.add_css_class("dim-label");
    status_label.add_css_class("hyprfiles-player-status");
    status_label.set_xalign(0.0);
    status_label.set_wrap(true);
    status_label.set_visible(false);

    let gl_area = if is_video {
        let area = gtk::GLArea::new();
        area.add_css_class("hyprfiles-player-video");
        area.set_size_request(-1, video_height.max(120));
        area.set_hexpand(true);
        if expand {
            area.set_vexpand(true);
        }
        area.set_has_depth_buffer(false);
        area.set_has_stencil_buffer(false);
        root.append(&area);
        Some(area)
    } else {
        let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 6);
        placeholder.add_css_class("hyprfiles-player-audio");
        placeholder.set_halign(gtk::Align::Center);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.set_margin_top(10);
        placeholder.set_margin_bottom(10);
        if expand {
            placeholder.set_vexpand(true);
        }
        let icon = gtk::Image::from_icon_name("audio-x-generic");
        icon.set_pixel_size(72);
        let label = gtk::Label::new(Some(&display_name));
        label.add_css_class("dim-label");
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.set_max_width_chars(42);
        label.set_justify(gtk::Justification::Center);
        placeholder.append(&icon);
        placeholder.append(&label);
        root.append(&placeholder);
        None
    };

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    controls.append(&play_button);
    controls.append(&seek_scale);
    controls.append(&time_label);
    root.append(&controls);

    let volume_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    volume_row.set_halign(gtk::Align::End);
    let volume_icon = gtk::Image::from_icon_name("audio-volume-high-symbolic");
    volume_row.append(&volume_icon);
    volume_row.append(&volume_scale);
    root.append(&volume_row);
    root.append(&status_label);

    let state = Rc::new(PlayerState {
        handle: Cell::new(handle),
        render_ctx: Cell::new(ptr::null_mut()),
        update_ctx: RefCell::new(None),
        gl_area: RefCell::new(None),
        path,
        desired_paused: Cell::new(paused),
        load_started: Cell::new(false),
        updating_ui: Cell::new(false),
        ended: Cell::new(false),
        failed: Cell::new(false),
        ticker: RefCell::new(None),
        play_button: play_button.clone(),
        seek_scale: seek_scale.clone(),
        time_label: time_label.clone(),
        status_label: status_label.clone(),
        pending_update: Arc::new(AtomicBool::new(false)),
    });

    {
        let weak = Rc::downgrade(&state);
        play_button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.toggle_play();
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        seek_scale.connect_value_changed(move |scale| {
            if let Some(state) = weak.upgrade() {
                state.seek_scale_changed(scale.value());
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        volume_scale.connect_value_changed(move |scale| {
            if let Some(state) = weak.upgrade() {
                state.volume_changed(scale.value());
            }
        });
    }
    if let Some(area) = &gl_area {
        {
            let weak = Rc::downgrade(&state);
            let area_ref = area.clone();
            area.connect_realize(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.init_render_context(&area_ref);
                }
            });
        }
        {
            let weak = Rc::downgrade(&state);
            area.connect_render(move |area, _| {
                if let Some(state) = weak.upgrade() {
                    state.render(area);
                }
                glib::Propagation::Stop
            });
        }
        {
            let weak = Rc::downgrade(&state);
            area.connect_unrealize(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.shutdown();
                }
            });
        }
    } else {
        state.load_file();
    }

    {
        let weak = Rc::downgrade(&state);
        let source = glib::timeout_add_local(Duration::from_millis(150), move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            state.refresh_ui();
            glib::ControlFlow::Continue
        });
        *state.ticker.borrow_mut() = Some(source);
    }
    state.update_play_button();

    Ok(MediaPlayer { root, state })
}

/// Open an embedded player window for a local audio/video file.
pub fn open_player_window(
    parent: &gtk::ApplicationWindow,
    path: &Path,
    kind: MediaKind,
    title: &str,
    autoplay: bool,
) -> Result<(), String> {
    let player = build_player(path.to_path_buf(), kind, autoplay, 360, true)?;
    let window = gtk::Window::builder()
        .title(format!("{title} — HyprFiles"))
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(true)
        .default_width(880)
        .default_height(560)
        .build();
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.set_margin_top(10);
    outer.set_margin_bottom(10);
    outer.set_margin_start(10);
    outer.set_margin_end(10);
    outer.append(player.widget());
    window.set_child(Some(&outer));

    let keys = gtk::EventControllerKey::new();
    {
        let w = window.clone();
        let holder = Rc::new(RefCell::new(Some(player)));
        let holder_key = holder.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                w.close();
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::space {
                if let Some(player) = holder_key.borrow().as_ref() {
                    player.toggle_play();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(keys);
        let holder_close = holder.clone();
        window.connect_close_request(move |_| {
            holder_close.borrow_mut().take();
            glib::Propagation::Proceed
        });
        let holder_destroy = holder.clone();
        window.connect_destroy(move |_| {
            holder_destroy.borrow_mut().take();
        });
    }
    window.present();
    Ok(())
}

/// Show an embedded player in a custom dialog-less window, reporting startup
/// errors through the standard HyprFiles error dialog.
pub fn play_with_window(
    parent: &gtk::ApplicationWindow,
    path: &Path,
    kind: MediaKind,
    title: &str,
) {
    if let Err(err) = open_player_window(parent, path, kind, title, true) {
        dialogs::show_error(parent, "Embedded Media Player", &err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_player_time() {
        assert_eq!(format_time(None), "0:00");
        assert_eq!(format_time(Some(0.0)), "0:00");
        assert_eq!(format_time(Some(65.9)), "1:05");
        assert_eq!(format_time(Some(3661.0)), "1:01:01");
    }

    #[test]
    fn mpv_initializes_and_reports_errors() {
        let handle = configure_mpv(true, true).expect("libmpv handle");
        let handle2 = configure_mpv(false, true).expect("audio libmpv handle");
        let message = mpv_error(-13);
        assert!(!message.is_empty());
        assert_ne!(handle, handle2);
        unsafe {
            mpv_terminate_destroy(handle);
            mpv_terminate_destroy(handle2);
        }
    }
}
