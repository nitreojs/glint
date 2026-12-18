use std::{
    fs::File,
    io::BufReader,
    os::unix::fs::MetadataExt,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, SystemTime},
};

use ashpd::{
    desktop::{ResponseError, screenshot::Screenshot},
    url::Url,
};
use eframe::egui::{self, Color32, Event, Key, PointerButton, Rect};
use glint_core::config::Config;
use image::{ImageDecoder, ImageFormat, ImageReader};

use crate::shot::editor::linux::{Action, Input, Picker};

pub(super) fn pick(cfg: &Config) -> Result<Action, String> {
    let started = SystemTime::now();
    let shot = match futures_lite::future::block_on(Screenshot::request().interactive(false).send())
        .and_then(|request| request.response())
    {
        Ok(shot) => shot,
        Err(e) => return failure(e),
    };
    let (w, h, px) =
        decode(shot.uri(), started).map_err(|e| format!("cannot read portal screenshot: {e}"))?;
    frozen(w, h, px, cfg, None)
}

pub(super) fn frozen(
    w: u32,
    h: u32,
    px: Vec<u32>,
    cfg: &Config,
    monitor: Option<Box<dyn Fn() -> bool>>,
) -> Result<Action, String> {
    let (send, receive) = mpsc::channel();
    let options = eframe::NativeOptions {
        // Send Ctrl+C/X/V directly to the editor, even when the system clipboard is empty.
        clipboard_shortcuts: false,
        viewport: egui::ViewportBuilder::default().with_fullscreen(true),
        event_loop_builder: Some(Box::new(any_thread)),
        ..Default::default()
    };
    eframe::run_native(
        "glint",
        options,
        Box::new(move |_| {
            Ok(Box::new(Editor {
                monitor,
                w,
                h,
                initial: Some((px, cfg.clone())),
                picker: None,
                texture: None,
                buffer: Vec::new(),
                pointer: Pointer::default(),
                send: Some(send),
            }))
        }),
    )
    .map_err(|e| format!("cannot open screenshot editor: {e}"))?;
    receive.try_recv().unwrap_or(Ok(Action::Cancel))
}

pub(super) fn any_thread(builder: &mut winit::event_loop::EventLoopBuilder<eframe::UserEvent>) {
    winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(builder, true);
}

fn failure(error: ashpd::Error) -> Result<Action, String> {
    match error {
        ashpd::Error::Response(ResponseError::Cancelled)
        | ashpd::Error::Portal(ashpd::PortalError::Cancelled(_)) => Ok(Action::Cancel),
        _ => Err(format!("screenshot portal failed: {error}")),
    }
}

fn local_path(uri: &Url) -> Result<PathBuf, String> {
    if uri.scheme() == "file"
        && uri.host().is_none()
        && uri.query().is_none()
        && uri.fragment().is_none()
        && let Ok(path) = uri.to_file_path()
        && path.is_absolute()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Ok(path);
    }
    Err("expected a local file URI".into())
}

fn decode(
    uri: &Url,
    started: SystemTime,
) -> Result<(u32, u32, Vec<u32>), Box<dyn std::error::Error>> {
    let received = SystemTime::now();
    let path = local_path(uri)?;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_NOCTTY)
        .open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 256 << 20 {
        return Err("invalid screenshot file".into());
    }
    let mut reader = ImageReader::new(BufReader::new(&file)).with_guessed_format()?;
    let png = reader.format() == Some(ImageFormat::Png);
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err("expected a PNG or JPEG".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 40_000_000
        || decoder.total_bytes() > 256 << 20
    {
        return Err("invalid screenshot dimensions".into());
    }
    let rgb = image::DynamicImage::from_decoder(decoder)?.into_rgb8();
    let px = rgb
        .pixels()
        .map(|p| u32::from_be_bytes([255, p[0], p[1], p[2]]))
        .collect();
    // A portal URI alone doesn't imply ownership. Keep ambiguous files.
    if png
        && (path.parent() == Some(std::env::temp_dir().as_path())
            || path.parent() == Some(glint_core::paths::pictures_dir().as_path()))
        && path.extension().is_some_and(|s| s == "png")
        && path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("screenshot-") || s.starts_with("Screenshot_")
                || s.starts_with("Screenshot from "))
        && metadata
            .created()
            .is_ok_and(|t| started < t && t <= received)
        && metadata.nlink() == 1
        && metadata.uid() == unsafe { libc::geteuid() }
        && let Ok(current) = path.symlink_metadata()
        && current.dev() == metadata.dev()
        && current.ino() == metadata.ino()
        && current.nlink() == 1
        && current
            .modified()
            .is_ok_and(|t| Some(t) == metadata.modified().ok())
    {
        let _ = std::fs::remove_file(path);
    }
    Ok((w, h, px))
}

