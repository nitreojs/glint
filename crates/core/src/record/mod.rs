pub mod clicks;
pub mod effort;
pub mod keys;
pub mod mix;
pub mod mp4;
pub mod negotiate;
pub mod pipeline;
pub mod pointer;
pub mod preview;
pub mod replay;
pub mod timeline;
pub mod tracks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    /// The name users know it by.
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }

    /// Smallest region (even sizes) that records. H.264: Windows' software encoder's limit,
    /// which takes what the GPU's encoder refuses (NVIDIA's wants 146×50, measured on an RTX
    /// 5060 Ti), so it holds on any GPU. HEVC and AV1 have no software encoder: NVIDIA's limits,
    /// measured on the same card (AV1 takes 130×66); other GPUs may want more and say so when
    /// recording starts.
    pub fn min_size(self) -> (i32, i32) {
        match self {
            Codec::H264 => (34, 34),
            Codec::Hevc => (130, 34),
            Codec::Av1 => (130, 66),
        }
    }

    /// The highest quantizer the encoder takes: HEVC's scale stops at 51 like H.264's, AV1's at
    /// 63 (Windows maps it onto AV1's 0-255 qindex).
    pub fn max_qp(self) -> u32 {
        match self {
            Codec::H264 | Codec::Hevc => 51,
            Codec::Av1 => 63,
        }
    }

    /// `quality`, on H.264's 0-51 scale, as this codec's own quantizer: AV1's scale runs to 63, so
    /// the same relative quality lands a little higher (18 -> 22, 28 -> 35).
    pub fn qp(self, quality: u32) -> u32 {
        let quality = quality.min(51);
        ((f64::from(quality) * f64::from(self.max_qp()) / 51.0).round() as u32).min(self.max_qp())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_on_h264s_scale_is_this_codecs_quantizer() {
        assert_eq!(Codec::H264.qp(18), 18);
        assert_eq!(Codec::Hevc.qp(28), 28, "hevc's scale is h.264's");
        assert_eq!(Codec::Av1.qp(0), 0);
        assert_eq!(Codec::Av1.qp(18), 22, "near-lossless on av1's longer scale");
        assert_eq!(Codec::Av1.qp(22), 27, "the balanced preset");
        assert_eq!(Codec::Av1.qp(28), 35, "the smaller preset");
        assert_eq!(Codec::Av1.qp(51), 63);
        assert_eq!(Codec::Av1.qp(70), 63, "past the scale it stays at its end");
    }
}
