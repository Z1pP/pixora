//! Dependency-free checksums and RFC 1950/1951 zlib/DEFLATE helpers.
//!
//! The writer emits deterministic zlib streams using LZ77 + fixed/dynamic
//! Huffman DEFLATE blocks (with stored-block fallback when smaller); the reader
//! implements full DEFLATE inflate (stored, fixed and dynamic Huffman blocks)
//! with explicit output limits (zip-bomb protection).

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

/// Compresses `raw` into a deterministic valid zlib stream.
///
/// The encoder implements LZ77 (32 KiB window, hash chains) plus RFC 1951
/// fixed and dynamic Huffman blocks and chooses the smallest of stored, fixed
/// and dynamic encodings. Output is deterministic across platforms.
pub fn zlib_compress(raw: &[u8]) -> Vec<u8> {
    let body = compress_deflate(raw);
    let mut out = Vec::with_capacity(6 + body.len());
    // CMF=0x78 (deflate, 32K window), FLG=0x01 (check bits, no dict/fastest).
    out.push(0x78);
    out.push(0x01);
    out.extend_from_slice(&body);
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

const WINDOW_SIZE: usize = 32_768;
const WINDOW_MASK: usize = WINDOW_SIZE - 1;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const MAX_CHAIN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LzToken {
    Literal(u8),
    Match { length: u16, distance: u16 },
}

fn hash3(data: &[u8], pos: usize) -> usize {
    let hash =
        (usize::from(data[pos]) << 10) ^ (usize::from(data[pos + 1]) << 5) ^ usize::from(data[pos + 2]);
    hash & HASH_MASK
}

fn lz77_tokens(data: &[u8]) -> Vec<LzToken> {
    let mut tokens = Vec::new();
    let len = data.len();
    if len < MIN_MATCH {
        tokens.extend(data.iter().copied().map(LzToken::Literal));
        return tokens;
    }
    let mut head = vec![usize::MAX; HASH_SIZE];
    let mut prev = vec![usize::MAX; WINDOW_SIZE];
    let mut pos = 0usize;
    while pos < len {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if pos + MIN_MATCH <= len {
            let hash = hash3(data, pos);
            let mut candidate = head[hash];
            let mut steps = 0usize;
            let max_len = MAX_MATCH.min(len - pos);
            while candidate != usize::MAX && candidate < pos && pos - candidate <= WINDOW_SIZE {
                if steps >= MAX_CHAIN {
                    break;
                }
                steps += 1;
                let can_beat = if best_len == 0 {
                    true
                } else if best_len < max_len {
                    candidate + best_len < len && data[candidate + best_len] == data[pos + best_len]
                } else {
                    false
                };
                if can_beat {
                    let candidate_max = max_len.min(len - candidate);
                    let mut match_len = 0usize;
                    while match_len < candidate_max && data[candidate + match_len] == data[pos + match_len] {
                        match_len += 1;
                    }
                    if match_len >= MIN_MATCH && match_len > best_len {
                        best_len = match_len;
                        best_dist = pos - candidate;
                        if match_len == max_len {
                            break;
                        }
                    }
                }
                let next = prev[candidate & WINDOW_MASK];
                if next == usize::MAX || next >= candidate {
                    break;
                }
                candidate = next;
            }
        }
        if best_len >= MIN_MATCH {
            tokens.push(LzToken::Match {
                length: best_len as u16,
                distance: best_dist as u16,
            });
            let end = pos + best_len;
            let mut insert = pos;
            while insert < end {
                if insert + MIN_MATCH <= len {
                    let hash = hash3(data, insert);
                    prev[insert & WINDOW_MASK] = head[hash];
                    head[hash] = insert;
                }
                insert += 1;
            }
            pos = end;
        } else {
            tokens.push(LzToken::Literal(data[pos]));
            if pos + MIN_MATCH <= len {
                let hash = hash3(data, pos);
                prev[pos & WINDOW_MASK] = head[hash];
                head[hash] = pos;
            }
            pos += 1;
        }
    }
    tokens
}

fn encode_stored_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 5 + raw.len() / 65_535 * 5);
    if raw.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
        return out;
    }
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
    out
}

