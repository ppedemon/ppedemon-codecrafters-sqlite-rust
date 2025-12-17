use anyhow::*;
use std::fmt;
use ordered_float::OrderedFloat;

#[derive(Clone, Debug, PartialEq, PartialOrd, Eq, Ord)]
pub enum Column {
    Null,
    U8(u8),
    U16(u16),
    U24(u32),
    U32(u32),
    U48(u64),
    U64(u64),
    F64(OrderedFloat<f64>),
    Zero,
    One,
    Blob(Vec<u8>),
    Text(String),
}

impl fmt::Display for Column {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Column::Null => f.write_str("NULL"),
            Column::U8(v) => write!(f, "{}", v),
            Column::U16(v) => write!(f, "{}", v),
            Column::U24(v) => write!(f, "{}", v),
            Column::U32(v) => write!(f, "{}", v),
            Column::U48(v) => write!(f, "{}", v),
            Column::U64(v) => write!(f, "{}", v),
            Column::F64(v) => write!(f, "{}", v),
            Column::Zero => f.write_str("0"),
            Column::One => f.write_str("1"),
            Column::Blob(v) => write!(f, "BLOB({:?})", v),
            Column::Text(v) => f.write_str(v.as_str()),
        }
    }
}

// impl Ord for Column {

// }

impl Column {
    pub fn to_integer(&self) -> Result<u64> {
        match self {
            Column::U8(v) => Ok(*v as u64),
            Column::U16(v) => Ok(*v as u64),
            Column::U24(v) => Ok(*v as u64),
            Column::U32(v) => Ok(*v as u64),
            Column::U48(v) => Ok(*v as u64),
            Column::U64(v) => Ok(*v),
            _ => bail!("Unexpected column for to_integer(): {}", &self),
        }
    }
}
