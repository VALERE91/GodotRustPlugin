use std::fmt;

use crate::container::TagContainer;
use crate::table::{TagId, TagTable};

/// Bits of a net value sent before the continue bit: values below `1 << FIRST_SEGMENT` cost
/// `FIRST_SEGMENT + 1` bits, as Unreal's fast replication (`NetIndexFirstBitSegment`).
pub const FIRST_SEGMENT: u32 = 6;

/// Encodes a tag set as `count, net index...`, each value split in a short first segment and the rest.
/// Commonly replicated tags get the smallest net indices, so they fit in the first segment.
/// Both peers must build it from the same table and list (compare `TagTable::hash`).
#[derive(Debug, Clone, Default)]
pub struct NetCodec {
    to_net: Vec<u16>,
    from_net: Vec<TagId>,
    /// Width of the largest value: the count, up to the number of tags.
    bits: u32,
}

/// Malformed input (wrong table, corrupt or hostile packet). The state must be left untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    Truncated,
    TrailingBytes,
    IndexOutOfRange(u32),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated"),
            Self::TrailingBytes => write!(f, "trailing bytes"),
            Self::IndexOutOfRange(i) => write!(f, "net index {i} out of range"),
        }
    }
}

impl NetCodec {
    /// `common` tags (duplicates ignored) get net indices 0.., in that order; the rest follow by id.
    pub fn new(table: &TagTable, common: &[TagId]) -> Self {
        let n = table.len();
        let mut from_net: Vec<TagId> = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let rest = 0..n as TagId;
        for id in common.iter().copied().chain(rest) {
            if usize::from(id) < n && !seen[usize::from(id)] {
                seen[usize::from(id)] = true;
                from_net.push(id);
            }
        }
        let mut to_net = vec![0; n];
        for (net, &id) in from_net.iter().enumerate() {
            to_net[usize::from(id)] = net as u16;
        }
        Self {
            to_net,
            from_net,
            bits: u32::BITS - (n as u32).leading_zeros(),
        }
    }

    pub fn encode(&self, tags: &TagContainer) -> Vec<u8> {
        let mut w = BitWriter::default();
        self.write(&mut w, tags.len() as u32);
        for &tag in tags.tags() {
            self.write(&mut w, u32::from(self.to_net[usize::from(tag)]));
        }
        w.bytes
    }

    pub fn decode(&self, bytes: &[u8]) -> Result<TagContainer, NetError> {
        let mut r = BitReader { bytes, pos: 0 };
        let count = self.read(&mut r)?;
        if count as usize > self.from_net.len() {
            return Err(NetError::IndexOutOfRange(count));
        }
        let mut tags = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let net = self.read(&mut r)?;
            let tag = self.from_net.get(net as usize);
            tags.push(*tag.ok_or(NetError::IndexOutOfRange(net))?);
        }
        if r.pos.div_ceil(8) != bytes.len() {
            return Err(NetError::TrailingBytes);
        }
        Ok(tags.into_iter().collect())
    }

    fn write(&self, w: &mut BitWriter, value: u32) {
        if self.bits <= FIRST_SEGMENT {
            return w.write(value, self.bits);
        }
        w.write(value, FIRST_SEGMENT);
        let high = value >> FIRST_SEGMENT;
        w.write(u32::from(high != 0), 1);
        if high != 0 {
            w.write(high, self.bits - FIRST_SEGMENT);
        }
    }

    fn read(&self, r: &mut BitReader) -> Result<u32, NetError> {
        if self.bits <= FIRST_SEGMENT {
            return r.read(self.bits);
        }
        let low = r.read(FIRST_SEGMENT)?;
        if r.read(1)? == 0 {
            return Ok(low);
        }
        Ok(r.read(self.bits - FIRST_SEGMENT)? << FIRST_SEGMENT | low)
    }
}

/// LSB-first bit packing.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    pos: usize,
}

impl BitWriter {
    fn write(&mut self, value: u32, bits: u32) {
        for i in 0..bits {
            if self.pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if value >> i & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 1 << (self.pos % 8);
            }
            self.pos += 1;
        }
    }
}

struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn read(&mut self, bits: u32) -> Result<u32, NetError> {
        let mut value = 0;
        for i in 0..bits {
            let byte = self.bytes.get(self.pos / 8).ok_or(NetError::Truncated)?;
            value |= u32::from(byte >> (self.pos % 8) & 1) << i;
            self.pos += 1;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(n: usize) -> TagTable {
        let names: Vec<String> = (0..n).map(|i| format!("T{i:03}")).collect();
        TagTable::build(names.iter().map(|t| (t.as_str(), ""))).0
    }

    #[test]
    fn common_tags_fit_the_first_segment() {
        let t = table(200); // 8-bit values: first segment + continue bit + 2 bits
        let rare = [t.id("T150").unwrap(), t.id("T151").unwrap()];
        let codec = NetCodec::new(&t, &rare);
        let tags: TagContainer = rare.into_iter().collect();
        // count + 2 common indices, 7 bits each: 3 bytes; uncommon indices take 9 bits: 4 bytes.
        assert_eq!(codec.encode(&tags).len(), 3);
        assert_eq!(NetCodec::new(&t, &[]).encode(&tags).len(), 4);
        assert_eq!(codec.decode(&codec.encode(&tags)), Ok(tags));
    }

    #[test]
    fn rejects_malformed_input() {
        let t = table(10); // 4-bit values, no segment
        let codec = NetCodec::new(&t, &[]);
        assert_eq!(codec.decode(&[]), Err(NetError::Truncated));
        assert_eq!(codec.decode(&[0x02]), Err(NetError::Truncated)); // 2 tags, only one fits
        assert_eq!(codec.decode(&[0xF1]), Err(NetError::IndexOutOfRange(15)));
        assert_eq!(codec.decode(&[0x0F]), Err(NetError::IndexOutOfRange(15))); // count > tags
        assert_eq!(codec.decode(&[0x00, 0x00]), Err(NetError::TrailingBytes));
        assert_eq!(codec.decode(&[0x00]), Ok(TagContainer::new()));
        // An empty table encodes everything in 0 bits.
        let empty = NetCodec::new(&TagTable::default(), &[]);
        assert_eq!(empty.encode(&TagContainer::new()), Vec::<u8>::new());
        assert_eq!(empty.decode(&[]), Ok(TagContainer::new()));
    }
}
