use std::fs::File;

use nom::Input;
use nom::branch::alt;
use nom::bytes::{
    complete::{tag, take_while1},
    tag_no_case,
};
use nom::character::complete::{line_ending, multispace0, multispace1};
use nom::error::{ErrorKind, ParseError};
use nom::sequence::delimited;

#[allow(deprecated)]
use nom::sequence::tuple;

use nom::{IResult, Parser};

use crate::column;
use crate::page;
use crate::select;

#[allow(unused)]
#[derive(Clone, Debug)]
pub struct CreateIndexStatement {
    pub name: String,
    pub table: String,
    pub column: String,
}

pub fn index_for(
    file: &mut File,
    db_header: &page::DbHeader,
    table_name: &str,
    column_name: &str,
) -> anyhow::Result<Option<(u64, CreateIndexStatement)>> {
    let select_spec = &select::SelectSpec::for_master_table()
        .with_col(select::ColSpec::Column(3))
        .with_col(select::ColSpec::Column(4))
        .with_cond(select::WhereSpec::prim_many(vec![
            (0, column::Column::Text("index".to_owned())),
            (2, column::Column::Text(table_name.to_owned())),
        ]));

    let result = select::full_scan_select(file, db_header, None, select_spec)?;
    if result.is_empty() {
        return Ok(None);
    } else {
        let index = parse_index(result[0][1].to_string()).map_err(|e| anyhow::Error::msg(e))?;
        if index.column == column_name {
            let root_page = u64::from_str_radix(result[0][0].to_string().as_str(), 10)?;
            Ok(Some((root_page, index)))
        } else {
            Ok(None)
        }
    }
}

fn parse_index<T: AsRef<str>>(i: T) -> Result<CreateIndexStatement, &'static str> {
    match index_creation(i.as_ref().trim().as_bytes()) {
        Ok((_, o)) => Ok(o),
        Err(_) => Err("failed to parse index"),
    }
}

#[allow(deprecated)]
fn index_creation(i: &[u8]) -> IResult<&[u8], CreateIndexStatement> {
    let (remaining_input, (_, _, _, _, index_name, _, _, _, table_name, _, _, column_name, _, _)) =
        tuple((
            tag_no_case("create"),
            multispace1,
            tag_no_case("index"),
            multispace1,
            sql_identifier,
            multispace1,
            tag_no_case("on"),
            multispace1,
            sql_identifier,
            multispace0,
            tag("("),
            sql_identifier,
            tag(")"),
            statement_terminator,
        ))(i)?;
    Ok((
        remaining_input,
        CreateIndexStatement {
            name: String::from_utf8(index_name.to_vec()).unwrap(),
            table: String::from_utf8(table_name.to_vec()).unwrap(),
            column: String::from_utf8(column_name.to_vec()).unwrap(),
        },
    ))
}

fn sql_identifier(i: &[u8]) -> IResult<&[u8], &[u8]> {
    take_while1(is_sql_identifier)(i)
}

fn is_sql_identifier(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'@'
}

fn statement_terminator(i: &[u8]) -> IResult<&[u8], ()> {
    let (remaining_input, _) =
        delimited(multispace0, alt((tag(";"), line_ending, eof)), multispace0).parse(i)?;
    Ok((remaining_input, ()))
}

fn eof<I: Copy + Input, E: ParseError<I>>(input: I) -> IResult<I, I, E> {
    if input.input_len() == 0 {
        Ok((input, input))
    } else {
        Err(nom::Err::Error(E::from_error_kind(input, ErrorKind::Eof)))
    }
}