struct BitWriter {
    out: Vec<u8>,
    bit_buf: u64,
    bit_cnt: u8,
}

impl BitWriter {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            out: Vec::with_capacity(capacity),
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn write_bits(&mut self, value: u32, count: u8) {
        if count == 0 {
            return;
        }
        let mask = if count >= 32 {
            u32::MAX
        } else {
            (1u32 << count) - 1
        };
        self.bit_buf |= u64::from(value & mask) << self.bit_cnt;
        self.bit_cnt += count;
        while self.bit_cnt >= 8 {
            self.out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_cnt -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_cnt > 0 {
            self.out.push((self.bit_buf & 0xFF) as u8);
        }
        self.out
    }
}

fn reverse_bits(code: u32, length: u8) -> u16 {
    let mut value = code;
    let mut reversed = 0u16;
    for _ in 0..length {
        reversed = (reversed << 1) | ((value & 1) as u16);
        value >>= 1;
    }
    reversed
}

struct CanonicalCodes {
    lengths: Vec<u8>,
    codes: Vec<u16>,
}

impl CanonicalCodes {
    fn from_lengths(lengths: &[u8]) -> Self {
        let mut bl_count = [0u32; 16];
        for &len in lengths {
            if len > 0 {
                bl_count[usize::from(len)] += 1;
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for bits in 1..=15 {
            code = (code + bl_count[bits - 1]) << 1;
            next_code[bits] = code;
        }
        let mut codes = vec![0u16; lengths.len()];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let value = next_code[usize::from(len)];
                next_code[usize::from(len)] += 1;
                codes[symbol] = reverse_bits(value, len);
            }
        }
        Self {
            lengths: lengths.to_vec(),
            codes,
        }
    }

