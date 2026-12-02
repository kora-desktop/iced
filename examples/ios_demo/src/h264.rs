//! Splits an H.264 Annex B stream into what a hardware decoder takes: the
//! parameter sets and one length-prefixed (AVCC) sample per frame.
#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

/// A stream ready for `CMSampleBuffer`s.
#[derive(Debug, Default)]
pub struct Clip {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// One sample per frame: each NAL unit prefixed with its 4-byte length.
    pub frames: Vec<Vec<u8>>,
}

const SLICE: u8 = 1;
const IDR: u8 = 5;
const SPS: u8 = 7;
const PPS: u8 = 8;

impl Clip {
    /// Parses an Annex B stream with one slice per frame.
    pub fn parse(stream: &[u8]) -> Self {
        let mut clip = Clip::default();
        let mut frame = Vec::new();

        for nal in nal_units(stream) {
            match nal[0] & 0x1f {
                SPS => clip.sps = nal.to_vec(),
                PPS => clip.pps = nal.to_vec(),
                kind => {
                    frame.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    frame.extend_from_slice(nal);

                    if kind == SLICE || kind == IDR {
                        clip.frames.push(std::mem::take(&mut frame));
                    }
                }
            }
        }

        clip
    }
}

/// The NAL units between start codes (`00 00 01` or `00 00 00 01`).
fn nal_units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;

    while i + 3 <= stream.len() {
        if stream[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }

    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&next| {
            // A 4-byte start code leaves its leading zero on the previous unit.
            let end = next - 3;
            if end > 0 && stream[end - 1] == 0 {
                end - 1
            } else {
                end
            }
        })
        .chain(std::iter::once(stream.len()))
        .collect();

    starts
        .into_iter()
        .zip(ends)
        .map(move |(start, end)| &stream[start..end])
        .filter(|nal| !nal.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_frames_and_parameter_sets() {
        let stream = [
            &[0, 0, 0, 1, 0x67, 1, 2][..],
            &[0, 0, 0, 1, 0x68, 3],
            &[0, 0, 1, 0x65, 4, 5, 0],
            &[0, 0, 0, 1, 0x06, 9],
            &[0, 0, 1, 0x41, 6],
        ]
        .concat();

        let clip = Clip::parse(&stream);

        assert_eq!(clip.sps, [0x67, 1, 2]);
        assert_eq!(clip.pps, [0x68, 3]);
        assert_eq!(
            clip.frames,
            [
                vec![0, 0, 0, 4, 0x65, 4, 5, 0],
                vec![0, 0, 0, 2, 0x06, 9, 0, 0, 0, 2, 0x41, 6],
            ]
        );
    }

    #[test]
    fn parses_the_bundled_clip() {
        let clip = Clip::parse(include_bytes!("../assets/clip.h264"));

        assert_eq!(clip.sps[0] & 0x1f, SPS);
        assert_eq!(clip.pps[0] & 0x1f, PPS);
        assert_eq!(clip.frames.len(), 120);
        assert_eq!(clip.frames[0][4] & 0x1f, IDR);
    }
}
