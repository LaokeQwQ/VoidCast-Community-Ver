//! DirectShow only accepts whole milliseconds at open time. The operator's
//! sample count stays untouched. In automatic mode FFmpeg reports the actual
//! source clock in its WAV header; it does not force an input or output rate.
use super::{AudioInputSource, DEVICE_FAILED, Issue};
use std::io::Read;

pub(super) fn period(source: &AudioInputSource) -> Result<u16, Issue> {
    if source.buffer_frames == 0 {
        return Ok(source.buffer_ms);
    }
    let rate = source.sample_rate_hz;
    if rate == 0 {
        return Err(Issue::translated(crate::msg::inputs::CHOOSE_ANALYSIS_RATE_SET_BUFFER_AUTO));
    }
    let ms = (source.buffer_frames * 1000 + rate / 2) / rate;
    Ok(ms.max(1) as u16)
}

pub(super) fn wave_rate(input: &mut impl Read) -> Result<u32, Issue> {
    let mut header = [0; 12];
    input.read_exact(&mut header).map_err(|_| DEVICE_FAILED)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(DEVICE_FAILED);
    }
    let mut rate = None;
    let mut scratch = [0; 4096];
    // FFmpeg can insert LIST, JUNK or fact. Bound both chunk count and size,
    // leave the first sample in the pipe, and never seek on a live stream.
    for _ in 0..16 {
        let mut chunk = [0; 8];
        input.read_exact(&mut chunk).map_err(|_| DEVICE_FAILED)?;
        if &chunk[..4] == b"data" {
            return rate.ok_or(DEVICE_FAILED);
        }
        let size = u32::from_le_bytes(chunk[4..].try_into().unwrap()) as usize;
        if size > scratch.len() {
            return Err(DEVICE_FAILED);
        }
        input
            .read_exact(&mut scratch[..size + size % 2])
            .map_err(|_| DEVICE_FAILED)?;
        if &chunk[..4] != b"fmt " {
            continue;
        }
        let f = &scratch[..size];
        if f.len() < 16 || rate.is_some() {
            return Err(DEVICE_FAILED);
        }
        let float = f[..2] == [3, 0]
            || (f.len() >= 40
                && f[..2] == [0xfe, 0xff]
                && f[24..40]
                    == [
                        3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
                    ]);
        let hz = u32::from_le_bytes(f[4..8].try_into().unwrap());
        if !float
            || f[2..4] != [1, 0]
            || f[12..16] != [4, 0, 32, 0]
            || !(8_000..=192_000).contains(&hz)
        {
            return Err(DEVICE_FAILED);
        }
        rate = Some(hz);
    }
    Err(DEVICE_FAILED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_input_reads_the_stream_clock_without_eating_the_first_sample() {
        let mut header = b"RIFF....WAVEJUNK\x01\0\0\0x\0fmt \x10\0\0\0\x03\0\x01\0".to_vec();
        header.extend(88_200u32.to_le_bytes());
        header.extend((88_200u32 * 4).to_le_bytes());
        header.extend(b"\x04\0\x20\0data\xff\xff\xff\xffabcd");
        let mut pipe = header.as_slice();
        assert_eq!(wave_rate(&mut pipe).unwrap(), 88_200);
        assert_eq!(pipe, b"abcd");
        header[30] = 1;
        assert!(wave_rate(&mut header.as_slice()).is_err());
        assert!(wave_rate(&mut &b"RIFF....WAVEJUNK\xff\xff\xff\xff"[..]).is_err());
    }
}
