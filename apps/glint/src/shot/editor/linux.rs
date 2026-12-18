//! One frozen output, in physical pixels. Wayland owns the surface and input devices.
use super::{Editor, Event, Output, Tool, render::dim};
use glint_core::config::{
    Config,
    toolbar::{Slot, ToolKeys, tidy},
};
use glint_core::geom::rect::Rect;
use glint_shell::linux::{Image, Painter, Surface, UiFont, paint, rgba};

pub(crate) enum Input {
    Move(i32, i32),
    Down(i32, i32),
    Up(i32, i32),
    Right(i32, i32),
    Key(u32, bool),
    Printable(u32, String),
    Text(String),
    Scroll(i32),
    Mods { ctrl: bool, shift: bool, alt: bool },
    Tick,
}

pub(crate) enum Action {
    None,
    Redraw,
    Cancel,
    Region(Rect),
    Finish {
        w: u32,
        h: u32,
        px: Vec<u32>,
        mode: Mode,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Default,
    Copy,
    Save,
}

pub(crate) struct Picker {
    bright: Surface,
    scale: f32,
    slots: Vec<Slot>,
    keys: ToolKeys,
    mods: (bool, bool, bool),
    anchor: Option<(i32, i32)>,
    selection: Rect,
    editor: Option<Editor>,
}

impl Picker {
    pub(crate) fn new(
        w: u32,
        h: u32,
        px: Vec<u32>,
        scale: f32,
        cfg: &Config,
    ) -> Result<Self, String> {
        if !scale.is_finite() || scale <= 0. {
            return Err("invalid display scale".into());
        }
        let slots = tidy(cfg.toolbar.iter().copied().filter(|slot| match *slot {
            Slot::Tool(i) => i != Tool::Cursor as usize && i != Tool::Image as usize,
            Slot::Separator => true,
        }));
        Ok(Self {
            bright: Surface::from_image(Image { w, h, px })?,
            scale: scale.clamp(0.5, 8.),
            slots,
            keys: cfg.toolbar_keys,
            mods: (false, false, false),
            anchor: None,
            selection: Rect::default(),
            editor: None,
        })
    }

    pub(crate) fn owns_input(&self) -> bool {
        self.anchor.is_some() || self.editor.is_some()
    }

    pub(crate) fn selecting(&self) -> bool {
        self.editor.is_none()
    }

    pub(crate) fn pointer_axis(offset: f64, span: f64, pixels: u32, selecting: bool) -> i32 {
        // Only crop bounds are exclusive. Test the last reachable logical unit
        // before scaling, since it can cover several source pixels.
        if selecting && span > 1. && offset >= span - 1. {
            return pixels as i32;
        }
        (offset * f64::from(pixels) / span).clamp(0., f64::from(pixels)) as i32
    }

    pub(crate) fn input(&mut self, input: Input) -> Result<Action, String> {
        self.handle(input, false)
    }

