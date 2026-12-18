//! One connection per pick. No layer is created until every output is frozen.
mod capture;
mod input;
#[cfg(test)]
mod tests;

use crate::shot::editor::linux::{Action, Input, Picker};
use glint_core::config::Config;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, LoopHandle},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        SeatState,
        keyboard::{KeyEvent, Modifiers},
        pointer::ThemedPointer,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{
        wl_keyboard::WlKeyboard,
        wl_output::{Transform, WlOutput},
        wl_shm,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

const TIMEOUT: Duration = Duration::from_secs(8);
fn error(e: impl std::fmt::Display) -> String {
    format!("wayland: {e}")
}

struct Host {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    shm: Shm,
    frames: Vec<capture::Frame>,
    views: Vec<View>,
    keyboard: Option<WlKeyboard>,
    loop_handle: LoopHandle<'static, Host>,
    held: Option<KeyEvent>,
    pointer: Option<ThemedPointer>,
    mods: Modifiers,
    active: usize,
    result: Option<Result<Action, String>>,
}

struct View {
    layer: LayerSurface,
    viewport: WpViewport,
    logical: (u32, u32),
    size: (u32, u32),
    picker: Option<Picker>,
    pool: SlotPool,
    buffers: Vec<Buffer>,
    dirty: bool,
}

impl View {
    fn draw(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        // Never paint into a buffer still in use, or grow the pool on every motion.
        let index = match self
            .buffers
            .iter()
            .position(|b| b.canvas(&mut self.pool).is_some())
        {
            Some(i) => i,
            None if self.buffers.len() < 2 => {
                let (buffer, _) = self
                    .pool
                    .create_buffer(w, h, w * 4, wl_shm::Format::Xrgb8888)
                    .map_err(error)?;
                self.buffers.push(buffer);
                self.buffers.len() - 1
            }
            None => return Ok(()),
        };
        let buffer = &self.buffers[index];
        let bytes = buffer.canvas(&mut self.pool).ok_or("busy wayland buffer")?;
        let pixels = bytemuck::try_cast_slice_mut(bytes).map_err(|_| "unaligned wayland buffer")?;
        self.picker
            .as_mut()
            .ok_or("missing picker")?
            .paint(pixels)?;
        let surface = self.layer.wl_surface();
        buffer.attach_to(surface).map_err(error)?;
        surface.damage(0, 0, i32::MAX, i32::MAX);
        self.layer.commit();
        self.dirty = false;
        Ok(())
    }
}

fn waiting(
    result: Option<Result<Action, String>>,
    deadline: Instant,
) -> Result<Option<Action>, String> {
    if result.is_none() && Instant::now() >= deadline {
        return Err("wayland screenshot timed out".into());
    }
    result.transpose()
}

// Registry initialization performs blocking roundtrips before calloop can
// enforce deadlines. Dropping the sender disarms the watchdog on every exit.
fn discovery_timeout(
    conn: &Connection,
    timeout: Duration,
) -> Result<std::sync::mpsc::Sender<()>, String> {
    use std::{
        os::{fd::AsFd, unix::net::UnixStream},
        sync::mpsc,
    };
    let socket = UnixStream::from(conn.as_fd().try_clone_to_owned().map_err(error)?);
    let (guard, done) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            if matches!(
                done.recv_timeout(timeout),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
        })
        .map_err(error)?;
    Ok(guard)
}

pub(super) fn pick(cfg: &Config) -> Result<Option<Action>, String> {
    let mut layered = false;
    native_result(native_pick(cfg, &mut layered), layered)
}

fn native_result(
    result: Result<Option<Action>, String>,
    layered: bool,
) -> Result<Option<Action>, String> {
    match result {
        Err(_) if !layered => Ok(None),
        other => other,
    }
}