struct Canvas {
    selecting: bool,
    rect: Rect,
    w: u32,
    h: u32,
}

impl Canvas {
    fn fit(window: Rect, w: u32, h: u32) -> Self {
        let size = egui::vec2(w as f32, h as f32);
        let ratio = (window.width() / size.x).min(window.height() / size.y);
        Self {
            selecting: true,
            rect: Rect::from_center_size(window.center(), size * ratio),
            w,
            h,
        }
    }

    fn pixel(&self, pos: egui::Pos2) -> (i32, i32) {
        let offset = pos - self.rect.min;
        let axis = |d: f32, span: f32, count: u32| {
            Picker::pointer_axis(d.into(), span.into(), count, self.selecting)
        };
        (
            axis(offset.x, self.rect.width(), self.w),
            axis(offset.y, self.rect.height(), self.h),
        )
    }
}

fn mods(m: egui::Modifiers) -> Input {
    Input::Mods {
        ctrl: m.ctrl,
        shift: m.shift,
        alt: m.alt,
    }
}

fn vk(key: Key) -> Option<u32> {
    Some(match key {
        Key::Backspace => 8,
        Key::Tab => 9,
        Key::Enter => 13,
        Key::Escape => 27,
        Key::Space => 32,
        Key::PageUp => 33,
        Key::PageDown => 34,
        Key::End => 35,
        Key::Home => 36,
        Key::ArrowLeft => 37,
        Key::ArrowUp => 38,
        Key::ArrowRight => 39,
        Key::ArrowDown => 40,
        Key::Insert => 45,
        Key::Delete => 46,
        Key::OpenBracket => 0xdb,
        Key::CloseBracket => 0xdd,
        _ => {
            let [byte] = key.name().as_bytes() else {
                return None;
            };
            if !byte.is_ascii_alphanumeric() {
                return None;
            }
            byte.to_ascii_uppercase() as u32
        }
    })
}

#[derive(Default)]
struct Pointer {
    dragging: bool,
    wheel: f32,
}

impl Pointer {
    fn translate(&mut self, event: Event, canvas: &Canvas, out: &mut Vec<Input>) {
        match event {
            Event::PointerMoved(pos) if self.dragging || canvas.rect.contains(pos) => {
                let (x, y) = canvas.pixel(pos);
                out.push(Input::Move(x, y));
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                let (x, y) = canvas.pixel(pos);
                out.push(mods(modifiers));
                match (button, pressed) {
                    (PointerButton::Primary, true) if canvas.rect.contains(pos) => {
                        self.dragging = true;
                        out.push(Input::Down(x, y));
                    }
                    (PointerButton::Primary, false) if self.dragging => {
                        self.dragging = false;
                        out.push(Input::Up(x, y));
                    }
                    (PointerButton::Secondary, true) if canvas.rect.contains(pos) => {
                        out.push(Input::Right(x, y))
                    }
                    _ => {}
                }
            }
            Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } => {
                out.push(mods(modifiers));
                self.wheel += match unit {
                    egui::MouseWheelUnit::Point => delta.y / 40.,
                    _ => delta.y,
                };
                let steps = self.wheel.trunc();
                self.wheel -= steps;
                if steps != 0. {
                    out.push(Input::Scroll((steps * 120.) as i32));
                }
            }
            Event::Key {
                key,
                physical_key,
                pressed,
                modifiers,
                ..
            } => {
                out.push(mods(modifiers));
                if let Some(code) = vk(key).or_else(|| physical_key.and_then(vk)) {
                    out.push(Input::Key(code, pressed));
                }
            }
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
                out.push(Input::Text(text))
            }
            _ => {}
        }
    }
}

struct Editor {
    monitor: Option<Box<dyn Fn() -> bool>>,
    w: u32,
    h: u32,
    initial: Option<(Vec<u32>, Config)>,
    picker: Option<Picker>,
    texture: Option<egui::TextureHandle>,
    buffer: Vec<u32>,
    pointer: Pointer,
    send: Option<mpsc::Sender<Result<Action, String>>>,
}

