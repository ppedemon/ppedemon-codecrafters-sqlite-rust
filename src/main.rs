use anyhow::{Result, bail};
use std::fs::File;
use std::io::{SeekFrom, prelude::*};

fn main() -> Result<()> {
    let args = std::env::args().collect::<Vec<_>>();
    match args.len() {
        0 | 1 => bail!("Missing <database path> and <command>"),
        2 => bail!("Missing <command>"),
        _ => {}
    }

    let command = &args[2];
    match command.as_str() {
        ".dbinfo" => {
            let db_info = dbinfo(&args[1])?;
            println!("database page size: {}", db_info.0);
            print!("number of tables: {}", db_info.1);
        }
        ".tables" => {
            let tables = table_names(&args[1])?;
            for table in tables {
                print!("{} ", table);
            }
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    Ok(())
}

fn dbinfo(database_path: &str) -> Result<(u16, u16)> {
    let mut file = File::open(database_path)?;
    let mut header = [0; 112];
    file.read_exact(&mut header)?;

    let page_size = u16::from_be_bytes([header[16], header[17]]);
    let cell_number = u16::from_be_bytes([header[103], header[104]]);

    Ok((page_size, cell_number))
}

fn table_names(database_path: &str) -> Result<Vec<String>> {
    // Read DB header
    let mut file = File::open(database_path)?;
    let mut header = [0; 100];
    file.read_exact(&mut header)?;

    // Get page size, read page
    let page_size = u16::from_be_bytes([header[16], header[17]]);
    let mut page = vec![0; page_size as usize];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(page.as_mut_slice())?;


    // Grab # of cells from page header
    let page_type = page[100];
    let header_size = if page_type == 0x0a || page_type == 0x0d { 8 } else { 12 };
    let cell_count = u16::from_be_bytes([page[103], page[104]]);

    // Extract table name from each cell
    let mut table_names = Vec::with_capacity(cell_count as usize);
    (0..cell_count).for_each(|i| {
        let cell_array_offset = 100 + header_size + (i as usize) * 2;
        let cell_offset = u16::from_be_bytes([page[cell_array_offset], page[cell_array_offset + 1]]) as usize;
        let table_name = process_cell(page.as_slice(), cell_offset, 1).unwrap();
        table_names.push(table_name.to_string());
    });

    Ok(table_names)
}

fn process_cell(page: &[u8], cell_offset: usize, col_num: usize) -> Result<&str> {
    let mut offset = cell_offset;
    let (_, len) = varint(&page[offset..]);
    offset += len;
    let (_, len) = varint(&page[offset..]);
    offset += len;
    process_record(page, offset, col_num)
}

fn process_record(page: &[u8], record_offset: usize, col_num: usize) -> Result<&str> {
    let mut offset = record_offset;
    let (header_size, len) = varint(&page[offset..]);
    offset += len;
    let header_end = record_offset + (header_size as usize);

    let mut col_offset: usize = 0;

    let mut col: usize = 0;
    while offset < header_end {
        let (serial_type, len) = varint(&page[offset..]);
        let col_len = serial_type_len(serial_type);

        if col == col_num {
            let data_start = header_end + col_offset;
            let data_end = data_start + col_len;
            let data = &page[data_start..data_end];
            return Ok(std::str::from_utf8(data)?);
        }

        col_offset += col_len;
        offset += len;
        col += 1;
    }

    bail!("Column number {} not found", col_num);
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

#[allow(dead_code)]
fn varint(buf: &[u8]) -> (i64, usize) {
    let mut value = 0u64;
    let mut length = 0;

    for &byte in buf.iter().take(8) {
        value = (value << 7) | (byte as u64 & 0x7F);
        length += 1;
        if byte & 0x80 == 0 {
            return (value as i64, length);
        }
    }

    value = (value << 8) | (buf[8] as u64);
    length += 1;

    (value as i64, length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_varint() {
        let data = [0b10000010, 0b00000001];
        let (value, length) = varint(&data);
        assert_eq!(value, 257);
        assert_eq!(length, 2);
    }

    #[test]
    fn test_varint_single_byte() {
        let data = [0b00000010];
        let (value, length) = varint(&data);
        assert_eq!(value, 2);
        assert_eq!(length, 1);
    }

    #[test]
    fn test_varint_eight_bytes() {
        let data = [
            0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001,
            0b00000001,
        ];
        let (value, length) = varint(&data);
        assert_eq!(value, 0x02040810204081);
        assert_eq!(length, 8);
    }

    #[test]
    fn test_varint_nine_bytes() {
        let data = [
            0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001, 0b10000001,
            0b10000001, 0b00001111,
        ];
        let (value, length) = varint(&data);
        assert_eq!(value, 0x020408102040810f);
        assert_eq!(length, 9);
    }
}
