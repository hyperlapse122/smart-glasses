//! Ordered, schema-free fields for diagnostics and device messages with repeated
//! tags. This reader deliberately retains a valid prefix, never a partial value.
//! Session validation uses the strict decoder before handling a packet.
use super::{EmulatorError, Result, read_wire_field, varint_decode, varint_encode};
use crate::mobile::decode_mobile_utf8;

#[derive(Debug, Clone, PartialEq)]
pub enum Scalar<'a> {
    Int(i64),
    Bool(bool),
    Text(&'a str),
    Bytes(&'a [u8]),
    Fixed64(i64),
    Double(f64),
    Float(f32),
    Packed(&'a [i64]),
}

#[derive(Default)]
pub struct Writer(Vec<u8>);
impl Writer {
    pub fn put(&mut self, tag: u32, value: Scalar<'_>, explicit: bool) -> Result<&mut Self> {
        if !(1..=0x1fff_ffff).contains(&tag) {
            return Err(EmulatorError::protocol("invalid protobuf tag"));
        }
        let (wire, empty) = match value {
            Scalar::Int(n) => (0, n == 0),
            Scalar::Bool(v) => (0, !v),
            Scalar::Text(v) => (2, v.is_empty()),
            Scalar::Bytes(v) => (2, v.is_empty()),
            Scalar::Double(n) => (1, n == 0.),
            Scalar::Float(n) => (5, n == 0.),
            Scalar::Fixed64(n) => (1, n == 0),
            Scalar::Packed(v) => (2, v.is_empty()),
        };
        if !explicit && empty {
            return Ok(self);
        }
        varint_encode((u64::from(tag) << 3) | wire, &mut self.0);
        match value {
            Scalar::Int(n) => varint_encode(n as u64, &mut self.0),
            Scalar::Bool(v) => varint_encode(v.into(), &mut self.0),
            Scalar::Text(s) => self.bytes(s.as_bytes()),
            Scalar::Bytes(b) => self.bytes(b),
            Scalar::Fixed64(n) => self.0.extend(n.to_le_bytes()),
            Scalar::Double(n) => self.0.extend(n.to_le_bytes()),
            Scalar::Float(n) => self.0.extend(n.to_le_bytes()),
            Scalar::Packed(numbers) => {
                let mut bytes = Vec::with_capacity(numbers.len());
                for n in numbers {
                    varint_encode(*n as u64, &mut bytes)
                }
                self.bytes(&bytes);
            }
        }
        Ok(self)
    }
    fn bytes(&mut self, b: &[u8]) {
        varint_encode(b.len() as u64, &mut self.0);
        self.0.extend(b);
    }
    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

#[derive(Debug, Default)]
pub struct Reader {
    fields: Vec<(u32, u8, Vec<u8>)>,
    pub consumed: usize,
}
impl Reader {
    pub fn new(data: &[u8]) -> Self {
        let mut reader = Self::default();
        while reader.consumed < data.len() {
            let Ok((number, wire, value, next)) = read_wire_field(data, reader.consumed) else {
                break;
            };
            if number == 0 || number > 0x1fff_ffff {
                break;
            }
            reader.fields.push((number, wire, value));
            reader.consumed = next;
        }
        reader
    }
    pub fn with_length(data: &[u8], len: usize) -> Result<Self> {
        Ok(Self::new(data.get(..len).ok_or_else(|| {
            EmulatorError::protocol("length exceeds input")
        })?))
    }
    pub fn len(&self) -> usize {
        self.fields.len()
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
    pub fn has(&self, n: u32) -> bool {
        self.fields.iter().any(|(id, _, _)| *id == n)
    }
    fn values(&self, n: u32, kind: u8) -> impl DoubleEndedIterator<Item = &[u8]> {
        self.fields
            .iter()
            .filter(move |(id, w, _)| *id == n && *w == kind)
            .map(|(_, _, v)| v.as_slice())
    }
    pub fn bytes(&self, n: u32) -> Option<&[u8]> {
        self.values(n, 2).next_back()
    }
    pub fn text(&self, n: u32) -> Option<String> {
        self.bytes(n).map(decode_mobile_utf8)
    }
    pub fn strings(&self, n: u32) -> Vec<String> {
        self.values(n, 2).map(decode_mobile_utf8).collect()
    }
    pub fn message(&self, n: u32) -> Option<Self> {
        self.bytes(n).map(Self::new)
    }
    pub fn messages(&self, n: u32) -> Vec<Self> {
        self.values(n, 2).map(Self::new).collect()
    }
    pub fn int(&self, n: u32) -> Option<i64> {
        self.values(n, 0).next_back().map(signed)
    }
    pub fn boolean(&self, n: u32) -> Option<bool> {
        self.int(n).map(|n| n != 0)
    }
    pub fn fixed64(&self, n: u32) -> Option<i64> {
        self.values(n, 1).next_back().map(signed)
    }
    pub fn double(&self, n: u32) -> Option<f64> {
        self.fixed64(n).map(|v| f64::from_bits(v as u64))
    }
    pub fn float(&self, n: u32) -> Option<f32> {
        self.values(n, 5)
            .next_back()
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
    }
    pub fn doubles(&self, n: u32) -> Vec<f64> {
        self.fields
            .iter()
            .filter(|(id, w, _)| *id == n && matches!(w, 1 | 2))
            .flat_map(|(_, _, v)| v.as_chunks::<8>().0.iter())
            .map(|v| f64::from_le_bytes(*v))
            .collect()
    }
    pub fn ints(&self, n: u32) -> Vec<i64> {
        let mut out = vec![];
        for (id, wire, v) in &self.fields {
            if *id != n {
                continue;
            }
            if *wire == 0 {
                out.push(signed(v))
            }
            if *wire == 2 {
                let mut i = 0;
                while let Ok(value) = varint_decode(v, &mut i) {
                    out.push(value as i64)
                }
            }
        }
        out
    }
}

fn signed(bytes: &[u8]) -> i64 {
    // read_wire_field always expands varints and fixed64 to eight bytes.
    i64::from_le_bytes(bytes.try_into().unwrap())
}
