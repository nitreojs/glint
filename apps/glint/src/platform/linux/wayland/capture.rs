use super::*;
use smithay_client_toolkit::shm::raw::RawPool;
use wayland_client::{Proxy, WEnum, protocol::wl_buffer::WlBuffer};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    Event, Flags, ZwlrScreencopyFrameV1,
};
use wl_shm::Format;

pub(super) struct Layout {
    width: u32,
    height: u32,
    stride: usize,
    format: Format,
}

impl Layout {
    pub(super) fn new(
        width: u32,
        height: u32,
        stride: u32,
        format: Format,
    ) -> Result<Self, String> {
        if width == 0
            || height == 0
            || width > stride / 4
            || u64::from(stride) * u64::from(height) > 512 * 1024 * 1024
        {
            return Err("invalid wayland frame dimensions".into());
        }
        match format {
            Format::Argb8888
            | Format::Xrgb8888
            | Format::Abgr8888
            | Format::Xbgr8888
            | Format::Argb2101010
            | Format::Xrgb2101010
            | Format::Abgr2101010
            | Format::Xbgr2101010 => Ok(Self {
                width,
                height,
                stride: stride as usize,
                format,
            }),
            _ => Err(format!("unsupported wayland frame format: {format:?}")),
        }
    }

    fn len(&self) -> usize {
        self.stride * self.height as usize
    }

    pub(super) fn decode(&self, bytes: &[u8], invert: bool) -> Result<Vec<u32>, String> {
        let rows = bytes
            .get(..self.len())
            .ok_or("short wayland frame")?
            .chunks_exact(self.stride);
        let swap = matches!(
            self.format,
            Format::Abgr8888 | Format::Xbgr8888 | Format::Abgr2101010 | Format::Xbgr2101010
        );
        let ten = matches!(
            self.format,
            Format::Argb2101010 | Format::Xrgb2101010 | Format::Abgr2101010 | Format::Xbgr2101010
        );
        let mut pixels = Vec::with_capacity(self.width as usize * self.height as usize);
        for y in 0..self.height as usize {
            let row = if invert { rows.len() - 1 - y } else { y };
            let start = row * self.stride;
            for &word in bytes[start..start + self.width as usize * 4]
                .as_chunks::<4>()
                .0
            {
                let mut p = u32::from_ne_bytes(word);
                if ten {
                    p = ((p >> 6) & 0xff0000) | ((p >> 4) & 0xff00) | ((p >> 2) & 0xff);
                }
                if swap {
                    p = ((p & 255) << 16) | (p & 0xff00) | ((p >> 16) & 255);
                }
                pixels.push(0xff000000 | p);
            }
        }
        Ok(pixels)
    }
}

#[derive(Default)]
pub(super) struct Frame {
    layout: Option<Layout>,
    memory: Option<(RawPool, WlBuffer)>,
    inverted: bool,
    pub image: Option<Image>,
}

pub(super) struct Image {
    pub size: (u32, u32),
    pub pixels: Vec<u32>,
}

impl Frame {
    fn event(
        &mut self,
        frame: &ZwlrScreencopyFrameV1,
        event: Event,
        shm: &Shm,
        qh: &QueueHandle<Host>,
    ) -> Result<(), String> {
        match event {
            Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                let WEnum::Value(format) = format else {
                    return Err("unknown wayland frame format".into());
                };
                self.layout = Some(Layout::new(width, height, stride, format)?);
                if frame.version() >= 3 {
                    return Ok(());
                }
            }
            // Version 3 announces both DMA-BUF and shm options before copy is legal.
            Event::BufferDone => {}
            Event::Flags { flags } => {
                self.inverted = matches!(flags,WEnum::Value(f) if f.contains(Flags::YInvert));
                return Ok(());
            }
            Event::Ready { .. } => {
                let (mut pool, buffer) =
                    self.memory.take().ok_or("missing wayland frame buffer")?;
                buffer.destroy();
                frame.destroy();
                let layout = self.layout.take().ok_or("missing wayland frame layout")?;
                self.image = Some(Image {
                    size: (layout.width, layout.height),
                    pixels: layout.decode(pool.mmap(), self.inverted)?,
                });
                return Ok(());
            }
            Event::Failed => return Err("wayland screen capture failed or was denied".into()),
            _ => return Ok(()),
        }
        let l = self
            .layout
            .as_ref()
            .ok_or("compositor did not offer shared memory for capture")?;
        let mut pool = RawPool::new(l.len(), shm).map_err(error)?;
        let buffer = pool.create_buffer(
            0,
            l.width as i32,
            l.height as i32,
            l.stride as i32,
            l.format,
            (),
            qh,
        );
        frame.copy(&buffer);
        self.memory = Some((pool, buffer));
        Ok(())
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for Host {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: Event,
        index: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if state.result.is_none()
            && let Err(e) = state.frames[*index].event(frame, event, &state.shm, qh)
        {
            state.result = Some(Err(e));
        }
    }
}

wayland_client::delegate_noop!(Host: ignore WlBuffer);
