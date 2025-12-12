use anyhow::*;
use nom_sql::{
    ConditionBase, ConditionExpression, ConditionTree, CreateTableStatement, Literal, Operator,
    Real, SqlType,
};

use crate::column::Column;
use crate::select::index_in_schema;

pub trait Eval {
    fn eval(&self, schema: &CreateTableStatement, row: &[Column]) -> Result<Literal>;
}

impl Eval for ConditionExpression {
    fn eval(&self, schema: &CreateTableStatement, row: &[Column]) -> Result<Literal> {
        match self {
            ConditionExpression::ComparisonOp(cond) => eval_cond(cond, schema, row),
            ConditionExpression::Base(cond) => eval_base_cond(cond, schema, row),
            _ => bail!("Not supported condition {}", self),
        }
    }
}

fn eval_cond(
    cond: &ConditionTree,
    schema: &CreateTableStatement,
    row: &[Column],
) -> Result<Literal> {
    match cond.operator {
        Operator::Equal => {
            let eval_left = cond.left.eval(schema, row)?;
            let eval_right = cond.right.eval(schema, row)?;
            Ok(Literal::Integer(if eval_left == eval_right {
                1
            } else {
                0
            }))
        }
        _ => bail!("Unsupported condition {}", cond.operator),
    }
}

fn eval_base_cond(
    cond: &ConditionBase,
    schema: &CreateTableStatement,
    row: &[Column],
) -> Result<Literal> {
    match cond {
        ConditionBase::Literal(lit) => Ok(lit.to_owned()),
        ConditionBase::Field(column) => {
            let index = index_in_schema(&column.name, schema)?;
            let sql_type = &schema.fields[index].sql_type;
            Ok(column_to_literal(&row[index], &sql_type))
        }
        _ => bail!("Unsupported base condition {}", cond),
    }
}

fn column_to_literal(column: &Column, sql_type: &SqlType) -> Literal {
    match column {
        Column::Null => Literal::Null,
        Column::U8(n) => int_to_literal(*n as u64, sql_type),
        Column::U16(n) => int_to_literal(*n as u64, sql_type),
        Column::U24(n) => int_to_literal(*n as u64, sql_type),
        Column::U32(n) => int_to_literal(*n as u64, sql_type),
        Column::U48(n) => int_to_literal(*n as u64, sql_type),
        Column::U64(n) => int_to_literal(*n as u64, sql_type),
        Column::F64(n) => {
            let integral = n.trunc() as i32;
            let fractional = (n.fract() * 100000.0).round() as i32;
            Literal::FixedPoint(Real {
                integral,
                fractional,
            })
        }
        Column::Zero => Literal::from(0),
        Column::One => Literal::from(1),
        Column::Blob(bytes) => Literal::Blob(bytes.to_owned()),
        Column::Text(text) => Literal::String(text.to_owned()),
    }
}

fn int_to_literal(n: u64, sql_type: &SqlType) -> Literal {
    match sql_type {
        SqlType::Tinyint(_) | SqlType::Int(_) | SqlType::Bigint(_) => Literal::from(n as i64),
        SqlType::UnsignedTinyint(_) | SqlType::UnsignedInt(_) | SqlType::UnsignedBigint(_) => {
            Literal::from(n)
        }
        _ => panic!("Not a numeric type {}", sql_type),
    }
}