    pub(crate) fn handle(&mut self, input: Input, monitor: bool) -> Result<Action, String> {
        let (w, h) = (self.bright.w, self.bright.h);
        let clamp = |x: i32, y: i32| (x.clamp(0, w), y.clamp(0, h));
        if let Input::Mods { ctrl, shift, alt } = input {
            self.mods = (ctrl, alt, shift);
            if let Some(ed) = &mut self.editor {
                ed.set_mods(ctrl, alt, shift);
            }
            return Ok(Action::None);
        }
        let (ctrl, alt, shift) = self.mods;
        let Some(ed) = &mut self.editor else {
            match input {
                Input::Key(27, true) | Input::Right(..) => return Ok(Action::Cancel),
                Input::Key(13, true) if monitor => {
                    return Ok(Action::Region(Rect { x: 0, y: 0, w, h }));
                }
                Input::Down(x, y) => self.anchor = Some(clamp(x, y)),
                Input::Move(x, y) | Input::Up(x, y) => {
                    let Some((ax, ay)) = self.anchor else {
                        return Ok(Action::None);
                    };
                    let (x, y) = clamp(x, y);
                    self.selection = Rect::from_points(ax, ay, x, y);
                    if matches!(input, Input::Up(..)) {
                        self.anchor = None;
                        if monitor {
                            if self.selection.w >= 2 && self.selection.h >= 2 {
                                return Ok(Action::Region(self.selection));
                            }
                            self.selection = Rect::default();
                            return Ok(Action::Redraw);
                        }
                        if self.selection.w > 0 && self.selection.h > 0 {
                            let mut editor = Editor::new(
                                self.selection,
                                None,
                                vec![Rect { x: 0, y: 0, w, h }],
                                self.scale,
                            );
                            editor.slots = std::mem::take(&mut self.slots);
                            editor.keys = self.keys;
                            editor.place_bar();
                            editor.set_mods(ctrl, alt, shift);
                            self.editor = Some(editor);
                        }
                    }
                }
                _ => return Ok(Action::None),
            }
            return Ok(Action::Redraw);
        };

        let before = ed.frame();
        // Resolve printable keys before pending damage can turn Event::None into a redraw.
        let type_text = |ed: &mut Editor, text: &str| {
            let mut event = Event::None;
            for unit in text.encode_utf16() {
                if matches!(ed.char(unit), Event::Repaint) {
                    event = Event::Repaint;
                }
            }
            event
        };
        let event = match input {
            Input::Move(x, y) => ed.mouse_move(clamp(x, y)),
            Input::Down(x, y) => {
                ed.mouse_down(clamp(x, y), self.bright.pixel(x, y).unwrap_or_default())
            }
            Input::Up(x, y) => {
                let p = clamp(x, y);
                if ed.dragging() && ed.mouse != p {
                    ed.mouse_move(p);
                }
                ed.mouse_up(p)
            }
            Input::Right(x, y) => ed.right_click(clamp(x, y)),
            Input::Key(13, true)
                if !ctrl && ed.typing.is_some() && ed.fonts_open.is_none() && !ed.hex_typing() =>
            {
                ed.char(13)
            }
            Input::Key(vk, true) => ed.key(vk, ctrl, shift),
            Input::Key(vk, false) => ed.key_up(vk),
            Input::Printable(vk, text) => match ed.key(vk, ctrl, shift) {
                Event::None if !ctrl => type_text(ed, &text),
                event => event,
            },
            Input::Text(text) if !ctrl => type_text(ed, &text),
            Input::Scroll(delta) => ed.wheel(delta),
            Input::Tick if ed.next_tick().is_some() || ed.animated.get() => ed.tick(),
            _ => Event::None,
        };
        ed.decline_redaction("reading text isn't available on linux yet");
        let dirty = !ed.damage(&before).is_empty();
        Ok(match event {
            Event::Finish(output) => {
                let mode = match output {
                    Output::Default => Mode::Default,
                    Output::Copy => Mode::Copy,
                    Output::Save => Mode::Save,
                    Output::Upload | Output::Pin | Output::Text | Output::Scroll => return Ok(Action::None),
                };
                let (mut px, r, _) = ed.pixels(&self.bright, &Painter)?;
                for p in &mut px {
                    *p |= 0xff000000;
                }
                Action::Finish {
                    w: r.w as u32,
                    h: r.h as u32,
                    px,
                    mode,
                }
            }
            Event::Cancel => Action::Cancel,
            Event::None if !dirty => Action::None,
            _ => Action::Redraw,
        })
    }

    pub(crate) fn paint(&mut self, dst: &mut [u32]) -> Result<(), String> {
        let (w, h) = (self.bright.w, self.bright.h);
        if dst.len() != self.bright.pixels().len() {
            return Err("invalid picker buffer length".into());
        }
        if let Some(ed) = &mut self.editor {
            let font = UiFont(13. * self.scale);
            ed.render(&self.bright, &Painter, &font)?;
            let view = ed.view.as_ref().ok_or("missing rendered screenshot")?;
            dst.copy_from_slice(view.pixels());
            let mut result = Ok(());
            paint(dst, w, h, |c| result = ed.paint_overlay(c, ed.area, &font))?;
            result?;
        } else {
            for (p, src) in dst.iter_mut().zip(self.bright.pixels()) {
                *p = dim(*src);
            }
            let r = self.selection;
            if r.w > 0 && r.h > 0 {
                for y in r.y..r.bottom() {
                    let row = (y * w + r.x) as usize..(y * w + r.right()) as usize;
                    dst[row.clone()].copy_from_slice(&self.bright.pixels()[row]);
                }
                paint(dst, w, h, |c| {
                    c.rect_outline(
                        r.x as f32,
                        r.y as f32,
                        r.w as f32,
                        r.h as f32,
                        2.,
                        rgba(255, 255, 255, 1.),
                    )
                })?;
            }
        }
        for p in dst {
            *p |= 0xff000000;
        }
        Ok(())
    }
}

#[cfg(test)]
impl Picker {
    pub(crate) fn typing_fixture() -> Self {
        let mut picker = Self::new(800, 480, vec![0; 800 * 480], 1., &Config::default()).unwrap();
        picker.input(Input::Down(0, 0)).unwrap();
        picker.input(Input::Up(800, 480)).unwrap();
        picker.editor.as_mut().unwrap().start_typing((100, 100));
        picker
    }

    pub(crate) fn typed_text(&self) -> &str {
        let [super::Mark::Text { text, .. }] = self.editor.as_ref().unwrap().marks.as_slice()
        else {
            panic!("expected one text mark");
        };
        text
    }
}

#[cfg(test)]
mod tests {
    use super::super::Item;
    use super::*;
    use Input::*;

    fn frame() -> Vec<u32> {
        (0..1280 * 480)
            .map(|i| if i % 2 == 0 { 0xff123456 } else { 0xffabcdef })
            .collect()
    }

    fn picker() -> Picker {
        Picker::new(1280, 480, frame(), 4. / 3., &Config::default()).unwrap()
    }

    fn ctrl(value: bool) -> Input {
        Mods {
            ctrl: value,
            shift: false,
            alt: false,
        }
    }

