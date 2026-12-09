//! Afterglow's replay is already encoded. Write the MP4 directly so saving never enters
//! Media Foundation's sink-writer finalization wait.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use containr::mp4::{AudioCodec, MuxOptions, Muxer, PacketIn, SampleEntrySpec, TrackSpec, VisualCodec};
use containr::{ContainerColour, EditEntry, EditList, TrackKind};
use glint_core::clip::nal::parameter_sets;
use glint_core::record::Codec;
use glint_core::record::mix::RATE;
use glint_core::record::pipeline::{Packet, Stream};
use glint_core::record::replay::Clip;
use memchr::memmem::Finder;

const TIMESCALE: u32 = 10_000_000;

pub(super) fn write(mut clip: Clip, path: &Path) -> Result<(), String> {
    clip.packets.sort_unstable_by_key(|(_, packet)| packet.dts);
    let mut bounds = vec![None::<(&Packet, &Packet, i64)>; clip.streams.len()];
    for (index, packet) in &clip.packets {
        let end = packet.pts + packet.duration.max(1);
        let entry = bounds[*index].get_or_insert((packet, packet, end));
        entry.1 = packet;
        entry.2 = entry.2.max(end);
    }
    let file = File::options().read(true).write(true).truncate(true).open(path).map_err(|e| e.to_string())?;
    let options = MuxOptions { movie_timescale: TIMESCALE, ..MuxOptions::default() };
    let mut muxer = Muxer::new(file, options).map_err(|e| e.to_string())?;
    let mut tracks = Vec::with_capacity(clip.streams.len());
    for (stream, bounds) in clip.streams.into_iter().zip(bounds) {
        let Some((first, last, end)) = bounds else {
            tracks.push(None);
            continue;
        };
        let codec = match &stream {
            Stream::Video { config, .. } => Some(config.codec),
            Stream::Audio { .. } => None,
        };
        let mut spec = track_spec(stream, &first.data)?;
        let timescale = spec.timescale;
        let shift = first.dts - clip.start;
        if shift != 0 {
            let mut entries = Vec::with_capacity(2);
            if shift > 0 {
                entries.push(EditEntry {
                    segment_duration: shift as u64,
                    media_time: EditEntry::EMPTY_MEDIA_TIME,
                    media_rate: EditEntry::NORMAL_RATE,
                });
            }
            entries.push(EditEntry {
                segment_duration: (end - clip.start.max(first.dts)).max(1) as u64,
                media_time: ticks((-shift).max(0), timescale),
                media_rate: EditEntry::NORMAL_RATE,
            });
            spec.edit_list = EditList { movie_timescale: TIMESCALE, entries };
        }
        let id = muxer.add_track(spec).map_err(|e| e.to_string())?;
        tracks.push(Some((id, codec, first.dts, last.dts, timescale)));
    }

    let start_code = Finder::new(b"\x00\x00\x01");
    let mut converted = Vec::new();
    for (index, packet) in clip.packets {
        let (id, codec, first, last, timescale) = tracks[index].expect("a packet implies a track");
        let data = match codec {
            Some(codec) => sample(&start_code, codec, &packet.data, &mut converted)?,
            None => &packet.data,
        };
        let packet = PacketIn {
            data,
            pts: ticks(packet.pts - first, timescale),
            dts: ticks(packet.dts - first, timescale),
            duration: (packet.dts == last).then(|| ticks(packet.duration, timescale).max(1) as u64),
            sync: codec.is_none() || packet.key,
        };
        muxer.write_packet(id, &packet).map_err(|e| e.to_string())?;
    }
    muxer.finish().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())
}

fn ticks(hns: i64, timescale: u32) -> i64 {
    if timescale == TIMESCALE {
        return hns;
    }

    (hns * i64::from(timescale) + i64::from(TIMESCALE / 2)).div_euclid(i64::from(TIMESCALE))
}

