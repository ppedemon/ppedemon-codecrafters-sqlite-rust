use anyhow::{Result, bail};
use nom_sql::{SqlQuery, parse_query};
use std::{fmt::Display, fs::File};

mod condition;
mod page;
mod schema;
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
            exec_query(&args[1], command);
        }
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

    let select_spec = select::SelectSpec::for_master_table().with_col(select::ColSpec::Column(1));
    let result = select::exec_select(
        &mut file,
        &db_header,
        None,
        &select_spec
    )?;

    let mut results: Vec<String> = Vec::new();
    for row in &result {
        let table_name = row.get(0).unwrap().to_string();
        results.push(table_name);
    }

    Ok(results)
}

fn exec_query<T: AsRef<str> + Display>(database_path: &str, query: T) {
    let mut file = File::open(database_path).unwrap();
    let db_header = page::DbHeader::from_file(&mut file).unwrap();
    let parsed_query = parse_query(&query).map_err(|e| anyhow::Error::msg(e)).unwrap();
    match parsed_query {
        SqlQuery::Select(stmt) => {
            let result = select::select(&mut file, &db_header, &stmt).unwrap();
            print_result(&result);
        }
        _ => panic!("Unsupported query {}", query),
    }
}

fn print_result(result: &[Vec<page::Column>]) {
    for row in result {
        let mut first = true;
        for column in row {
            if first {
                first = false;
            } else {
                print!("|");
            }
            print!("{}", column);
        }
        println!();
    }
}

// fn count(database_path: &str, table_name: &str) -> Result<u64> {
//     let mut file = File::open(database_path)?;
//     let db_header = page::DbHeader::from_file(&mut file)?;

//     let query = 
//     let stmt = parse_query("SELECT COUNT(*) FROM" ++ );

//     let agg = select::AggSpec::Count(select::ColSpec::Star);
//     let select_spec = select::SelectSpec::for_table(table_name).with_agg(agg);

//     let result = select::select(
//         &mut file,
//         &db_header,
//         &select_spec
//     )?;

//     if result.len() != 1 || result[0].len() != 1 {
//         bail!("Unexpected result from COUNT query");
//     }

//     let schema_def = schema::get_schema(&mut file, &db_header, table_name)?;
//     println!("Schema for table {} is: {}", table_name, schema_def);

//     result[0][0].to_integer()
// }