impl Editor {
    fn draw(&mut self, ui: &mut egui::Ui) -> Result<Action, String> {
        let window = ui.max_rect();
        if !window.is_positive() {
            return Ok(Action::None);
        }
        let mut canvas = Canvas::fit(window, self.w, self.h);
        if let Some((px, cfg)) = self.initial.take() {
            let scale = self.w as f32 / canvas.rect.width();
            self.buffer.resize(px.len(), 0);
            self.picker = Some(Picker::new(self.w, self.h, px, scale, &cfg)?);
        }
        let picker = self.picker.as_mut().ok_or("missing screenshot editor")?;
        let (modifiers, events) = ui.input(|i| (i.modifiers, i.events.clone()));
        let mut inputs = vec![mods(modifiers)];
        let mut redraw = self.texture.is_none();
        for event in events.into_iter().map(Some).chain([None]) {
            if let Some(event) = event {
                canvas.selecting = picker.selecting();
                self.pointer.translate(event, &canvas, &mut inputs);
            } else {
                inputs.extend([mods(modifiers), Input::Tick]);
            }
            for input in inputs.drain(..) {
                match picker.handle(input, self.monitor.is_some())? {
                    Action::None => {}
                    Action::Redraw => redraw = true,
                    action => return Ok(action),
                }
            }
        }
        if redraw {
            picker.paint(&mut self.buffer)?;
            let (w, h) = (self.w as usize, self.h as usize);
            let limit = ui.input(|i| i.max_texture_side);
            // Combined desktop images can exceed the GPU's texture limit. Only sample the preview.
            let step = w.max(h).div_ceil(limit);
            let size = [w.div_ceil(step), h.div_ceil(step)];
            let pixels = self
                .buffer
                .chunks_exact(w)
                .step_by(step)
                .flat_map(|row| row.iter().step_by(step))
                .map(|&px| {
                    let [_, r, g, b] = px.to_be_bytes();
                    Color32::from_rgb(r, g, b)
                })
                .collect();
            let image = egui::ColorImage::new(size, pixels);
            let options = egui::TextureOptions::LINEAR;
            if let Some(texture) = &mut self.texture {
                texture.set(image, options);
            } else {
                self.texture = Some(ui.ctx().load_texture("screenshot", image, options));
            }
        }
        ui.painter().rect_filled(window, 0., Color32::BLACK);
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                canvas.rect,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        if self.monitor.is_some() && !self.pointer.dragging {
            let hint = "drag to record a region   /   enter for full monitor   /   esc to cancel\nrecording controls may appear in the video";
            let pos = window.center_top() + egui::vec2(0., 20.);
            let text = ui.painter().layout_no_wrap(
                hint.into(),
                egui::FontId::proportional(15.),
                Color32::WHITE,
            );
            let rect = egui::Align2::CENTER_TOP.anchor_size(pos, text.size());
            ui.painter()
                .rect_filled(rect.expand(8.), 6., Color32::from_black_alpha(220));
            ui.painter().galley(rect.min, text, Color32::WHITE);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        Ok(Action::None)
    }
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if self.send.is_none() {
            return;
        }
        let result = if ui.input(|i| i.viewport().close_requested())
            || self
                .monitor
                .as_ref()
                .is_some_and(|cancelled| cancelled() || ui.input(|i| i.pointer.secondary_pressed()))
        {
            Ok(Action::Cancel)
        } else {
            self.draw(ui)
        };
        if !matches!(result, Ok(Action::None))
            && let Some(send) = self.send.take()
        {
            let _ = send.send(result);
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn monitor_center_maps_to_stream_pixels() {
        let canvas = Canvas::fit(
            Rect::from_min_size(pos2(0., 0.), vec2(3840., 1620.)),
            5120,
            2160,
        );
        assert_eq!(canvas.pixel(pos2(1920., 810.)), (2560, 1080));
    }

    #[test]
    fn fractional_fit_and_drag_outside_canvas() {
        let mut canvas = Canvas::fit(
            Rect::from_min_size(pos2(10., 20.), vec2(1280., 900.)),
            7680,
            2160,
        );
        assert_eq!(canvas.pixel(pos2(650.25, 470.5)), (3841, 1083));
        assert_eq!(canvas.pixel(pos2(1289., 649.)), (7680, 2160));
        canvas.selecting = false;
        assert_eq!(canvas.pixel(pos2(1289., 649.)), (7674, 2154));
        assert_eq!(canvas.pixel(pos2(-20., 2000.)), (0, 2160));
        assert!(!canvas.rect.contains(pos2(400., 100.)));
    }

    #[test]
    fn decode_checks_contents_and_preserves_file() {
        let path = std::env::temp_dir().join(format!("glint test #{}.bin", std::process::id()));
        let mut file = File::create_new(&path).unwrap();
        let url = Url::from_file_path(&path).unwrap();
        assert!(decode(&url, SystemTime::UNIX_EPOCH).is_err());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 200]))
            .write_to(&mut file, ImageFormat::Png)
            .unwrap();
        assert_eq!(
            decode(&url, SystemTime::UNIX_EPOCH).unwrap(),
            (1, 1, vec![0xff010203])
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cleanup_in_configured_pictures_directory() {
        const CHILD: &str = "GLINT_TEST_PORTAL_PICTURES";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            assert!(std::process::Command::new(std::env::current_exe().unwrap())
                .arg("cleanup_in_configured_pictures_directory")
                .env(CHILD, "1").env("XDG_PICTURES_DIR", dir.path())
                .status().unwrap().success());
            return;
        }
        let dir = glint_core::paths::pictures_dir();
        for name in ["holiday.png", "Screenshot from 2026-12-17 10-00-00.png"] {
            let path = dir.join(name);
            File::create_new(&path).unwrap();
            image::RgbImage::new(1, 1).save(&path).unwrap();
            decode(&Url::from_file_path(&path).unwrap(), SystemTime::UNIX_EPOCH).unwrap();
            assert_eq!(path.exists(), name == "holiday.png");
        }
    }

