use anyhow::*;
use ordered_float::OrderedFloat;
use std::fmt::{self, Write};
use std::result::Result::Ok;

use crate::column::Column;
use crate::varint;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Record {
    pub columns: Vec<Column>,
}

impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        f.write_char('[')?;
        for column in &self.columns {
            if first {
                first = false;
            } else {
                f.write_str(" | ")?;
            }
            write!(f, "{}", column)?;
        }
        f.write_char(']')
    }
}

impl<'a> Record {
    pub fn new(payload: &[u8]) -> Result<Self> {
        let mut columns: Vec<Column> = Vec::new();

        let (header_len, len) = varint::varint(&payload);
        let mut offset: usize = len;
        let mut data_offset: usize = header_len as usize;

        while offset < header_len as usize {
            let (serial_type, len) = varint::varint(&payload[offset..]);
            let size = Record::serial_type_len(serial_type);
            let column = Record::extract_column(&payload, serial_type as usize, data_offset)?;
            columns.push(column);
            data_offset += size;
            offset += len;
        }

        let record = Self { columns };
        Ok(record)
    }

    pub fn from_columns(columns: Vec<Column>) -> Self {
        Self { columns }
    }

    fn serial_type_len(serial_type: i64) -> usize {
        match serial_type {
            0 => 0,
            1 => 1,
            2 => 2,
            3 => 3,
            4 => 4,
            5 => 6,
            6 => 8,
            7 => 8,
            8 => 0,
            9 => 0,
            n if n >= 12 && n % 2 == 0 => ((n - 12) / 2) as usize,
            n if n >= 13 && n % 2 == 1 => ((n - 13) / 2) as usize,
            _ => 0,
        }
    }

    fn extract_column(bytes: &'a [u8], serial_type: usize, data_offset: usize) -> Result<Column> {
        let col = match serial_type {
            0 => Column::Null,
            1 => Column::U8(bytes[data_offset]),
            2 => Column::U16(u16::from_be_bytes([
                bytes[data_offset],
                bytes[data_offset + 1],
            ])),
            3 => Column::U24(u32::from_be_bytes([
                0,
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
            ])),
            4 => Column::U32(u32::from_be_bytes([
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
                bytes[data_offset + 3],
            ])),
            5 => Column::U48(u64::from_be_bytes([
                0,
                0,
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
                bytes[data_offset + 3],
                bytes[data_offset + 4],
                bytes[data_offset + 5],
            ])),
            6 => Column::U64(u64::from_be_bytes([
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
                bytes[data_offset + 3],
                bytes[data_offset + 4],
                bytes[data_offset + 5],
                bytes[data_offset + 6],
                bytes[data_offset + 7],
            ])),
            7 => Column::F64(OrderedFloat::from(f64::from_bits(u64::from_be_bytes([
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
                bytes[data_offset + 3],
                bytes[data_offset + 4],
                bytes[data_offset + 5],
                bytes[data_offset + 6],
                bytes[data_offset + 7],
            ])))),
            8 => Column::Zero,
            9 => Column::One,
            n if n >= 12 && n % 2 == 0 => {
                let size = (n - 12) / 2;
                Column::Blob(bytes[data_offset..data_offset + size as usize].to_vec())
            }
            n if n >= 13 && n % 2 == 1 => {
                let size = (n - 13) / 2;
                let vec = bytes[data_offset..data_offset + size as usize].to_vec();
                match String::from_utf8(vec) {
                    Ok(s) => Column::Text(s),
                    Err(e) => bail!("Invalid UTF-8 in TEXT column: {}", e),
                }
            }
            _ => bail!("Unknown serial type: {}", serial_type),
        };
        Ok(col)
    }
}
