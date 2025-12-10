use anyhow::*;
use nom_sql::{CreateTableStatement, SqlQuery};
use std::fs::File;

use crate::page;
use crate::select;

pub fn get_root_page(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    table_name: Option<&str>,
) -> Result<u64> {
    match table_name {
        None => Ok(1),
        Some(name) => {
            let select_spec = select::SelectSpec::for_master_table()
                .with_col(select::ColSpec::Column(3))
                .with_cond(select::WhereSpec::Prim(1, page::Column::Text(name.to_string())));
            let result = select::exec_select(file, db_header, None, &select_spec)?;
            assert!(
                result.len() == 1,
                "Expected exactly one table named {}",
                name
            );
            result[0][0].to_integer()
        }
    }
}

fn parse_schema(schema: &str) -> Result<CreateTableStatement> {
    let query = nom_sql::parse_query_bytes(schema).map_err(|e| anyhow::Error::msg(e))?;
    match query {
        SqlQuery::CreateTable(stmt) => Ok(stmt),
        _ => bail!("Invalid schema for {}", schema),
    }
}

pub fn get_schema<T: AsRef<str>>(
    db_file: &mut File,
    db_header: &page::DbHeader,
    table_name: T,
) -> Result<CreateTableStatement> {
    let query_result = select::exec_select(
        db_file,
        &db_header,
        None,
        &select::SelectSpec::for_master_table()
            .with_col(select::ColSpec::Column(4))
            .with_cond(select::WhereSpec::prim(
                1,
                page::Column::Text(table_name.as_ref().to_owned()),
            )),
    )?;

    let schema_def = match &query_result[0][0] {
        page::Column::Text(s) => s,
        _ => bail!("Invalid schema definition for {}", table_name.as_ref()),
    };

    let schema = parse_schema(
        schema_def
            .replace("autoincrement", "auto_increment")
            .as_ref(),
    )?;

    Ok(schema)
}