    #[test]
    fn monitor_drag_finishes_before_annotation() {
        let mut p = picker();
        p.handle(Down(1400, 500), true).unwrap();
        assert!(matches!(
            p.handle(Up(3, -1), true).unwrap(),
            Action::Region(Rect {
                x: 3,
                y: 0,
                w: 1277,
                h: 480
            })
        ));
        assert!(p.selecting());
        p.handle(Down(0, 0), true).unwrap();
        assert!(matches!(p.handle(Up(1, 50), true).unwrap(), Action::Redraw));
        assert!(matches!(
            p.handle(Key(13, true), true).unwrap(),
            Action::Region(Rect {
                x: 0,
                y: 0,
                w: 1280,
                h: 480
            })
        ));
        for cancel in [Key(27, true), Right(20, 20)] {
            assert!(matches!(p.handle(cancel, true).unwrap(), Action::Cancel));
        }
    }

    #[test]
    fn reversed_drag_restores_frozen_pixels_and_exports_no_controls() {
        let mut p = picker();
        let mut dst = vec![0; 1280 * 480];
        p.paint(&mut dst).unwrap();
        assert_ne!(dst[0], 0xff123456);
        assert!(dst.iter().all(|v| v >> 24 == 255));
        p.input(Down(1400, 500)).unwrap();
        p.input(Move(-1, -1)).unwrap();
        p.paint(&mut dst).unwrap();
        assert_eq!(dst[1280 * 100 + 100], 0xff123456);
        p.input(Up(-1, -1)).unwrap();
        p.paint(&mut dst).unwrap();
        assert!(dst != frame());
        let Action::Finish {
            w: 1280,
            h: 480,
            px,
            mode: Mode::Default,
        } = p.input(Key(13, true)).unwrap()
        else {
            panic!()
        };
        assert!(px == frame());
    }

    #[test]
    fn empty_selection_does_not_finish() {
        let mut p = picker();
        p.input(Down(20, 30)).unwrap();
        p.input(Up(20, 50)).unwrap();
        assert!(matches!(p.input(Key(13, true)), Ok(Action::None)));
        assert!(matches!(p.input(Key(27, true)), Ok(Action::Cancel)));
    }

    #[test]
    fn configured_shortcut_and_wheel_draw_into_saved_crop() {
        use glint_core::config::toolbar::KeyKind;
        let mut cfg = Config {
            toolbar: vec![Slot::Tool(0)],
            ..Config::default()
        };
        cfg.toolbar_keys.set(0, KeyKind::Letter, Some(b'Q'));
        let mut p = Picker::new(1280, 480, frame(), 1., &cfg).unwrap();
        for event in [
            Down(50, 50),
            Up(850, 350),
            Key(0x51, true),
            Key(0x51, false),
            Scroll(120),
            Down(100, 100),
            Up(300, 100),
            Tick,
            ctrl(true),
        ] {
            p.input(event).unwrap();
        }
        let Action::Finish {
            w: 800,
            h: 300,
            px,
            mode: Mode::Save,
        } = p.input(Key(0x53, true)).unwrap()
        else {
            panic!()
        };
        assert_ne!(px[50 * 800 + 100], 0xff123456);
        assert!(matches!(picker().input(Right(5, 5)), Ok(Action::Cancel)));
    }

    #[test]
    fn toolbar_marks_and_effects_survive_redo_and_copy() {
        for tool in [
            Tool::Pen,
            Tool::Highlighter,
            Tool::Arrow,
            Tool::Rectangle,
            Tool::Blur,
            Tool::Pixelate,
            Tool::Text,
        ] {
            let mut p = picker();
            p.input(Down(100, 50)).unwrap();
            p.input(Up(1000, 350)).unwrap();
            let ed = p.editor.as_ref().unwrap();
            assert!(
                !ed.cells
                    .iter()
                    .any(|(i, _)| matches!(i, Item::Pin | Item::Upload))
            );
            let (_, r) = ed
                .cells
                .iter()
                .find(|(i, _)| *i == Item::Tool(tool))
                .unwrap();
            let (x, y) = (r.x + r.w / 2, r.y + r.h / 2);
            for input in [
                Down(x, y),
                Up(x, y),
                Down(240, 130),
                Move(370, 230),
                Up(370, 230),
            ] {
                p.input(input).unwrap();
            }
            if tool == Tool::Text {
                p.input(Text("Hello \u{1f601}".into())).unwrap();
                p.input(Key(27, true)).unwrap();
            }
            p.input(ctrl(true)).unwrap();
            p.input(Key(0x5a, true)).unwrap();
            assert!(p.editor.as_ref().unwrap().marks.is_empty());
            p.input(Key(0x59, true)).unwrap();
            let Action::Finish {
                w: 900,
                h: 300,
                px,
                mode: Mode::Copy,
            } = p.input(Key(0x43, true)).unwrap()
            else {
                panic!()
            };
            assert!(
                px.iter().any(|&v| v != 0xff123456 && v != 0xffabcdef),
                "{tool:?}"
            );
            assert!(px.iter().all(|v| v >> 24 == 255));
            assert_eq!(px[0], 0xff123456);
        }
    }
}