    #[test]
    fn cleanup_requires_a_new_single_link_png() {
        let file = tempfile::Builder::new()
            .prefix("screenshot-")
            .suffix(".png")
            .tempfile()
            .unwrap();
        let path = file.path();
        image::RgbImage::new(1, 1).save(path).unwrap();
        let url = Url::from_file_path(path).unwrap();
        decode(&url, SystemTime::now()).unwrap();
        let link = path.with_extension("link");
        std::fs::hard_link(path, &link).unwrap();
        decode(&url, SystemTime::UNIX_EPOCH).unwrap();
        assert!(path.exists());
        std::fs::remove_file(link).unwrap();
        decode(&url, SystemTime::UNIX_EPOCH).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn only_a_drag_started_in_the_image_can_end_in_the_margin() {
        let canvas = Canvas::fit(
            Rect::from_min_size(pos2(0., 0.), vec2(100., 100.)),
            200,
            100,
        );
        let mut pointer = Pointer::default();
        let mut inputs = Vec::new();
        for (y, pressed) in [(0., true), (40., false), (50., true), (90., false)] {
            pointer.translate(
                Event::PointerButton {
                    pos: pos2(25., y),
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
                &canvas,
                &mut inputs,
            );
        }
        inputs.retain(|i| !matches!(i, Input::Mods { .. }));
        assert!(matches!(
            inputs[..],
            [Input::Down(50, 50), Input::Up(50, 100)]
        ));
    }

    #[test]
    fn cancellation_is_not_denial() {
        assert!(matches!(
            failure(ResponseError::Cancelled.into()),
            Ok(Action::Cancel)
        ));
        assert!(failure(ResponseError::Other.into()).is_err());
        assert!(failure(ashpd::PortalError::NotAllowed("denied".into()).into()).is_err());
    }

    #[test]
    fn rejects_remote_or_ambiguous_locations() {
        for uri in [
            "https://example.org/a",
            "file://remote/a",
            "file:///a?b",
            "file:///a#b",
            "file:///a%00b",
        ] {
            assert!(local_path(&Url::parse(uri).unwrap()).is_err(), "{uri}");
        }
        assert_eq!(
            local_path(&Url::parse("file:///a%20b%23c").unwrap()).unwrap(),
            PathBuf::from("/a b#c")
        );
    }

    #[test]
    fn clipboard_shortcuts_paste_local_text_once() {
        let canvas = Canvas::fit(
            Rect::from_min_size(pos2(0., 0.), vec2(800., 480.)),
            800,
            480,
        );
        for key in [Key::C, Key::X] {
            let mut picker = Picker::typing_fixture();
            picker.input(Input::Text("local".into())).unwrap();
            let mut pointer = Pointer::default();
            let mut inputs = Vec::new();
            for key in [Key::A, key, Key::End, Key::V] {
                for pressed in [true, false] {
                    pointer.translate(
                        Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::CTRL,
                        },
                        &canvas,
                        &mut inputs,
                    );
                }
            }
            pointer.translate(Event::Paste("system".into()), &canvas, &mut inputs);
            for input in inputs {
                assert!(matches!(
                    picker.input(input).unwrap(),
                    Action::None | Action::Redraw
                ));
            }
            assert_eq!(
                picker.typed_text(),
                if key == Key::C { "locallocal" } else { "local" }
            );
        }
    }

    #[test]
    fn shortcut_events_keep_control_and_release() {
        let mut inputs = Vec::new();
        let mut pointer = Pointer::default();
        let canvas = Canvas::fit(
            Rect::from_min_size(pos2(0., 0.), vec2(100., 100.)),
            100,
            100,
        );
        for event in [
            Event::Key {
                key: Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            },
            Event::Key {
                key: Key::C,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            },
        ] {
            pointer.translate(event, &canvas, &mut inputs);
        }
        assert!(matches!(
            &inputs[..],
            [
                Input::Mods { ctrl: true, .. },
                Input::Key(0x43, true),
                Input::Mods { ctrl: true, .. },
                Input::Key(0x43, false)
            ]
        ));
    }
}
