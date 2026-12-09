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
}
