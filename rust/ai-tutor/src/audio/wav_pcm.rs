//! Byte-level contract shared with the browser's Omni WAV validator.
pub(crate) const RATE: u32 = 24_000;
pub(crate) const MAX_PCM_BYTES: usize = RATE as usize * 2 * 90;
const MAX_CONTAINER_OVERHEAD: usize = 65_536;
pub(crate) const MAX_WAV_BYTES: usize = MAX_PCM_BYTES + MAX_CONTAINER_OVERHEAD;
pub(crate) const MAX_WAV_BASE64: usize = MAX_WAV_BYTES.div_ceil(3) * 4;

/// Returns non-silent, decodable PCM frames. This is a media fact, never a
/// playback receipt. Optional padded RIFF metadata is counted in the same bound.
pub(crate) fn validate(bytes: &[u8]) -> Result<usize, &'static str> {
    samples(bytes).map(|pcm| pcm.len() / 2)
}

pub(super) fn samples(bytes: &[u8]) -> Result<&[u8], &'static str> {
    if !(44..=MAX_WAV_BYTES).contains(&bytes.len())
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WAVE"
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize != bytes.len() - 8
    {
        return Err("omni_audio_container");
    }
    let mut rest = &bytes[12..];
    let mut format = false;
    let mut pcm_bytes = None;
    let mut chunks = 0;
    while !rest.is_empty() {
        chunks += 1;
        let header = rest.get(..8).ok_or("omni_audio_chunk")?;
        let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let payload = &rest[8..];
        let chunk = payload.get(..len).ok_or("omni_audio_chunk")?;
        rest = payload
            .get(len..)
            .and_then(|tail| tail.get(len % 2..))
            .ok_or("omni_audio_chunk")?;
        if chunks > 128 {
            return Err("omni_audio_chunk_limit");
        }
        match &header[..4] {
            b"fmt " => {
                if format
                    || !(len == 16 || (len == 18 && chunk[16..] == [0, 0]))
                    || chunk[..4] != [1, 0, 1, 0]
                    || chunk[4..8] != RATE.to_le_bytes()
                    || chunk[8..12] != (RATE * 2).to_le_bytes()
                    || chunk[12..16] != [2, 0, 16, 0]
                {
                    return Err("omni_audio_format");
                }
                format = true;
            }
            b"data" => {
                if !format || pcm_bytes.is_some() || len == 0 || len % 2 != 0 || len > MAX_PCM_BYTES
                {
                    return Err("omni_audio_data");
                }
                if !chunk.iter().any(|byte| *byte != 0) {
                    return Err("omni_audio_silent");
                }
                pcm_bytes = Some(chunk);
            }
            _ => {}
        }
    }
    let pcm = pcm_bytes.ok_or("omni_audio_data")?;
    if bytes.len() - pcm.len() > MAX_CONTAINER_OVERHEAD {
        return Err("omni_audio_metadata_limit");
    }
    Ok(pcm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(data);
        if data.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    fn riff(chunks: &[&[u8]]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        for chunk in chunks {
            bytes.extend_from_slice(chunk);
        }
        let len = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        bytes
    }

    fn fmt() -> Vec<u8> {
        let mut pcm = vec![1, 0, 1, 0];
        pcm.extend(RATE.to_le_bytes());
        pcm.extend((RATE * 2).to_le_bytes());
        pcm.extend([2, 0, 16, 0]);
        chunk(b"fmt ", &pcm)
    }

    #[test]
    fn playable_wav_checks_real_fmt_data_padding_and_signal() {
        let f = fmt();
        let d = chunk(b"data", &[0, 0, 0x00, 0x80]);
        let extra = chunk(b"JUNK", b"x");
        assert_eq!(validate(&riff(&[&extra, &f, &d, &extra])), Ok(2));
        for bytes in [
            riff(&[&d, &f]),
            riff(&[&f, &f, &d]),
            riff(&[&f, &d, &d]),
            riff(&[&f]),
            riff(&[&f, &chunk(b"data", &[0, 0])]),
            riff(&[&f, &chunk(b"data", &[1])]),
            riff(&[&f, &d, &extra[..9]]),
        ] {
            assert!(validate(&bytes).is_err());
        }
        for (offset, bad) in [(8, 3), (10, 2), (12, 5), (16, 11), (20, 4), (22, 8)] {
            let mut invalid = f.clone();
            invalid[offset] = bad;
            assert_eq!(validate(&riff(&[&invalid, &d])), Err("omni_audio_format"));
        }
    }

    #[test]
    fn wav_duration_and_container_have_independent_bounds() {
        let f = fmt();
        let d = chunk(b"data", &vec![1; MAX_PCM_BYTES]);
        assert_eq!(validate(&riff(&[&f, &d])), Ok(MAX_PCM_BYTES / 2));
        assert!(validate(&riff(&[&f, &chunk(b"data", &vec![1; MAX_PCM_BYTES + 2])])).is_err());
        assert!(
            validate(&riff(&[
                &f,
                &chunk(b"data", &[1, 0]),
                &chunk(b"JUNK", &vec![0; MAX_CONTAINER_OVERHEAD])
            ]))
            .is_err()
        );
        let mut mismatch = riff(&[&f, &d]);
        mismatch[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(validate(&mismatch).is_err());
        assert!(MAX_WAV_BASE64 < 6 * 1024 * 1024);
    }
}