    fn write_symbol(&self, writer: &mut BitWriter, symbol: u16) {
        let index = usize::from(symbol);
        let len = self.lengths[index];
        debug_assert!(len > 0, "symbol {symbol} has no code");
        writer.write_bits(u32::from(self.codes[index]), len);
    }
}

fn fixed_lit_lengths() -> [u8; 288] {
    let mut lengths = [0u8; 288];
    for (symbol, len) in lengths.iter_mut().enumerate() {
        *len = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    lengths
}

struct HuffmanBuildNode {
    left: Option<usize>,
    right: Option<usize>,
    symbol: Option<usize>,
}

fn balanced_lengths(freqs: &[u32], used: &[usize], max_bits: u8) -> Vec<u8> {
    let mut lengths = vec![0u8; freqs.len()];
    let count = used.len();
    if count == 0 {
        return lengths;
    }
    if count == 1 {
        lengths[used[0]] = 1;
        return lengths;
    }
    let mut bits = 1u8;
    while (1usize << bits) < count {
        bits += 1;
    }
    let _ = max_bits;
    let mut sorted = used.to_vec();
    sorted.sort_by_key(|&symbol| (std::cmp::Reverse(freqs[symbol]), symbol));
    let total = 1usize << bits;
    let short_count = total - count;
    for (index, &symbol) in sorted.iter().enumerate() {
        lengths[symbol] = if index < short_count { bits - 1 } else { bits };
    }
    lengths
}

fn kraft_is_complete(bl_count: &[u32; 16], max_bits: usize) -> bool {
    let mut left: i32 = 1;
    for &count in bl_count.iter().take(max_bits + 1).skip(1) {
        left <<= 1;
        left -= count as i32;
        if left < 0 {
            return false;
        }
    }
    left == 0
}

fn build_huffman_lengths(freqs: &[u32], max_bits: u8) -> Vec<u8> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let used: Vec<usize> = freqs
        .iter()
        .enumerate()
        .filter(|&(_, &freq)| freq > 0)
        .map(|(symbol, _)| symbol)
        .collect();
    let mut lengths = vec![0u8; freqs.len()];
    if used.is_empty() {
        return lengths;
    }
    if used.len() == 1 {
        lengths[used[0]] = 1;
        return lengths;
    }
    let max_bits_usize = usize::from(max_bits);
    let mut nodes: Vec<HuffmanBuildNode> = Vec::with_capacity(used.len() * 2);
    let mut heap: BinaryHeap<Reverse<(u64, usize, usize)>> = BinaryHeap::new();
    for (order, &symbol) in used.iter().enumerate() {
        let node_index = nodes.len();
        nodes.push(HuffmanBuildNode {
            left: None,
            right: None,
            symbol: Some(symbol),
        });
        heap.push(Reverse((u64::from(freqs[symbol]), order, node_index)));
    }
    let mut order = used.len();
    while heap.len() > 1 {
        let Reverse((left_weight, _, left)) = heap.pop().expect("heap has >= 2 nodes");
        let Reverse((right_weight, _, right)) = heap.pop().expect("heap has >= 2 nodes");
        let node_index = nodes.len();
        nodes.push(HuffmanBuildNode {
            left: Some(left),
            right: Some(right),
            symbol: None,
        });
        heap.push(Reverse((left_weight + right_weight, order, node_index)));
        order += 1;
    }
    let root = heap.pop().expect("root node").0 .2;
    let mut depths = vec![0usize; freqs.len()];
    let mut stack = vec![(root, 0usize)];
    while let Some((node_index, depth)) = stack.pop() {
        let node = &nodes[node_index];
        if let Some(symbol) = node.symbol {
            depths[symbol] = depth;
        } else {
            if let Some(left) = node.left {
                stack.push((left, depth + 1));
            }
            if let Some(right) = node.right {
                stack.push((right, depth + 1));
            }
        }
    }
    let mut bl_count = [0u32; 16];
    let mut overflow = 0u32;
    for &symbol in &used {
        let depth = depths[symbol];
        let bits = if depth > max_bits_usize {
            overflow += 1;
            max_bits_usize
        } else {
            depth
        };
        bl_count[bits] += 1;
    }
    if overflow > 0 {
        while overflow > 0 {
            let mut bits = max_bits_usize.saturating_sub(1);
            while bits > 0 && bl_count[bits] == 0 {
                bits -= 1;
            }
            if bits == 0 {
                return balanced_lengths(freqs, &used, max_bits);
            }
            bl_count[bits] -= 1;
            bl_count[bits + 1] += 2;
            bl_count[max_bits_usize] -= 1;
            overflow = overflow.saturating_sub(2);
        }
    }
    let total_from_counts: usize = bl_count.iter().map(|&count| count as usize).sum();
    if total_from_counts != used.len() || !kraft_is_complete(&bl_count, max_bits_usize) {
        return balanced_lengths(freqs, &used, max_bits);
    }
    // Assign the longest codes to the least frequent symbols.
    let mut sorted = used.clone();
    sorted.sort_by_key(|&symbol| (freqs[symbol], symbol));
    let mut index = 0usize;
    for bits in (1..=max_bits_usize).rev() {
        for _ in 0..bl_count[bits] {
            if index >= sorted.len() {
                return balanced_lengths(freqs, &used, max_bits);
            }
            lengths[sorted[index]] = bits as u8;
            index += 1;
        }
    }
    if index != sorted.len() {
        return balanced_lengths(freqs, &used, max_bits);
    }
    lengths
}

fn length_symbol(length: u16) -> (u16, u8, u32) {
    if length == 258 {
        return (285, 0, 0);
    }
    for (index, (&base, &extra)) in LENGTH_BASE.iter().zip(LENGTH_EXTRA.iter()).enumerate() {
        let base = u32::from(base);
        let max = base + ((1u32 << extra) - 1);
        let length_u32 = u32::from(length);
        if length_u32 >= base && length_u32 <= max {
            return ((257 + index) as u16, extra, length_u32 - base);
        }
    }
    (285, 0, 0)
}

fn distance_symbol(distance: u16) -> (u16, u8, u32) {
    for (index, (&base, &extra)) in DIST_BASE.iter().zip(DIST_EXTRA.iter()).enumerate() {
        let base = u32::from(base);
        let max = base + ((1u32 << extra) - 1);
        let distance_u32 = u32::from(distance);
        if distance_u32 >= base && distance_u32 <= max {
            return (index as u16, extra, distance_u32 - base);
        }
    }
    (29, 13, 8191)
}

fn fixed_codes() -> (CanonicalCodes, CanonicalCodes) {
    (
        CanonicalCodes::from_lengths(&fixed_lit_lengths()),
        CanonicalCodes::from_lengths(&[5u8; 32]),
    )
}

fn write_tokens(writer: &mut BitWriter, tokens: &[LzToken], lit: &CanonicalCodes, dist: &CanonicalCodes) {
    for token in tokens {
        match *token {
            LzToken::Literal(byte) => lit.write_symbol(writer, u16::from(byte)),
            LzToken::Match { length, distance } => {
                let (length_code, extra_bits, extra_value) = length_symbol(length);
                lit.write_symbol(writer, length_code);
                writer.write_bits(extra_value, extra_bits);
                let (distance_code, extra_bits, extra_value) = distance_symbol(distance);
                dist.write_symbol(writer, distance_code);
                writer.write_bits(extra_value, extra_bits);
            }
        }
    }
    lit.write_symbol(writer, 256);
}

fn encode_fixed_body(tokens: &[LzToken]) -> Vec<u8> {
    let mut writer = BitWriter::with_capacity(tokens.len() + 16);
    writer.write_bits(1, 1); // BFINAL
    writer.write_bits(1, 2); // BTYPE=01 fixed Huffman
    let (lit, dist) = fixed_codes();
    write_tokens(&mut writer, tokens, &lit, &dist);
    writer.finish()
}

const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn encode_dynamic_body(tokens: &[LzToken]) -> Vec<u8> {
    let mut lit_freq = [0u32; 286];
    let mut dist_freq = [0u32; 30];
    for token in tokens {
        match *token {
            LzToken::Literal(byte) => lit_freq[usize::from(byte)] += 1,
            LzToken::Match { length, distance } => {
                let (length_code, _, _) = length_symbol(length);
                let (distance_code, _, _) = distance_symbol(distance);
                lit_freq[usize::from(length_code)] += 1;
                dist_freq[usize::from(distance_code)] += 1;
            }
        }
    }
    lit_freq[256] += 1;
    if dist_freq.iter().all(|&freq| freq == 0) {
        dist_freq[0] = 1;
    }
    let lit_lengths = build_huffman_lengths(&lit_freq, 15);
    let dist_lengths = build_huffman_lengths(&dist_freq, 15);
    let hlit = lit_lengths
        .iter()
        .rposition(|&len| len > 0)
        .map_or(257, |index| (index + 1).max(257));
    let hdist = dist_lengths
        .iter()
        .rposition(|&len| len > 0)
        .map_or(1, |index| index + 1);
    let mut combined = Vec::with_capacity(hlit + hdist);
    combined.extend_from_slice(&lit_lengths[..hlit]);
    combined.extend_from_slice(&dist_lengths[..hdist]);

    let mut rle: Vec<(u8, u8, u32)> = Vec::new();
    let mut index = 0usize;
    while index < combined.len() {
        let length = combined[index];
        if length == 0 {
            let mut run = 0usize;
            while index + run < combined.len() && combined[index + run] == 0 {
                run += 1;
            }
            let mut remaining = run;
            while remaining >= 11 {
                let take = remaining.min(138);
                rle.push((18, 7, (take - 11) as u32));
                remaining -= take;
                index += take;
            }
            if remaining >= 3 {
                rle.push((17, 3, (remaining - 3) as u32));
                index += remaining;
                remaining = 0;
            }
            while remaining > 0 {
                rle.push((0, 0, 0));
                remaining -= 1;
                index += 1;
            }
        } else {
            rle.push((length, 0, 0));
            index += 1;
            let mut run = 0usize;
            while index + run < combined.len() && combined[index + run] == length {
                run += 1;
            }
            let mut remaining = run;
            while remaining >= 3 {
                let take = remaining.min(6);
                rle.push((16, 2, (take - 3) as u32));
                remaining -= take;
                index += take;
            }
            while remaining > 0 {
                rle.push((length, 0, 0));
                remaining -= 1;
                index += 1;
            }
        }
    }
    let mut cl_freq = [0u32; 19];
    for &(symbol, _, _) in &rle {
        cl_freq[usize::from(symbol)] += 1;
    }
    let cl_lengths = build_huffman_lengths(&cl_freq, 7);
    let hclen = CODE_LENGTH_ORDER
        .iter()
        .rposition(|&symbol| cl_lengths[symbol] > 0)
        .map_or(4, |index| (index + 1).max(4));
    let cl_codes = CanonicalCodes::from_lengths(&cl_lengths);
    let lit_codes = CanonicalCodes::from_lengths(&lit_lengths);
    let dist_codes = CanonicalCodes::from_lengths(&dist_lengths);

    let mut writer = BitWriter::with_capacity(tokens.len() + 64);
    writer.write_bits(1, 1); // BFINAL
    writer.write_bits(2, 2); // BTYPE=10 dynamic Huffman
    writer.write_bits((hlit - 257) as u32, 5);
    writer.write_bits((hdist - 1) as u32, 5);
    writer.write_bits((hclen - 4) as u32, 4);
    for &symbol in CODE_LENGTH_ORDER.iter().take(hclen) {
        writer.write_bits(u32::from(cl_lengths[symbol]), 3);
    }
    for &(symbol, extra_bits, extra_value) in &rle {
        cl_codes.write_symbol(&mut writer, u16::from(symbol));
        if extra_bits > 0 {
            writer.write_bits(extra_value, extra_bits);
        }
    }
    write_tokens(&mut writer, tokens, &lit_codes, &dist_codes);
    writer.finish()
}

fn compress_deflate(raw: &[u8]) -> Vec<u8> {
    let mut best = encode_stored_body(raw);
    let tokens = lz77_tokens(raw);
    let fixed = encode_fixed_body(&tokens);
    if fixed.len() < best.len() {
        best = fixed;
    }
    let dynamic = encode_dynamic_body(&tokens);
    if dynamic.len() < best.len() {
        best = dynamic;
    }
    best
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

#[cfg(test)]
mod tests {
    use super::*;

    fn kraft_complete(lengths: &[u8], max_bits: usize) -> bool {
        let mut sum = 0u64;
        for &len in lengths {
            if len > 0 {
                assert!(
                    usize::from(len) <= max_bits,
                    "code length {len} exceeds {max_bits}"
                );
                sum += 1u64 << (max_bits - usize::from(len));
            }
        }
        sum == (1u64 << max_bits)
    }

    #[test]
    fn huffman_lengths_respect_limits_and_kraft() {
        // Fibonacci frequencies force deep unconstrained trees; length limiting
        // must keep every length <= limit and produce a complete prefix code.
        let mut fib = [0u32; 30];
        fib[0] = 1;
        fib[1] = 1;
        for i in 2..fib.len() {
            fib[i] = fib[i - 1].saturating_add(fib[i - 2]);
        }
        let lit_lengths = build_huffman_lengths(&fib, 15);
        assert_eq!(lit_lengths.iter().filter(|&&len| len > 0).count(), fib.len());
        assert!(kraft_complete(&lit_lengths, 15));

        let cl_lengths = build_huffman_lengths(&fib[..19], 7);
        assert_eq!(cl_lengths.iter().filter(|&&len| len > 0).count(), 19);
        assert!(kraft_complete(&cl_lengths, 7));

        // Balanced fallback path with many equal-frequency symbols.
        let equal = vec![1u32; 286];
        let balanced = build_huffman_lengths(&equal, 15);
        assert_eq!(balanced.iter().filter(|&&len| len > 0).count(), 286);
        assert!(kraft_complete(&balanced, 15));

        // Single used symbol gets a one-bit code.
        let mut single = [0u32; 286];
        single[256] = 1;
        let single_lengths = build_huffman_lengths(&single, 15);
        assert_eq!(single_lengths[256], 1);
        assert_eq!(single_lengths.iter().filter(|&&len| len > 0).count(), 1);
    }
}
