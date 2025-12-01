use anyhow::{Result, bail};
use std::fmt;
use std::fs::File;
use std::io::{SeekFrom, prelude::*};

use crate::varint;

pub struct DbHeader {
    header: [u8; 100],
}

impl DbHeader {
    pub fn from_file(file: &mut File) -> Result<Self> {
        file.seek(SeekFrom::Start(0))?;
        let mut header = [0; 100];
        file.read_exact(&mut header)?;
        Ok(DbHeader { header })
    }

    pub fn get_page_size(&self) -> u16 {
        u16::from_be_bytes([self.header[16], self.header[17]])
    }

    pub fn get_usable_size(&self) -> u16 {
        let page_size = self.get_page_size();
        let reserved_space_size = self.header[20] as u16;
        page_size - reserved_space_size
    }

    pub fn get_reserved_space_size(&self) -> u8 {
        self.header[20]
    }
}

#[allow(dead_code)]
pub struct BTreePage {
    pub page_header: BTreePgHdr,
    pub cells: Vec<BTreeLeafCell>,
    pub reserved: Vec<u8>,
}

impl BTreePage {
    pub fn from_file(file: &mut File, db_header: &DbHeader, page_number: u64) -> Result<Self> {
        let page_size = db_header.get_page_size();
        let page = BTreePage::read_page(file, page_number, page_size)?;
        let page_bytes = if page_number == 1 {
            &page[100..]
        } else {
            &page[0..]
        };

        let page_hdr = BTreePgHdr::from_page(page_bytes);
        let cell_pointers = if page_hdr.rightmost_pointer.is_none() {
            BTreePage::get_cell_pointers(&page_bytes[8..], &page_hdr)
        } else {
            BTreePage::get_cell_pointers(&page_bytes[12..], &page_hdr)
        };

        let mut cells: Vec<BTreeLeafCell> = Vec::with_capacity(cell_pointers.len());
        for cell_pointer in &cell_pointers {
            let cell = BTreeLeafCell::from_page(&page, db_header, *cell_pointer as usize)?;
            cells.push(cell);
        }

        let reserved = page[page.len() - (db_header.get_reserved_space_size() as usize)..].to_vec();

        Ok(BTreePage {
            page_header: page_hdr,
            cells,
            reserved,
        })
    }

    fn read_page(file: &mut File, page_number: u64, page_size: u16) -> Result<Vec<u8>> {
        let mut page = vec![0; page_size as usize];
        let offset = (page_number as u64 - 1) * (page_size as u64);
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(page.as_mut_slice())?;
        Ok(page)
    }

    pub fn get_cell_pointers(page: &[u8], pg_hdr: &BTreePgHdr) -> Vec<u16> {
        let mut pointers = Vec::with_capacity(pg_hdr.num_cells as usize);
        for i in 0..pg_hdr.num_cells {
            let offset = i as usize * 2;
            let pointer = u16::from_be_bytes([page[offset], page[offset + 1]]);
            pointers.push(pointer);
        }
        pointers
    }
}

#[allow(dead_code)]
pub struct BTreePgHdr {
    pub page_type: u8,
    pub first_freeblock: u16,
    pub num_cells: u16,
    pub cell_contents_offset: u16,
    pub fragmented_free_bytes: u8,
    pub rightmost_pointer: Option<u32>,
}

impl BTreePgHdr {
    pub fn from_page(page: &[u8]) -> Self {
        let page_type = page[0];
        let first_freeblock = u16::from_be_bytes([page[1], page[2]]);
        let num_cells = u16::from_be_bytes([page[3], page[4]]);
        let cell_contents_offset = u16::from_be_bytes([page[5], page[6]]);
        let fragmented_free_bytes = page[7];
        let rightmost_pointer = if page_type == 0x05 || page_type == 0x02 {
            Some(u32::from_be_bytes([page[8], page[9], page[10], page[11]]))
        } else {
            None
        };

        BTreePgHdr {
            page_type,
            first_freeblock,
            num_cells,
            cell_contents_offset,
            fragmented_free_bytes,
            rightmost_pointer,
        }
    }
}

#[allow(dead_code)]
pub struct BTreeLeafCell {
    pub record_size: i64,
    pub rowid: i64,
    pub record: Record,
    pub first_overflow_pointer: Option<u32>,
}

impl BTreeLeafCell {
    pub fn from_page(page: &[u8], db_header: &DbHeader, cell_pointer: usize) -> Result<Self> {
        let usable_size = db_header.get_usable_size();
        let max_local: usize = (usable_size as usize - 35) * 64 / 255 - 23;

        let mut offset = cell_pointer;
        let (payload_size, len) = varint::varint(&page[offset..]);
        let has_overflow = payload_size > (max_local as i64);
        offset += len;

        let (rowid, len) = varint::varint(&page[offset..]);
        offset += len;

        let payload = page[offset..offset + (payload_size as usize)].to_vec();
        offset += payload_size as usize;

        let first_overflow_pointer = if has_overflow {
            Some(u32::from_be_bytes([
                page[offset],
                page[offset + 1],
                page[offset + 2],
                page[offset + 3],
            ]))
        } else {
            None
        };
        Ok(BTreeLeafCell {
            record_size: payload_size,
            rowid,
            record: Record::new(&payload)?,
            first_overflow_pointer,
        })
    }
}

pub struct Record {
    pub columns: Vec<Column>,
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

        let record = Record { columns };
        Ok(record)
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
            7 => Column::F64(f64::from_bits(u64::from_be_bytes([
                bytes[data_offset],
                bytes[data_offset + 1],
                bytes[data_offset + 2],
                bytes[data_offset + 3],
                bytes[data_offset + 4],
                bytes[data_offset + 5],
                bytes[data_offset + 6],
                bytes[data_offset + 7],
            ]))),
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

#[derive(Clone, Debug, PartialEq)]
pub enum Column {
    Null,
    U8(u8),
    U16(u16),
    U24(u32),
    U32(u32),
    U48(u64),
    U64(u64),
    F64(f64),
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