fn native_pick(cfg: &Config, layered: &mut bool) -> Result<Option<Action>, String> {
    let Ok(conn) = Connection::connect_to_env() else {
        return Ok(None);
    };
    let guard = discovery_timeout(&conn, TIMEOUT)?;
    let (globals, mut queue) = registry_queue_init::<Host>(&conn).map_err(error)?;
    let qh = queue.handle();
    let Ok(manager) = globals.bind::<ZwlrScreencopyManagerV1, _, _>(&qh, 1..=3, ()) else {
        return Ok(None);
    };
    let Ok(shell) = LayerShell::bind(&globals, &qh) else {
        return Ok(None);
    };
    let Ok(viewporter) = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()) else {
        return Ok(None);
    };
    let mut events = EventLoop::try_new().map_err(error)?;
    let mut host = Host {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh).map_err(error)?,
        shm: Shm::bind(&globals, &qh).map_err(error)?,
        frames: vec![],
        views: vec![],
        keyboard: None,
        loop_handle: events.handle(),
        held: None,
        pointer: None,
        mods: Modifiers::default(),
        active: 0,
        result: None,
    };
    queue.roundtrip(&mut host).map_err(error)?;
    drop(guard);
    if let Some(result) = host.result.take() {
        return result.map(Some);
    }
    let outputs: Vec<_> = host.outputs.outputs().collect();
    if outputs.is_empty() || host.keyboard.is_none() || host.pointer.is_none() {
        return Ok(None);
    }
    // Screencopy pixels are in output buffer order. Don't show a misaligned
    // selection on rotated or reflected monitors; let the portal handle those.
    if outputs.iter().any(|o| {
        host.outputs
            .info(o)
            .is_none_or(|i| i.transform != Transform::Normal)
    }) {
        return Ok(None);
    }
    WaylandSource::new(conn, queue)
        .insert(events.handle())
        .map_err(error)?;
    for (i, output) in outputs.iter().enumerate() {
        host.frames.push(capture::Frame::default());
        manager.capture_output(0, output, &qh, i);
    }
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(action) = waiting(host.result.take(), deadline)? {
            return Ok(Some(action));
        }
        if host.frames.iter().all(|f| f.image.is_some()) {
            break;
        }
        events
            .dispatch(
                deadline.saturating_duration_since(Instant::now()),
                &mut host,
            )
            .map_err(error)?;
    }
    for (output, frame) in outputs.iter().zip(&host.frames) {
        let size = frame.image.as_ref().ok_or("missing wayland frame")?.size;
        let surface = host.compositor.create_surface(&qh);
        let viewport = viewporter.get_viewport(&surface, &qh, ());
        let layer =
            shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("glint"), Some(output));
        *layered = true;
        layer.set_anchor(Anchor::all());
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.commit();
        host.views.push(View {
            layer,
            viewport,
            logical: (0, 0),
            size,
            picker: None,
            pool: SlotPool::new(size.0 as usize * size.1 as usize * 4, &host.shm).map_err(error)?,
            buffers: vec![],
            dirty: true,
        });
    }
    let deadline = Instant::now() + TIMEOUT;
    while host.views.iter().any(|v| v.logical == (0, 0)) {
        if let Some(action) = waiting(host.result.take(), deadline)? {
            return Ok(Some(action));
        }
        events
            .dispatch(
                deadline.saturating_duration_since(Instant::now()),
                &mut host,
            )
            .map_err(error)?;
    }
    for (view, frame) in host.views.iter_mut().zip(&mut host.frames) {
        let image = frame.image.take().ok_or("missing wayland frame")?;
        let (w, h) = image.size;
        view.picker = Some(Picker::new(
            w,
            h,
            image.pixels,
            w as f32 / view.logical.0 as f32,
            cfg,
        )?);
    }
    let mut tick = Instant::now();
    loop {
        if tick.elapsed() >= Duration::from_millis(100) {
            host.send(Input::Tick);
            tick = Instant::now();
        }
        if let Some(result) = host.result.take() {
            return result.map(Some);
        }
        for view in &mut host.views {
            view.draw()?;
        }
        events
            .dispatch(Duration::from_millis(50), &mut host)
            .map_err(error)?;
    }
}

impl Host {
    fn cancel(&mut self) {
        self.result.get_or_insert(Ok(Action::Cancel));
    }
}

impl LayerShellHandler for Host {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.cancel();
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        config: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(v) = self.views.iter_mut().find(|v| v.layer == *layer) else {
            return;
        };
        let (w, h) = config.new_size;
        if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
            self.result = Some(Err("invalid wayland layer size".into()));
            return;
        }
        if v.logical != (0, 0) && v.logical != (w, h) {
            self.cancel();
            return;
        }
        v.logical = (w, h);
        v.viewport.set_destination(w as i32, h as i32);
        v.dirty = true;
    }
}

impl OutputHandler for Host {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        if !self.frames.is_empty() {
            self.cancel();
        }
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        if self
            .outputs
            .info(&output)
            .is_some_and(|i| i.transform != Transform::Normal)
        {
            self.cancel();
        }
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {
        self.cancel();
    }
}
impl CompositorHandler for Host {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}
impl ShmHandler for Host {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl ProvidesRegistryState for Host {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
delegate_registry!(Host);
delegate_compositor!(Host);
delegate_shm!(Host);
delegate_output!(Host);
delegate_layer!(Host);
wayland_client::delegate_noop!(Host:ignore WpViewport);
wayland_client::delegate_noop!(Host:ignore WpViewporter);
wayland_client::delegate_noop!(Host:ignore ZwlrScreencopyManagerV1);
