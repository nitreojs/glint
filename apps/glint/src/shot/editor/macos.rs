use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use glint_core::config::toolbar::{Slot, ToolKeys};
use glint_core::geom::{rect::Rect, snap};
use glint_shell::macos::editor::{self as shell, Control, Crop, Elements, Guide, Input, Mods, Pointer, Setup, Update};
use glint_shell::macos::graphics::{self, Canvas, Painter, Surface, UiFont};

use super::native::Cursor;
use super::paste::{Recent, load_recents};
use super::toolbar::Item;
use super::{Editor, Event, Output, hull, use_toolbar};
use crate::shot::CursorImage;

struct Host {
    editor: Editor,
    elements: Elements,
    bright: Surface,
    painter: Painter,
    font: UiFont,
    pointer: (i32, i32),
    capture: Option<RegionDrag>,
    output: Option<Output>,
    recents: Option<Receiver<Vec<Recent>>>,
}

struct RegionDrag {
    anchor: (i32, i32),
    end: (i32, i32),
}

pub(crate) fn create(setup: Setup, slots: &[Slot], keys: ToolKeys) -> Result<Box<dyn shell::Editor>, String> {
    let (w, h) = (setup.image.w as i32, setup.image.h as i32);
    let bounds = Rect { x: 0, y: 0, w, h };
    let mut monitors: Vec<_> = setup.monitors.into_iter().filter_map(|r| r.intersect(&bounds)).collect();
    if monitors.is_empty() {
        monitors.push(bounds);
    }
    use_toolbar(slots.to_vec(), keys);
    let mut editor = if setup.draw_first {
        Editor::canvas(bounds, monitors.clone(), setup.scale, setup.pointer)
    } else {
        Editor::new(setup.selection, None, monitors.clone(), setup.scale)
    };
    editor.set_snap(snap::visible(&setup.windows, &[], &monitors));
    editor.set_windows(setup.windows.into_iter().map(|rect| (rect, None)).collect());
    editor.set_frame(Duration::from_millis(16));
    if let Some((image, hot)) = graphics::arrow() {
        editor.set_arrow(Arc::new(CursorImage { w: image.w as i32, h: image.h as i32, hot, px: image.px }));
    }
    let bright = Surface::from_image(setup.image)?;
    Ok(Box::new(Host {
        editor, elements: setup.elements, bright, painter: Painter, font: UiFont(13.0 * setup.scale), pointer: setup.pointer,
        capture: None, output: None, recents: None,
    }))
}

impl Host {
    fn snapped(&self, point: (i32, i32)) -> (i32, i32) {
        let (x, y) = self.editor.snapped(point, self.editor.snap_threshold());
        (x.clamp(0, self.bright.w), y.clamp(0, self.bright.h))
    }

    fn pointer(&mut self, kind: Pointer, point: (i32, i32), mods: Mods) -> Event {
        let before = self.pointer;
        self.pointer = point;
        self.editor.set_mods(mods.control, mods.option, mods.shift);
        if self.editor.picks_region() || self.editor.wants_elements() {
            self.editor.set_element(self.elements.hit(point, mods));
        }
        match (kind, self.capture.as_ref()) {
            (Pointer::Right, Some(_)) => self.cancel_region(),
            (Pointer::Move | Pointer::Up, Some(_)) => {
                let end = self.snapped(point);
                let drag = self.capture.as_mut().expect("region drag");
                drag.end = end;
                let anchor = drag.anchor;
                let rect = Rect::from_points(anchor.0, anchor.1, end.0, end.1);
                if matches!(kind, Pointer::Up) {
                    self.capture = None;
                    if rect.w >= 2 && rect.h >= 2 {
                        return self.editor.region_picked(rect, None, mods.shift);
                    }
                    if let Some(window) = self.editor.pick_at(point).and_then(|r| r.intersect(&self.editor.area)) {
                        return self.editor.region_picked(window, None, mods.shift);
                    }
                    return self.cancel_region();
                }
                self.editor.sel = rect;
                self.editor.touch();
                Event::Repaint
            }
            (Pointer::Down, None) if self.editor.picks_region() && !self.editor.chrome().iter().any(|r| r.contains(point.0, point.1)) => {
                let anchor = self.snapped(point);
                self.capture = Some(RegionDrag { anchor, end: anchor });
                Event::Repaint
            }
            (Pointer::Down, None) => self.editor.mouse_down(point, self.bright.pixel(point.0, point.1).unwrap_or_default()),
            (Pointer::Up, None) => self.editor.mouse_up(point),
            (Pointer::Right, None) => self.editor.right_click(point),
            (Pointer::Move, None) => {
                let event = self.editor.mouse_move(point);
                if self.editor.picks_region() && before != point && matches!(event, Event::None) {
                    Event::Repaint
                } else {
                    event
                }
            }
            (Pointer::Down, Some(_)) => Event::None,
        }
    }

