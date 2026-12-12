use eframe::egui::{Context, Event, Id};
use glint_core::clip::edit::{FULL_VOLUME, GainRange, Lane};
use glint_core::clip::math::Range;
use glint_ui::widgets::{ease, motion};

const DURATION: f64 = 0.16;

enum Target {
    Fade(i64),
    Line {
        clip: Option<u32>,
        lane: usize,
        range: Range,
        volume: u16,
    },
}

pub(super) struct SoundReset {
    id: Id,
    target: Target,
    start: f64,
    remaining: f32,
}

impl SoundReset {
    fn start(ctx: &Context, id: Id, target: Target) -> Option<Self> {
        if !motion() {
            return None;
        }

        ctx.request_repaint();

        Some(Self {
            id,
            target,
            start: ctx.input(|i| i.time),
            remaining: 1.0,
        })
    }

    pub(super) fn fade(ctx: &Context, id: Id, length: i64) -> Option<Self> {
        Self::start(ctx, id, Target::Fade(length))
    }

    pub(super) fn line(
        ctx: &Context,
        id: Id,
        clip: Option<u32>,
        lane: usize,
        range: Range,
        volume: u16,
    ) -> Option<Self> {
        Self::start(
            ctx,
            id,
            Target::Line {
                clip,
                lane,
                range,
                volume,
            },
        )
    }

    pub(super) fn hold_line(&mut self, id: Id) {
        if matches!(self.target, Target::Line { .. }) {
            self.id = id;
        }
    }

    pub(super) fn advance(&mut self, ctx: &Context, now: f64) -> bool {
        if !motion() {
            return false;
        }

        if matches!(self.target, Target::Line { .. }) && ctx.input(|i| i.pointer.primary_pressed())
        {
            return true;
        }

        if ctx
            .read_response(self.id)
            .is_some_and(|r| r.is_pointer_button_down_on())
        {
            return !matches!(self.target, Target::Fade(_)) || !ctx.is_being_dragged(self.id);
        }

        if ctx.input(|i| {
            i.pointer.any_down()
                || i.pointer.any_released()
                || i.events
                    .iter()
                    .any(|e| matches!(e, Event::Key { pressed: true, .. }))
        }) {
            return false;
        }

        let progress = (now - self.start) / DURATION;
        if progress >= 1.0 {
            return false;
        }

        self.remaining = 1.0 - ease(progress as f32);
        ctx.request_repaint();

        true
    }

    pub(super) fn fade_length(&self, id: Id) -> Option<i64> {
        let Target::Fade(length) = self.target else {
            return None;
        };

        (self.id == id).then(|| (length as f64 * f64::from(self.remaining)).round() as i64)
    }

    pub(super) fn preview(&self, key: Option<u32>, index: usize, lane: &Lane) -> Option<Lane> {
        let Target::Line {
            clip,
            lane: k,
            range,
            volume,
        } = self.target
        else {
            return None;
        };

        if clip != key || k != index {
            return None;
        }

        let i = lane.gains.partition_point(|g| g.range.end <= range.start);
        if lane.gains.get(i).is_some_and(|g| g.range.start < range.end) {
            return None;
        }

        let full = f32::from(FULL_VOLUME);
        let volume = (full + (f32::from(volume) - full) * self.remaining).round() as u16;
        let mut gains = lane.gains.to_vec();
        gains.insert(
            i,
            GainRange {
                range,
                volume,
                muted: false,
            },
        );
        let mut preview = lane.clone();
        preview.gains = gains.into();

        Some(preview)
    }
}
