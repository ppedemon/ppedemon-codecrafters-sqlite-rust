use anyhow::*;
use nom_sql::{ColumnConstraint, SqlType, TableKey};
use nom_sql::{CreateTableStatement, SqlQuery};
use std::fs::File;

use crate::column;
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
                .with_cond(select::WhereSpec::Prim(vec![(
                    1,
                    column::Column::Text(name.to_string()),
                )]));
            let result = select::full_scan_select(file, db_header, None, &select_spec)?;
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
    let query_result = select::full_scan_select(
        db_file,
        &db_header,
        None,
        &select::SelectSpec::for_master_table()
            .with_col(select::ColSpec::Column(4))
            .with_cond(select::WhereSpec::prim(
                1,
                column::Column::Text(table_name.as_ref().to_owned()),
            )),
    )?;

    let schema_def = match &query_result[0][0] {
        column::Column::Text(s) => s,
        _ => bail!("Invalid schema definition for {}", table_name.as_ref()),
    };

    // Sad: create table queries are not parsed corectly by nom_sql, the replacements below fix this
    // Also: Who THE FUCK defines column names with spaces!?
    let schema = parse_schema(
        schema_def
            .replace("autoincrement", "auto_increment")
            .replace(r#"""#, "")
            .replace("size range", "size_range")
            .as_ref(),
    )?;

    Ok(schema)
}

pub fn index_is_rowid(index: usize, schema: &CreateTableStatement) -> bool {
    let column = &schema.fields[index];
    if let SqlType::Int(32) = column.sql_type {
        if column.constraints.contains(&ColumnConstraint::PrimaryKey) {
            return true;
        }
        if let Some(keys) = &schema.keys {
            return keys.iter().any(|k| match k {
                TableKey::PrimaryKey(cols) => cols.len() == 1 && cols[0].name == column.column.name,
                _ => false,
            });
        }
    }
    false
}

pub fn index_in_schema(column_name: &str, schema: &CreateTableStatement) -> Result<usize> {
    schema
        .fields
        .iter()
        .position(|field| field.column.name == column_name)
        .ok_or_else(|| anyhow!("Column not in schema: {}", column_name))
}
