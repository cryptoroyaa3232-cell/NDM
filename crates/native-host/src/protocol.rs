use std::io::{self, Read, Write};

/// Largest message accepted from the browser. A request is a few hundred bytes
/// plus cookies; anything bigger is a bug or an attack.
pub const MAX_INCOMING: usize = 256 * 1024;

/// Reads one native-messaging frame: a 4-byte little-endian length, then JSON.
pub fn read_message(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_INCOMING {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("message length {len} is not allowed")));
    }
    let mut body = vec![0u8; len];
    input.read_exact(&mut body)?;
    Ok(body)
}

/// Writes one frame. Browsers accept at most 1 MiB from a host.
pub fn write_message(out: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "reply too large"));
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(&bytes)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &serde_json::json!({"ok": true})).unwrap();
        assert_eq!(&buf[..4], &(buf.len() as u32 - 4).to_le_bytes());
        let body = read_message(&mut &buf[..]).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["ok"], true);
    }

    #[test]
    fn empty_oversized_and_truncated_frames_are_refused() {
        assert!(read_message(&mut &0u32.to_le_bytes()[..]).is_err());
        assert!(read_message(&mut &(MAX_INCOMING as u32 + 1).to_le_bytes()[..]).is_err());
        let mut short = 10u32.to_le_bytes().to_vec();
        short.extend_from_slice(b"abc");
        assert!(read_message(&mut &short[..]).is_err());
        assert!(read_message(&mut &[1u8, 2][..]).is_err());
    }
}
