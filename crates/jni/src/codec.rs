//! Values as bytes, for the way between Java and Rust. `Codec.java` does the same on the
//! other side. Everything is written with the lowest byte first.
#![forbid(unsafe_code)]

use tinybrowser::Value;

/// Deeper values are refused.
const MAX_DEPTH: u32 = 250;

pub fn write(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    put(v, &mut out);
    out
}

fn count(n: usize, out: &mut Vec<u8>) {
    out.extend((n as u32).to_le_bytes());
}

fn text(s: &str, out: &mut Vec<u8>) {
    count(s.len(), out);
    out.extend(s.as_bytes());
}

fn put(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.push(0),
        Value::Bool(b) => out.push(1 + *b as u8),
        Value::Number(n) => {
            out.push(3);
            out.extend(n.to_le_bytes());
        }
        Value::Text(s) => {
            out.push(4);
            text(s, out);
        }
        Value::Bytes(l) => {
            out.push(5);
            count(l.len(), out);
            out.extend(l);
        }
        Value::Floats(l) => {
            out.push(6);
            count(l.len(), out);
            out.extend(l.iter().flat_map(|v| v.to_le_bytes()));
        }
        Value::Singles(l) => {
            out.push(7);
            count(l.len(), out);
            out.extend(l.iter().flat_map(|v| v.to_le_bytes()));
        }
        Value::Ints(l) => {
            out.push(8);
            count(l.len(), out);
            out.extend(l.iter().flat_map(|v| v.to_le_bytes()));
        }
        Value::List(l) => {
            out.push(9);
            count(l.len(), out);
            l.iter().for_each(|v| put(v, out));
        }
        Value::Map(m) => {
            out.push(10);
            count(m.len(), out);
            for (k, v) in m {
                text(k, out);
                put(v, out);
            }
        }
    }
}

struct Reader<'a> {
    left: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.left.split_at_checked(n)?;
        self.left = b;
        Some(a)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn count(&mut self) -> Option<usize> {
        self.array().map(|b| u32::from_le_bytes(b) as usize)
    }
    fn text(&mut self) -> Option<String> {
        let n = self.count()?;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    /// Numbers of `N` bytes each.
    fn numbers<const N: usize, T>(&mut self, read: fn([u8; N]) -> T) -> Option<Vec<T>> {
        let n = self.count()?;
        let bytes = self.take(n.checked_mul(N)?)?;
        Some(bytes.as_chunks().0.iter().map(|b| read(*b)).collect())
    }
    fn value(&mut self, depth: u32) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        Some(match self.array::<1>()?[0] {
            0 => Value::Null,
            1 => Value::Bool(false),
            2 => Value::Bool(true),
            3 => Value::Number(f64::from_le_bytes(self.array()?)),
            4 => Value::Text(self.text()?),
            5 => {
                let n = self.count()?;
                Value::Bytes(self.take(n)?.to_vec())
            }
            6 => Value::Floats(self.numbers(f64::from_le_bytes)?),
            7 => Value::Singles(self.numbers(f32::from_le_bytes)?),
            8 => Value::Ints(self.numbers(i32::from_le_bytes)?),
            9 => {
                let n = self.count()?;
                Value::List((0..n).map(|_| self.value(depth + 1)).collect::<Option<_>>()?)
            }
            10 => {
                let n = self.count()?;
                Value::Map((0..n).map(|_| Some((self.text()?, self.value(depth + 1)?))).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }
}

/// Reads one value; nothing else may follow.
pub fn read(bytes: &[u8]) -> Option<Value> {
    let mut r = Reader { left: bytes };
    r.value(0).filter(|_| r.left.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let v = Value::Map(vec![
            ("a".into(), Value::List(vec![Value::Null, true.into(), false.into(), 1.5.into(), "ä\0".into()])),
            ("b".into(), Value::Bytes(vec![1, 2, 3])),
            ("c".into(), Value::Floats(vec![0.1, -2.0])),
            ("d".into(), Value::Singles(vec![0.5])),
            ("".into(), Value::Ints(vec![-1, i32::MAX])),
        ]);
        let bytes = write(&v);
        assert_eq!(read(&bytes), Some(v));
        for n in 0..bytes.len() {
            assert_eq!(read(&bytes[..n]), None, "cut off after {n}");
        }
        assert_eq!(read(&[9, 255, 255, 255, 255, 0]), None);
        assert_eq!(read(&[6, 255, 255, 255, 255, 0]), None);
        assert_eq!(read(&[0, 0]), None);
        let deep: Vec<u8> = [9u8, 1, 0, 0, 0].repeat(100_000);
        assert_eq!(read(&deep), None);
    }
}
