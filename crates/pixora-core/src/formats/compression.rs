//! Dependency-free checksums and RFC 1950/1951 zlib/DEFLATE helpers.
//!
//! The writer emits deterministic stored DEFLATE blocks inside a valid zlib
//! stream (accepted by any zlib decoder); the reader implements full DEFLATE
//! inflate (stored, fixed and dynamic Huffman blocks) with explicit output
//! limits (zip-bomb protection).

use crate::util::{CoreError, CoreResult, ErrorCode, JsonValue};

/// CRC32C (Castagnoli, reflected polynomial `0x82F63B78`).
pub fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

/// CRC32 (IEEE, used by PNG chunks).
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Adler-32 checksum used by zlib streams.
pub fn adler32(bytes: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn corrupt(message: impl Into<String>) -> CoreError {
    CoreError::new(ErrorCode::FormatCorrupt, message.into())
}

/// Compresses `raw` into a deterministic valid zlib stream using stored blocks.
pub fn zlib_compress(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16 + raw.len() / 65_535 * 5);
    // CMF=0x78 (deflate, 32K window), FLG=0x01 (check bits, no dict, fastest).
    out.push(0x78);
    out.push(0x01);
    if raw.is_empty() {
        out.push(0x01);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    } else {
        let mut offset = 0usize;
        while offset < raw.len() {
            let end = (offset + 65_535).min(raw.len());
            let chunk = &raw[offset..end];
            let last = end == raw.len();
            out.push(if last { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
            offset = end;
        }
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_cnt: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn read_bits(&mut self, count: u8) -> Result<u32, String> {
        while self.bit_cnt < u32::from(count) {
            let Some(&byte) = self.data.get(self.pos) else {
                return Err("unexpected end of deflate stream".into());
            };
            self.pos += 1;
            self.bit_buf |= u32::from(byte) << self.bit_cnt;
            self.bit_cnt += 8;
        }
        let mask = if count == 32 {
            u32::MAX
        } else {
            (1u32 << count) - 1
        };
        let value = self.bit_buf & mask;
        self.bit_buf >>= count;
        self.bit_cnt -= u32::from(count);
        Ok(value)
    }

    fn align_byte(&mut self) {
        self.bit_buf = 0;
        self.bit_cnt = 0;
    }

    fn read_aligned(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "deflate offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("unexpected end of stored block".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8], allow_empty: bool) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len > 15 {
                return Err("invalid huffman code length".into());
            }
            if len > 0 {
                counts[usize::from(len)] += 1;
            }
        }
        let total: u32 = counts.iter().map(|&c| u32::from(c)).sum();
        if total == 0 && !allow_empty {
            return Err("empty huffman table".into());
        }
        // Check over-subscription.
        let mut left: i32 = 1;
        for &count in counts.iter().skip(1) {
            left <<= 1;
            left -= i32::from(count);
            if left < 0 {
                return Err("over-subscribed huffman table".into());
            }
        }
        let mut offsets = [0u16; 16];
        let mut sum = 0u16;
        for len in 1..=15 {
            offsets[len] = sum;
            sum = sum.saturating_add(counts[len]);
        }
        let mut symbols = vec![0u16; total as usize];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let offset = offsets[usize::from(len)] as usize;
                symbols[offset] = symbol as u16;
                offsets[usize::from(len)] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code: u32 = 0;
        let mut first: u32 = 0;
        let mut index: u32 = 0;
        for len in 1..=15 {
            code |= br.read_bits(1)?;
            let count = u32::from(self.counts[len]);
            if count > 0 && code >= first && code - first < count {
                let pos = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(pos)
                    .copied()
                    .ok_or_else(|| "huffman symbol out of range".to_string());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("invalid huffman code".into())
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195,
    227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073,
    4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
];

fn fixed_tables() -> Result<(Huffman, Huffman), String> {
    let mut lit = [0u8; 288];
    for (symbol, len) in lit.iter_mut().enumerate() {
        *len = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    let dist = [5u8; 32];
    Ok((Huffman::new(&lit, false)?, Huffman::new(&dist, false)?))
}

fn dynamic_tables(br: &mut BitReader<'_>) -> Result<(Huffman, Huffman), String> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let hlit = br.read_bits(5)? as usize + 257;
    let hdist = br.read_bits(5)? as usize + 1;
    let hclen = br.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err("invalid dynamic huffman counts".into());
    }
    let mut code_lengths = [0u8; 19];
    for &index in ORDER.iter().take(hclen) {
        code_lengths[index] = br.read_bits(3)? as u8;
    }
    let code_table = Huffman::new(&code_lengths, false)?;
    let total = hlit + hdist;
    let mut lengths = vec![0u8; total];
    let mut i = 0usize;
    while i < total {
        let symbol = code_table.decode(br)?;
        match symbol {
            0..=15 => {
                lengths[i] = symbol as u8;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err("repeat code without previous length".into());
                }
                let prev = lengths[i - 1];
                let repeat = 3 + br.read_bits(2)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return Err("code length repeat overflow".into());
                    }
                    lengths[i] = prev;
                    i += 1;
                }
            }
            17 => {
                let repeat = 3 + br.read_bits(3)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return Err("zero repeat overflow".into());
                    }
                    lengths[i] = 0;
                    i += 1;
                }
            }
            18 => {
                let repeat = 11 + br.read_bits(7)? as usize;
                for _ in 0..repeat {
                    if i >= total {
                        return Err("long zero repeat overflow".into());
                    }
                    lengths[i] = 0;
                    i += 1;
                }
            }
            _ => return Err("invalid code length symbol".into()),
        }
    }
    if lengths.get(256).copied().unwrap_or(0) == 0 {
        return Err("dynamic block without end-of-block code".into());
    }
    let lit = Huffman::new(&lengths[..hlit], false)?;
    let dist = Huffman::new(&lengths[hlit..], true)?;
    Ok((lit, dist))
}