fn track_spec(stream: Stream, first_packet: &[u8]) -> Result<TrackSpec, String> {
    match stream {
        Stream::Video { config, headers, matrix } => {
            let (codec, configuration) = video_config(config.codec, &headers, first_packet)?;
            let width = u16::try_from(config.width).map_err(|_| "video width exceeds the MP4 limit")?;
            let height = u16::try_from(config.height).map_err(|_| "video height exceeds the MP4 limit")?;
            let entry = SampleEntrySpec::Visual { codec, config: configuration, width, height };
            let mut spec = TrackSpec::new(TrackKind::Video, TIMESCALE, entry);
            spec.display_width = u32::from(width) << 16;
            spec.display_height = u32::from(height) << 16;
            spec.colour = Some(ContainerColour {
                primaries: Some(1),
                transfer: Some(1),
                matrix: Some(matrix.code() as u8),
                full_range: Some(false),
            });

            Ok(spec)
        }
        Stream::Audio { name, headers } => {
            let [asc_a, asc_b] = headers[..] else { return Err("expected an AAC-LC audio configuration".into()) };
            // ES descriptor, decoder configuration (192 kbit/s), AudioSpecificConfig and SLConfig.
            let config = vec![
                0, 0, 0, 0, 3, 25, 0, 1, 0, 4, 17, 0x40, 0x15, 0, 0, 0, 0, 2, 0xEE, 0, 0, 2, 0xEE, 0,
                5, 2, asc_a, asc_b, 6, 1, 2,
            ];
            let entry = SampleEntrySpec::Audio { codec: AudioCodec::Aac, config, channels: 2, sample_rate: RATE };
            let mut spec = TrackSpec::new(TrackKind::Audio, RATE, entry);
            spec.handler_name = name;

            Ok(spec)
        }
    }
}

fn nal_type(codec: Codec, unit: &[u8]) -> u8 {
    match codec {
        Codec::H264 => unit[0] & 31,
        Codec::Hevc => (unit[0] >> 1) & 63,
        Codec::Av1 => 0,
    }
}

fn video_config(codec: Codec, headers: &[u8], first_packet: &[u8]) -> Result<(VisualCodec, Vec<u8>), String> {
    let mut sets = parameter_sets(codec, headers);
    if sets.is_empty() {
        sets = parameter_sets(codec, first_packet);
    }
    let get = |kind| sets.iter().copied().find(|unit| nal_type(codec, unit) == kind);
    let mut config = Vec::new();
    let append = |set: &[u8], config: &mut Vec<u8>| -> Result<(), String> {
        let len = u16::try_from(set.len()).map_err(|_| "video parameter set exceeds the MP4 limit")?;
        config.extend_from_slice(&len.to_be_bytes());
        config.extend_from_slice(set);
        Ok(())
    };
    match codec {
        Codec::Av1 => Ok((VisualCodec::Av1, av1_config(headers, first_packet)?)),
        Codec::H264 => {
            let sps = get(7).ok_or("missing AVC sequence parameter set")?;
            let pps = get(8).ok_or("missing AVC picture parameter set")?;
            let [_, profile, compatibility, level] = *sps.first_chunk().ok_or("short AVC sequence parameter set")?;
            config.extend([1, profile, compatibility, level, 0xFF, 0xE1]);
            append(sps, &mut config)?;
            config.push(1);
            append(pps, &mut config)?;
            if matches!(profile, 100 | 110 | 122 | 144) {
                // Afterglow's encoders produce 8-bit 4:2:0.
                config.extend([0xFD, 0xF8, 0xF8, 0]);
            }

            Ok((VisualCodec::Avc, config))
        }
        Codec::Hevc => {
            let sps = get(33).ok_or("missing HEVC sequence parameter set")?;
            let mut rbsp = [0; 15];
            let mut written = 0;
            let mut zeros = 0;
            for &byte in sps {
                if zeros >= 2 && byte == 3 {
                    zeros = 0;
                    continue;
                }
                rbsp[written] = byte;
                written += 1;
                if written == rbsp.len() {
                    break;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
            }
            if written != rbsp.len() {
                return Err("short HEVC sequence parameter set".into());
            }
            let layers = ((rbsp[2] >> 1) & 7) + 1;
            let nested = rbsp[2] & 1;
            config.push(1);
            config.extend_from_slice(&rbsp[3..]);
            config.extend([0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0, (layers << 3) | (nested << 2) | 3, 3]);
            for kind in 32..=34 {
                let set = get(kind).ok_or("missing HEVC parameter set")?;
                config.extend([0x80 | kind, 0, 1]);
                append(set, &mut config)?;
            }

            Ok((VisualCodec::Hevc, config))
        }
    }
}

/// The `av1C` body for AV1: Media Foundation's sequence header OBUs (or the first keyframe's), in
/// an `AV1CodecConfigurationRecord` (marker and version, the sequence header's own fields, then
/// the sequence header OBU itself).
fn av1_config(headers: &[u8], first_packet: &[u8]) -> Result<Vec<u8>, String> {
    // drivers that hand over a whole av1C record already
    if headers.first() == Some(&0x81) && headers.len() >= 4 {
        return Ok(headers.to_vec());
    }
    let sequence = sequence_header(headers)
        .or_else(|| sequence_header(first_packet))
        .ok_or("missing AV1 sequence header")?;
    let fields = Av1Fields::parse(sequence).ok_or("short AV1 sequence header")?;
    let mut config = Vec::with_capacity(4 + sequence.len());
    config.push(0x81); // marker = 1, version = 1
    config.push((fields.profile << 5) | (fields.seq_level_idx_0 & 0x1F));
    config.push(
        (fields.seq_tier_0 << 7)
            | ((fields.high_bitdepth as u8) << 6)
            | ((fields.twelve_bit as u8) << 5)
            | ((fields.monochrome as u8) << 4)
            | ((fields.subsampling_x as u8) << 3)
            | ((fields.subsampling_y as u8) << 2)
            | (fields.chroma_sample_position & 3),
    );
    config.push(0); // no initial presentation delay
    config.extend_from_slice(sequence);
    Ok(config)
}

/// The first sequence header OBU in a low-overhead AV1 stream (header through payload).
fn sequence_header(data: &[u8]) -> Option<&[u8]> {
    let mut at = 0;
    while at < data.len() {
        if data.get(at..)?.starts_with(&[0, 0, 1]) {
            at += 3;
            continue;
        }
        if data.get(at..)?.starts_with(&[0, 0, 0, 1]) {
            at += 4;
            continue;
        }
        if data[at] == 0 {
            at += 1;
            continue;
        }
        let header = data[at];
        if header & 0x80 != 0 {
            return None;
        }
        let obu_type = (header >> 3) & 0x0F;
        let extension = header & 0x04 != 0;
        let sized = header & 0x02 != 0;
        let head = 1 + extension as usize;
        if !sized {
            return (obu_type == 1).then(|| &data[at..]);
        }
        let (size, leb) = leb128(data.get(at + head..)?)?;
        let end = at.checked_add(head + leb + size)?;
        let obu = data.get(at..end)?;
        if obu_type == 1 {
            return Some(obu);
        }
        at = end;
    }
    None
}

fn leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0u64;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte & 0x80 == 0 {
            return usize::try_from(value).ok().map(|value| (value, i + 1));
        }
    }
    None
}

