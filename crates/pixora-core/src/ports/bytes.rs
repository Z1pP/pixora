//! Streaming byte I/O ports used by format codecs and recovery journals.
//!
//! Core code never opens files directly: format readers/writers work with
//! `ByteSource`/`ByteSink`, while the Application/FileService layer maps them
//! to the filesystem under workspace-root grants.

use crate::util::{CoreError, CoreResult, ErrorCode};

/// Read-only stream of bytes.
pub trait ByteSource: Send {
    /// Reads up to `buf.len()` bytes. Returns `0` only at end of input.
    fn read(&mut self, buf: &mut [u8]) -> CoreResult<usize>;

    /// Total remaining size in bytes, when known.
    fn size_hint(&self) -> Option<u64> {
        None
    }

    /// Fills `buf` completely or returns `FORMAT_CORRUPT` on unexpected EOF.
    fn read_exact_bytes(&mut self, buf: &mut [u8]) -> CoreResult<()> {
        let mut filled = 0;
        while filled < buf.len() {
            let n = self.read(&mut buf[filled..])?;
            if n == 0 {
                return Err(
                    CoreError::new(ErrorCode::FormatCorrupt, "unexpected end of input").with_details(
                        crate::util::JsonValue::object([
                            ("expected", (buf.len() as u64).into()),
                            ("actual", (filled as u64).into()),
                        ]),
                    ),
                );
            }
            filled += n;
        }
        Ok(())
    }
}

/// Writable stream of bytes.
pub trait ByteSink: Send {
    /// Writes all bytes of `data`.
    fn write(&mut self, data: &[u8]) -> CoreResult<()>;

    /// Flushes buffered data to the underlying target.
    fn flush(&mut self) -> CoreResult<()> {
        Ok(())
    }
}

impl ByteSource for &[u8] {
    fn read(&mut self, buf: &mut [u8]) -> CoreResult<usize> {
        let data: &[u8] = self;
        let n = buf.len().min(data.len());
        buf[..n].copy_from_slice(&data[..n]);
        *self = &data[n..];
        Ok(n)
    }

    fn size_hint(&self) -> Option<u64> {
        Some(self.len() as u64)
    }
}

impl ByteSink for Vec<u8> {
    fn write(&mut self, data: &[u8]) -> CoreResult<()> {
        self.extend_from_slice(data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::JsonValue;

    #[test]
    fn slice_source_reads_and_tracks_size() {
        let data = [1u8, 2, 3, 4, 5];
        let mut source: &[u8] = &data;
        assert_eq!(source.size_hint(), Some(5));
        let mut buf = [0u8; 2];
        assert_eq!(source.read(&mut buf).unwrap(), 2);
        assert_eq!(buf, [1, 2]);
        assert_eq!(source.size_hint(), Some(3));
        let mut rest = Vec::new();
        let mut chunk = [0u8; 8];
        loop {
            let n = source.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(rest, [3, 4, 5]);
        assert_eq!(source.size_hint(), Some(0));
        assert_eq!(source.read(&mut chunk).unwrap(), 0);
    }

    #[test]
    fn read_exact_bytes_reads_or_fails() {
        let data = [9u8, 8, 7, 6];
        let mut source: &[u8] = &data;
        let mut buf = [0u8; 4];
        source.read_exact_bytes(&mut buf).unwrap();
        assert_eq!(buf, data);

        let mut short: &[u8] = &data[..2];
        let mut buf = [0u8; 4];
        let err = short.read_exact_bytes(&mut buf).unwrap_err();
        assert_eq!(err.code, ErrorCode::FormatCorrupt);
        let details = err.details.unwrap();
        assert_eq!(details.get("expected"), Some(&JsonValue::Int(4)));
        assert_eq!(details.get("actual"), Some(&JsonValue::Int(2)));
    }

    #[test]
    fn vec_sink_and_trait_objects() {
        let mut bytes = Vec::new();
        let mut sink: Box<dyn ByteSink> = Box::new(std::mem::take(&mut bytes));
        sink.write(b"abc").unwrap();
        sink.write(b"def").unwrap();
        sink.flush().unwrap();

        let data: &[u8] = b"abcdef";
        let mut source: Box<dyn ByteSource> = Box::new(data);
        let mut out = vec![0u8; 6];
        source.read_exact_bytes(&mut out).unwrap();
        assert_eq!(&out, b"abcdef");

        let mut plain = Vec::new();
        ByteSink::write(&mut plain, b"xy").unwrap();
        assert_eq!(plain, b"xy");
    }
}