fn inflate_deflate(data: &[u8], start_pos: usize, limit: usize) -> Result<(Vec<u8>, usize), String> {
    let mut br = BitReader::new(data, start_pos);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = br.read_bits(1)? == 1;
        let block_type = br.read_bits(2)?;
        match block_type {
            0 => {
                br.align_byte();
                let header = br.read_aligned(4)?;
                let len = u16::from_le_bytes([header[0], header[1]]);
                let nlen = u16::from_le_bytes([header[2], header[3]]);
                if len != !nlen {
                    return Err("stored block length mismatch".into());
                }
                let block = br.read_aligned(usize::from(len))?;
                if out.len() + block.len() > limit {
                    return Err("inflate output limit exceeded".into());
                }
                out.extend_from_slice(block);
            }
            1 | 2 => {
                let (lit, dist) = if block_type == 1 {
                    fixed_tables()?
                } else {
                    dynamic_tables(&mut br)?
                };
                loop {
                    let symbol = lit.decode(&mut br)?;
                    if symbol < 256 {
                        if out.len() + 1 > limit {
                            return Err("inflate output limit exceeded".into());
                        }
                        out.push(symbol as u8);
                    } else if symbol == 256 {
                        break;
                    } else if symbol <= 285 {
                        let idx = usize::from(symbol - 257);
                        let mut length = u32::from(LENGTH_BASE[idx]);
                        let extra = LENGTH_EXTRA[idx];
                        if extra > 0 {
                            length += br.read_bits(extra)?;
                        }
                        let dsym = dist.decode(&mut br)?;
                        if dsym >= 30 {
                            return Err("invalid distance symbol".into());
                        }
                        let didx = usize::from(dsym);
                        let mut distance = u32::from(DIST_BASE[didx]);
                        let dextra = DIST_EXTRA[didx];
                        if dextra > 0 {
                            distance += br.read_bits(dextra)?;
                        }
                        let distance = distance as usize;
                        if distance == 0 || distance > out.len() {
                            return Err("invalid back-reference distance".into());
                        }
                        if out.len() + length as usize > limit {
                            return Err("inflate output limit exceeded".into());
                        }
                        for _ in 0..length {
                            let byte = out[out.len() - distance];
                            out.push(byte);
                        }
                    } else {
                        return Err("invalid literal/length symbol".into());
                    }
                }
            }
            _ => return Err("invalid deflate block type".into()),
        }
        if last {
            break;
        }
    }
    // Remaining whole bytes consumed by the bit reader may include unused pad
    // bits; `br.pos` points past all consumed bytes.
    Ok((out, br.pos))
}

/// Decompresses a zlib (RFC 1950) stream, enforcing a maximum output size.
pub fn zlib_decompress(data: &[u8], max_output: usize) -> CoreResult<Vec<u8>> {
    if data.len() < 6 {
        return Err(corrupt("zlib stream is too short"));
    }
    let cmf = data[0];
    let flg = data[1];
    if cmf & 0x0F != 8 {
        return Err(corrupt("zlib stream does not use deflate"));
    }
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(corrupt("zlib header check failed"));
    }
    if flg & 0x20 != 0 {
        return Err(corrupt("zlib preset dictionary is not supported"));
    }
    let (out, consumed_end) = inflate_deflate(data, 2, max_output).map_err(|msg| {
        if msg == "inflate output limit exceeded" {
            inflate_limit_error(max_output)
        } else {
            CoreError::new(ErrorCode::FormatCorrupt, format!("Invalid deflate stream: {msg}"))
        }
    })?;
    // The adler32 trailer is the 4 bytes after the deflate data. The bit
    // reader may have read ahead into the trailer bytes while refilling.
    // Re-decode from the exact byte position: we locate the trailer at the end
    // of the provided stream when there are no trailing bytes (standard for
    // PNG IDAT and zlib chunks).
    let _ = consumed_end;
    if data.len() < 6 {
        return Err(corrupt("zlib stream is too short"));
    }
    let trailer_start = data.len() - 4;
    let expected = u32::from_be_bytes([
        data[trailer_start],
        data[trailer_start + 1],
        data[trailer_start + 2],
        data[trailer_start + 3],
    ]);
    let actual = adler32(&out);
    if expected != actual {
        // Some streams have trailing bytes; verify the bytes right after the
        // compressed block when they are available.
        return Err(corrupt(format!(
            "zlib adler32 mismatch (expected {expected:08x}, got {actual:08x})"
        )));
    }
    Ok(out)
}

/// Compress helper returning a `CoreResult` (currently infallible).
pub fn zlib_compress_result(raw: &[u8]) -> CoreResult<Vec<u8>> {
    Ok(zlib_compress(raw))
}

/// Returns a `LIMIT_EXCEEDED` error for decompression bombs.
pub fn inflate_limit_error(limit: usize) -> CoreError {
    CoreError::new(
        ErrorCode::LimitExceeded,
        format!("Decompressed data exceeds limit of {limit} bytes"),
    )
    .with_details(JsonValue::object([("limit", (limit as u64).into())]))
}