    fn cancel_region(&mut self) -> Event {
        self.capture = None;
        self.editor.sel = self.editor.area;
        self.editor.touch();
        Event::Repaint
    }

    fn guide(&self) -> Option<Guide> {
        if let Some(drag) = &self.capture {
            let at = drag.end;
            let clear = self.editor.sel;
            return Some(Guide { at, clear, toward: (at.0 < drag.anchor.0, at.1 < drag.anchor.1) });
        }
        if let Some((at, toward)) = self.editor.resize_aid() {
            return Some(Guide { at, clear: self.editor.sel, toward });
        }
        let at = self.pointer;
        if self.editor.picks_region() && !self.editor.dragging()
            && !self.editor.chrome().iter().any(|r| r.contains(at.0, at.1))
        {
            return Some(Guide { at: self.snapped(at), clear: Rect::default(), toward: (false, false) });
        }
        None
    }

    fn update_recents(&mut self) {
        if self.editor.take_recents_request() {
            let clipboard = graphics::read_picture();
            let (send, receive) = mpsc::channel();
            let started = std::thread::Builder::new().name("glint image strip".into()).spawn(move || {
                let mut latest = Vec::new();
                load_recents(clipboard, |items| latest = items.to_vec());
                let _ = send.send(latest);
            });
            if started.is_ok() {
                self.recents = Some(receive);
            } else {
                self.editor.set_recents(Vec::new(), true);
            }
        }
        if let Some(receive) = &self.recents {
            match receive.try_recv() {
                Ok(items) => {
                    self.recents = None;
                    self.editor.set_recents(items, true);
                }
                Err(TryRecvError::Disconnected) => {
                    self.recents = None;
                    self.editor.set_recents(Vec::new(), true);
                }
                Err(TryRecvError::Empty) => (),
            }
        }
    }
}

impl shell::Editor for Host {
    fn send(&mut self, input: Input) -> Update {
        let before = self.editor.frame();
        let event = match input {
            Input::Pointer(kind, point, mods) => self.pointer(kind, point, mods),
            Input::Key { code: 0x1B, pressed: true, .. } if self.capture.is_some() => self.cancel_region(),
            Input::Key { .. } if self.capture.is_some() => Event::None,
            Input::Key { code, pressed: true, mods } => {
                self.editor.set_mods(mods.control, mods.option, mods.shift);
                let shortcuts = mods.control || mods.command;
                if code == 0x0D && !shortcuts && self.editor.typing.is_some()
                    && self.editor.fonts_open.is_none() && !self.editor.hex_typing()
                {
                    self.editor.char(0x0D)
                } else {
                    self.editor.key(code, shortcuts, mods.shift)
                }
            }
            Input::Key { code, pressed: false, .. } => self.editor.key_up(code),
            Input::Text(unit) => self.editor.char(unit),
            Input::Scroll(delta, mods) => {
                self.editor.set_mods(mods.control, mods.option, mods.shift);
                self.editor.wheel(delta)
            }
            Input::Tick => self.editor.tick(),
        };
        self.update_recents();
        self.editor.decline_redaction("reading text isn't available on macos yet");
        let close = match event {
            Event::Finish(out) => {
                self.output = Some(out);
                true
            }
            Event::Cancel => true,
            _ => false,
        };
        let dirty = self.editor.damage(&before).into_iter().reduce(hull);
        let redraw = matches!(event, Event::Repaint) || dirty.is_some();
        let guide = self.guide();
        let cursor = if guide.is_some() && self.editor.picks_region() { Cursor::Cross } else { self.editor.cursor(self.pointer) };
        let next = self.editor.next_tick().or_else(|| {
            (self.recents.is_some() || self.editor.fonts_open.is_some()).then_some(Duration::from_millis(60))
        });
        Update {
            redraw, dirty, close, cursor: cursor as u32, guide,
            tick_millis: next.map_or(0, |time| time.as_millis().max(1) as u32),
            text: self.editor.typing.is_some() || self.editor.hex_typing() || self.editor.fonts_open.is_some(),
        }
    }

    fn paint(&mut self, canvas: &Canvas, dirty: Rect) -> Result<(), String> {
        self.editor.render(&self.bright, &self.painter, &self.font)?;
        self.editor.paint_macos(canvas, dirty, &self.font)
    }

    fn controls(&self) -> Vec<Control> {
        self.editor.all_cells().into_iter().filter_map(|(item, rect)| {
            let name = match item {
                Item::Size(_) => self.editor.tip(item).unwrap_or_else(|| "size".into()),
                Item::Recent(index) => format!("recent image {}", index + 1),
                _ => self.editor.tip(item)?,
            };
            Some(Control { name, rect, enabled: self.editor.item_enabled(item) })
        }).collect()
    }

    fn finish(&mut self) -> Result<Option<Crop>, String> {
        let Some(output) = self.output else { return Ok(None) };
        let (pixels, rect, alpha) = self.editor.pixels(&self.bright, &self.painter)?;
        Ok(Some(Crop { pixels, rect, alpha, output }))
    }
}