/// The fields of a sequence header OBU that `av1C` repeats.
struct Av1Fields {
    profile: u8,
    seq_level_idx_0: u8,
    seq_tier_0: u8,
    high_bitdepth: bool,
    twelve_bit: bool,
    monochrome: bool,
    subsampling_x: bool,
    subsampling_y: bool,
    chroma_sample_position: u8,
}

impl Av1Fields {
    fn parse(obu: &[u8]) -> Option<Av1Fields> {
        let header = *obu.first()?;
        let extension = header & 0x04 != 0;
        if header & 0x02 == 0 {
            return None;
        }
        let head = 1 + extension as usize;
        let (size, leb) = leb128(obu.get(head..)?)?;
        let mut bits = Bits::new(obu.get(head + leb..head + leb + size)?);
        let profile = bits.read(3)? as u8;
        let _still_picture = bits.read(1)? != 0;
        let reduced = bits.read(1)? != 0;
        let (mut level, mut tier) = (0u8, 0u8);
        if reduced {
            level = bits.read(5)? as u8;
        } else {
            if bits.read(1)? != 0 {
                bits.skip(64)?; // num_units_in_display_tick, time_scale
                if bits.read(1)? != 0 {
                    bits.uvlc()?; // num_ticks_per_picture_minus_1
                }
                if bits.read(1)? != 0 {
                    bits.skip(5 + 32 + 5 + 5)?; // decoder_model_info
                }
            }
            let delay = bits.read(1)? != 0;
            for i in 0..=bits.read(5)? {
                bits.skip(12)?;
                let point_level = bits.read(5)? as u8;
                if i == 0 {
                    level = point_level;
                }
                if point_level > 7 {
                    let point_tier = bits.read(1)? as u8;
                    if i == 0 {
                        tier = point_tier;
                    }
                }
                if delay {
                    bits.skip(4)?;
                }
            }
        }
        let width_bits = bits.read(4)? + 1;
        let height_bits = bits.read(4)? + 1;
        bits.skip(width_bits + height_bits)?;
        if !reduced && bits.read(1)? != 0 {
            bits.skip(4 + 3)?; // frame id lengths
        }
        bits.skip(3)?; // 128×128 superblocks, filter intra, intra edge filter
        if !reduced {
            bits.skip(4)?; // interintra, masked, warped, dual filter
            let order_hint = bits.read(1)? != 0;
            if order_hint {
                bits.skip(2)?; // jnt comp, ref frame mvs
            }
            let choose_screen_content = bits.read(1)? != 0;
            let force_screen_content = if choose_screen_content { 2 } else { bits.read(1)? };
            if force_screen_content > 0 {
                let choose_integer_mv = bits.read(1)? != 0;
                if !choose_integer_mv {
                    bits.skip(1)?; // force integer mv
                }
            }
            if order_hint {
                bits.skip(3)?; // order hint bits
            }
        }
        bits.skip(3)?; // superres, cdef, restoration

        let high_bitdepth = bits.read(1)? != 0;
        let twelve_bit = if profile == 2 && high_bitdepth { bits.read(1)? != 0 } else { false };
        let monochrome = if profile == 1 { false } else { bits.read(1)? != 0 };
        let (mut primaries, mut transfer, mut matrix) = (2u32, 2u32, 2u32);
        if bits.read(1)? != 0 {
            primaries = bits.read(8)?;
            transfer = bits.read(8)?;
            matrix = bits.read(8)?;
        }
        let (mut subsampling_x, mut subsampling_y) = (false, false);
        let mut chroma_sample_position = 0;
        if monochrome {
            let _range = bits.read(1)?;
            subsampling_x = true;
            subsampling_y = true;
        } else if !(primaries == 1 && transfer == 13 && matrix == 0) {
            let _range = bits.read(1)?;
            match profile {
                0 => {
                    subsampling_x = true;
                    subsampling_y = true;
                }
                1 => {}
                _ if twelve_bit => {
                    subsampling_x = bits.read(1)? != 0;
                    subsampling_y = subsampling_x && bits.read(1)? != 0;
                }
                _ => {
                    subsampling_x = true;
                }
            }
            if subsampling_x && subsampling_y {
                chroma_sample_position = bits.read(2)? as u8;
            }
        }
        Some(Av1Fields {
            profile,
            seq_level_idx_0: level,
            seq_tier_0: tier,
            high_bitdepth,
            twelve_bit,
            monochrome,
            subsampling_x,
            subsampling_y,
            chroma_sample_position,
        })
    }
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data, at: 0 }
    }

    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = *self.data.get(self.at / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn skip(&mut self, count: u32) -> Option<()> {
        self.at = self.at.checked_add(count as usize)?;
        (self.at <= self.data.len() * 8).then_some(())
    }

    /// AV1's unsigned variable-length code.
    fn uvlc(&mut self) -> Option<u32> {
        let mut zeros = 0u32;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros >= 32 {
                return None;
            }
        }
        let rest = self.read(zeros)?;
        Some((1u32 << zeros) - 1 + rest)
    }
}

