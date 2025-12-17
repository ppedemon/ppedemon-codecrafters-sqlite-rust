use anyhow::*;
use std::fs::File;
use std::io::{SeekFrom, prelude::*};
use std::collections::HashMap;

use crate::record::Record;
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

pub enum BTreePage {
    Leaf(Page<BTreeLeafCell>),
    Interior(Page<BTreeInteriorCell>),
    IndexLeaf(Page<BTreeIndexLeafCell>),
    IndexInterior(Page<BTreeIndexInteriorCell>),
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

        let page_header = BTreePgHdr::from_page(page_bytes);
        let cell_pointers = if page_header.rightmost_pointer.is_none() {
            BTreePage::get_cell_pointers(&page_bytes[8..], &page_header)
        } else {
            BTreePage::get_cell_pointers(&page_bytes[12..], &page_header)
        };

        let reserved = page[page.len() - (db_header.get_reserved_space_size() as usize)..].to_vec();

        match page_header.page_type {
            0x0D => {
                let mut cells: HashMap<u16, BTreeLeafCell> = HashMap::with_capacity(cell_pointers.len());
                for cell_pointer in &cell_pointers {
                    let cell = BTreeLeafCell::from_page(&page, db_header, *cell_pointer as usize)?;
                    cells.insert(*cell_pointer, cell);
                }
                Ok(BTreePage::Leaf(Page::<BTreeLeafCell> {
                    page_header,
                    cell_pointers,
                    cells,
                    reserved,
                }))
            }
            0x05 => {
                let mut cells: HashMap<u16, BTreeInteriorCell> = HashMap::with_capacity(cell_pointers.len());
                for cell_pointer in &cell_pointers {
                    let cell = BTreeInteriorCell::from_page(&page[*cell_pointer as usize..]);
                    cells.insert(*cell_pointer, cell);
                }
                Ok(BTreePage::Interior(Page::<BTreeInteriorCell> {
                    page_header,
                    cell_pointers,
                    cells,
                    reserved,
                }))
            }
            0x0A => {
                let mut cells: HashMap<u16, BTreeIndexLeafCell> = HashMap::with_capacity(cell_pointers.len());
                for cell_pointer in &cell_pointers {
                    let cell = BTreeIndexLeafCell::from_page(&page, db_header, *cell_pointer as usize)?;
                    cells.insert(*cell_pointer, cell);
                }
                Ok(BTreePage::IndexLeaf(Page::<BTreeIndexLeafCell> {
                    page_header,
                    cell_pointers,
                    cells,
                    reserved,
                }))
            }
            0x02 => {
                let mut cells: HashMap<u16, BTreeIndexInteriorCell> = HashMap::with_capacity(cell_pointers.len());
                for cell_pointer in &cell_pointers {
                    let cell = BTreeIndexInteriorCell::from_page(
                        &page,
                        db_header,
                        *cell_pointer as usize,
                    )?;
                    cells.insert(*cell_pointer, cell);
                }
                Ok(BTreePage::IndexInterior(Page::<BTreeIndexInteriorCell> {
                    page_header,
                    cell_pointers,
                    cells,
                    reserved,
                }))
            }
            _ => bail!("Unexpected page type {}", page_header.page_type),
        }
    }

    fn get_header(&self) -> &BTreePgHdr {
        match self {
            BTreePage::Leaf(page) => page.get_header(),
            BTreePage::Interior(page) => page.get_header(),
            BTreePage::IndexLeaf(page) => page.get_header(),
            BTreePage::IndexInterior(page) => page.get_header(),
        }
    }

    pub fn num_cells(&self) -> u16 {
        self.get_header().num_cells
    }

    #[allow(dead_code)]
    pub fn page_type(&self) -> u8 {
        self.get_header().page_type
    }

    fn read_page(file: &mut File, page_number: u64, page_size: u16) -> Result<Vec<u8>> {
        let mut page = vec![0; page_size as usize];
        let offset = (page_number as u64 - 1) * (page_size as u64);
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(page.as_mut_slice())?;
        Ok(page)
    }

    fn get_cell_pointers(page: &[u8], pg_hdr: &BTreePgHdr) -> Vec<u16> {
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
#[derive(Clone)]
pub struct Page<C> where C: Clone {
    pub page_header: BTreePgHdr,
    pub cell_pointers: Vec<u16>,
    pub cells: HashMap<u16, C>,
    pub reserved: Vec<u8>,
}

impl<C: Clone> Page<C> {
    pub fn get_header(&self) -> &BTreePgHdr {
        &self.page_header
    }
}

#[allow(dead_code)]
#[derive(Clone)]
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
#[derive(Clone)]
pub struct BTreeLeafCell {
    pub record_size: i64,
    pub rowid: i64,
    pub record: Record,
    pub first_overflow_pointer: Option<u32>,
}

impl BTreeLeafCell {
    pub fn from_page(page: &[u8], db_header: &DbHeader, cell_pointer: usize) -> Result<Self> {
        let usable_size = db_header.get_usable_size();
        let max_local: usize = (usable_size as usize - 12) * 64 / 255 - 23;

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

#[allow(unused)]
#[derive(Clone)]
pub struct BTreeInteriorCell {
    pub child_page_number: u32,
    pub rowid: i64,
}

impl BTreeInteriorCell {
    pub fn from_page(page: &[u8]) -> Self {
        let cell_ptr = u32::from_be_bytes([page[0], page[1], page[2], page[3]]);
        let (rowid, _) = varint::varint(&page[4..]);
        Self {
            child_page_number: cell_ptr,
            rowid,
        }
    }
}

#[allow(unused)]
#[derive(Clone)]
pub struct BTreeIndexLeafCell {
    pub record_size: i64, // varint
    pub record: Record,
    pub first_overflow_pointer: Option<u32>,
}

impl BTreeIndexLeafCell {
    pub fn from_page(page: &[u8], db_header: &DbHeader, cell_pointer: usize) -> Result<Self> {
        let usable_size = db_header.get_usable_size();
        let max_local: usize = (usable_size as usize - 12) * 64 / 255 - 23;

        let mut offset = cell_pointer;
        let (payload_size, len) = varint::varint(&page[offset..]);
        let has_overflow = payload_size > (max_local as i64);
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
        Ok(BTreeIndexLeafCell {
            record_size: payload_size,
            record: Record::new(&payload)?,
            first_overflow_pointer,
        })
    }
}

#[allow(unused)]
#[derive(Clone)]
pub struct BTreeIndexInteriorCell {
    pub child_page_number: u32,
    pub record_size: i64, // varint
    pub record: Record,
    pub first_overflow_pointer: Option<u32>,
}

impl BTreeIndexInteriorCell {
    pub fn from_page(page: &[u8], db_header: &DbHeader, cell_pointer: usize) -> Result<Self> {
        let usable_size = db_header.get_usable_size();
        let max_local: usize = (usable_size as usize - 12) * 64 / 255 - 23;

        let mut offset = cell_pointer;
        let cell_ptr = u32::from_be_bytes([
            page[offset],
            page[offset + 1],
            page[offset + 2],
            page[offset + 3],
        ]);
        offset += 4;

        let (payload_size, len) = varint::varint(&page[offset..]);
        let has_overflow = payload_size > (max_local as i64);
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
        Ok(BTreeIndexInteriorCell {
            child_page_number: cell_ptr,
            record_size: payload_size,
            record: Record::new(&payload)?,
            first_overflow_pointer,
        })
    }
}
