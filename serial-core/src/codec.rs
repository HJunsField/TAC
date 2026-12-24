use crate::{ErrorCode, SerialError, SerialResult, MAX_SEND_BYTES};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineEnding { None, Cr, Lf, CrLf }
impl LineEnding {
    pub fn bytes(self) -> &'static [u8] {
        match self { Self::None => b"", Self::Cr => b"\r", Self::Lf => b"\n", Self::CrLf => b"\r\n" }
    }
    pub(crate) fn at_end(self, data: &[u8], end: usize) -> bool {
        let sep = self.bytes();
        !sep.is_empty() && end >= sep.len() && end <= data.len()
            && &data[end - sep.len()..end] == sep
    }
}

/// Strict ASCII, including ASCII control bytes already provided explicitly.
/// UTF-8/custom encoding belongs to an explicit future selection; never coerce.
pub fn encode_ascii(text: &str, ending: LineEnding) -> SerialResult<Vec<u8>> {
    if !text.is_ascii() {
        return Err(SerialError::new(ErrorCode::InvalidPayload, "Text mode requires ASCII; select a permitted encoding explicitly."));
    }
    if text.len() > MAX_SEND_BYTES.saturating_sub(ending.bytes().len()) {
        return Err(SerialError::new(ErrorCode::TooLarge, "Serial text exceeds the bounded send size."));
    }
    let mut out = Vec::with_capacity(text.len() + ending.bytes().len());
    out.extend_from_slice(text.as_bytes()); out.extend_from_slice(ending.bytes());
    Ok(out)
}

fn nibble(x: u8) -> Option<u8> {
    match x { b'0'..=b'9' => Some(x - b'0'), b'a'..=b'f' => Some(x - b'a' + 10),
        b'A'..=b'F' => Some(x - b'A' + 10), _ => None }
}
/// Accept contiguous even-length HEX groups separated by ASCII whitespace.
/// Reject odd groups, prefixes, punctuation and partial bytes, and never append
/// line endings to a binary transmission.
pub fn decode_hex(text: &str) -> SerialResult<Vec<u8>> {
    // Before any allocation, limit presentation input including separators.
    if text.len() > MAX_SEND_BYTES * 4 {
        return Err(SerialError::new(ErrorCode::TooLarge, "Hex input exceeds the bounded presentation size."));
    }
    let invalid = || SerialError::new(ErrorCode::InvalidPayload, "Hex requires complete byte pairs, with optional ASCII whitespace.");
    let mut out = Vec::with_capacity((text.len()/2).min(MAX_SEND_BYTES));
    for group in text.split_ascii_whitespace() {
        let g = group.as_bytes();
        if g.len() % 2 != 0 { return Err(invalid()); }
        for pair in g.chunks_exact(2) {
            if out.len() >= MAX_SEND_BYTES { return Err(SerialError::new(ErrorCode::TooLarge, "Hex payload exceeds the bounded send size.")); }
            out.push((nibble(pair[0]).ok_or_else(invalid)? << 4) | nibble(pair[1]).ok_or_else(invalid)?);
        }
    }
    if out.is_empty() { return Err(invalid()); }
    Ok(out)
}

/// A byte-indexed row. Nonprintable bytes use '.' and one char per raw byte.
/// Frontend selections must use offset/byte indices, not rendered char columns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderRow {
    pub offset: u64,
    pub hex: Vec<[u8;2]>,
    pub ascii: String,
}
pub fn render_rows(bytes: &[u8], offset: u64) -> SerialResult<Vec<RenderRow>> {
    if bytes.len()>MAX_SEND_BYTES || offset.checked_add(bytes.len() as u64).is_none() {
        return Err(SerialError::new(ErrorCode::TooLarge,"Render page exceeds bounded size or offset range."));
    }
    const HEX: &[u8;16] = b"0123456789ABCDEF";
    // A single actor event is at most 4096 bytes; this function may also
    // render bounded log pages provided by the consumer.
    Ok(bytes.chunks(16).enumerate().map(|(i, row)| RenderRow {
        offset: offset+(i*16) as u64,
        hex: row.iter().map(|b| [HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]).collect(),
        ascii: row.iter().map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { '.' }).collect(),
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn ascii_and_binary_exactness() {
        assert_eq!(encode_ascii("OK",LineEnding::CrLf).unwrap(), b"OK\r\n");
        assert_eq!(encode_ascii("",LineEnding::Cr).unwrap(), b"\r");
        assert_eq!(encode_ascii("x",LineEnding::Lf).unwrap(),b"x\n");
        assert_eq!(encode_ascii("x",LineEnding::None).unwrap(),b"x");
        assert!(encode_ascii("한",LineEnding::CrLf).is_err());
        assert_eq!(decode_hex("00 ff\nA1B2").unwrap(), [0,255,161,178]);
        for bad in ["","A","A B","0x01","AA:BB","GG","AA\u{a0}BB","1_2"] { assert!(decode_hex(bad).is_err(), "{bad}"); }
    }
    #[test] fn row_alignment_and_limits() {
        let rows=render_rows(&[0,0x21,0xff,0x7f,0x41],100).unwrap();
        assert_eq!(rows[0].offset,100); assert_eq!(rows[0].ascii,".!..A");
        assert_eq!(rows[0].hex[2],*b"FF");
        let rows=render_rows(&[b'A';33],42).unwrap();
        assert_eq!(rows.iter().map(|r|r.offset).collect::<Vec<_>>(),[42,58,74]);
        assert!(rows.iter().all(|r|r.hex.len()==r.ascii.len()));
        assert!(encode_ascii(&"A".repeat(MAX_SEND_BYTES),LineEnding::CrLf).is_err());
        assert!(render_rows(&[1,2],u64::MAX).is_err());
        assert!(render_rows(&vec![1;MAX_SEND_BYTES+1],0).is_err());
        assert!(decode_hex(&"00".repeat(MAX_SEND_BYTES+1)).is_err());
    }
}