fn sample<'a>(finder: &Finder<'_>, codec: Codec, data: &[u8], output: &'a mut Vec<u8>) -> Result<&'a [u8], String> {
    if codec == Codec::Av1 {
        if data.is_empty() {
            return Err("video packet has no sample data".into());
        }
        // AV1 packets are already low-overhead OBUs, the samples MP4 stores.
        output.clear();
        output.extend_from_slice(data);
        return Ok(output);
    }
    let mut start = finder.find(data).filter(|&at| at <= 1).ok_or("expected an Annex B video packet")? + 3;
    output.clear();
    loop {
        let rest = &data[start..];
        let next = finder.find(rest);
        let end = next.map_or(rest.len(), |at| rest[..at].iter().rposition(|&b| b != 0).map_or(0, |at| at + 1));
        let unit = &rest[..end];
        if !unit.is_empty()
            && !matches!((codec, nal_type(codec, unit)), (Codec::H264, 7 | 8) | (Codec::Hevc, 32..=34))
        {
            output.extend_from_slice(&(unit.len() as u32).to_be_bytes());
            output.extend_from_slice(unit);
        }
        let Some(next) = next else { break };
        start += next + 3;
    }
    if output.is_empty() {
        return Err("video packet has no sample data".into());
    }

    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct BitWriter {
        bytes: Vec<u8>,
        at: u32,
    }

    impl BitWriter {
        fn put(&mut self, value: u32, count: u32) {
            for bit in (0..count).rev() {
                if self.at.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                let byte = self.bytes.last_mut().unwrap();
                *byte |= (((value >> bit) & 1) as u8) << (7 - self.at % 8);
                self.at += 1;
            }
        }
    }

    /// A 64×64 8-bit 4:2:0 Main profile sequence header OBU, after a temporal delimiter.
    fn av1_stream() -> Vec<u8> {
        let mut b = BitWriter::default();
        b.put(0, 3); // seq_profile: Main
        b.put(0, 1); // still_picture
        b.put(0, 1); // reduced_still_picture_header
        b.put(0, 1); // timing_info_present_flag
        b.put(0, 1); // initial_display_delay_present_flag
        b.put(0, 5); // operating_points_cnt_minus_1
        b.put(0, 12); // operating_point_idc[0]
        b.put(8, 5); // seq_level_idx[0]
        b.put(0, 1); // seq_tier[0] (levels above 7 carry one)
        b.put(5, 4); // frame_width_bits_minus_1
        b.put(5, 4); // frame_height_bits_minus_1
        b.put(63, 6); // max_frame_width_minus_1
        b.put(63, 6); // max_frame_height_minus_1
        b.put(0, 1); // frame_id_numbers_present_flag
        b.put(0, 3); // 128×128 superblocks, filter intra, intra edge filter
        b.put(0, 4); // interintra, masked, warped, dual filter
        b.put(0, 1); // enable_order_hint
        b.put(1, 1); // seq_choose_screen_content_tools
        b.put(1, 1); // seq_choose_integer_mv
        b.put(0, 3); // superres, cdef, restoration
        b.put(0, 1); // high_bitdepth
        b.put(0, 1); // mono_chrome
        b.put(0, 1); // color_description_present_flag
        b.put(0, 1); // color_range
        b.put(0, 2); // chroma_sample_position
        let payload = b.bytes;
        assert!(payload.len() < 0x80);
        let mut stream = vec![0x12, 0x00]; // temporal delimiter OBU, empty
        stream.extend_from_slice(&[0x0A, payload.len() as u8]);
        stream.extend_from_slice(&payload);
        stream
    }

    #[test]
    fn av1_config_carries_the_sequence_header_and_its_fields() {
        let stream = av1_stream();
        let config = av1_config(&[], &stream).unwrap();
        assert_eq!(config[0], 0x81, "marker and version");
        assert_eq!(config[1], 8, "Main profile, level 2.0");
        assert_eq!(config[2], 0x0C, "8-bit 4:2:0, chroma position unknown");
        assert_eq!(config[3], 0);
        assert!(config[4..].starts_with(&[0x0A]), "the sequence header OBU itself");
        assert_eq!(&config[4..], &stream[2..], "everything after the delimiter");
    }

    #[test]
    fn av1_config_reads_a_header_from_media_foundations_encoder() {
        // GLINT's AV1 encoder on an RTX 4080 at 640×360 (MF_MT_MPEG_SEQUENCE_HEADER).
        let header = [
            0x0A, 0x0F, 0x00, 0x00, 0x00, 0x42, 0x62, 0x7F, 0xB3, 0xF0, 0x00, 0x86, 0x64, 0x04, 0x04, 0x04, 0x10,
        ];
        let config = av1_config(&header, &[]).unwrap();
        assert_eq!(&config[..4], &[0x81, 0x08, 0x0C, 0x00], "Main profile level 2.0, 8-bit 4:2:0");
        assert_eq!(&config[4..], &header);
    }

    #[test]
    fn av1_config_takes_a_ready_record_or_the_first_samples_header() {
        let ready = [0x81, 8, 0x0C, 0];
        assert_eq!(av1_config(&ready, &[]).unwrap(), ready);

        let stream = av1_stream();
        let config = av1_config(&[], &stream).unwrap();
        assert_eq!(&config[4..], &stream[2..]);
        assert!(av1_config(&[], &[0x12, 0x00]).is_err(), "no sequence header anywhere");
    }

    #[test]
    fn av1_packets_are_samples_as_they_are() {
        let packet = [0x12u8, 0x00, 0x32, 0x02, 0xAA, 0xBB];
        let mut output = vec![9, 9, 9];
        let sample = sample(&Finder::new(b"\x00\x00\x01"), Codec::Av1, &packet, &mut output).unwrap();
        assert_eq!(sample, packet);
        assert_eq!(output, packet);
    }
}
