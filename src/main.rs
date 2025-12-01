use anyhow::{Result, bail};
use std::fs::File;

mod page;
mod select;
mod varint;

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
        _ => {
            let tokens: Vec<&str> = command.split_whitespace().collect();
            let table_name = *tokens.last().unwrap();
            let result = count(&args[1], table_name)?;
            println!("{}", result);
        },
    }

    Ok(())
}

fn dbinfo(database_path: &str) -> Result<(u16, u16)> {
    let mut file = File::open(database_path)?;
    let db_header = page::DbHeader::from_file(&mut file)?;
    let page_size = db_header.get_page_size();
    let page = page::BTreePage::from_file(&mut file, &db_header, 1)?;
    Ok((page_size, page.page_header.num_cells))
}

fn table_names(database_path: &str) -> Result<Vec<String>> {
    let mut file = File::open(database_path)?;
    let db_header = page::DbHeader::from_file(&mut file)?;

    let select_spec = select::SelectSpec::empty().with_col(select::ColSpec::Column(1));
    let result = select::select(
        &mut file,
        &db_header,
        None,
        &select_spec,
        &select::WhereSpec::All,
    )?;

    let mut results: Vec<String> = Vec::new();
    for row in &result {
        let table_name = row.get(0).unwrap().to_string();
        results.push(table_name);
    }

    Ok(results)
}

fn count(database_path: &str, table_name: &str) -> Result<u64> {
    let mut file = File::open(database_path)?;
    let db_header = page::DbHeader::from_file(&mut file)?;

    let agg = select::AggSpec::Count(select::ColSpec::Star);
    let select_spec = select::SelectSpec::empty().with_agg(agg);

    let result = select::select(
        &mut file,
        &db_header,
        Some(table_name),
        &select_spec,
        &select::WhereSpec::All,
    )?;

    if result.len() != 1 || result[0].len() != 1 {
        bail!("Unexpected result from COUNT query");
    }

    result[0][0].to_integer()
}