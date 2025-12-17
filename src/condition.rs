use std::collections::{HashSet, VecDeque};

use anyhow::*;
use nom_sql::{
    ConditionBase, ConditionExpression, ConditionTree, CreateTableStatement,
    Literal, Operator, Real, SqlType,
};

use crate::column::Column;
use crate::schema::index_in_schema;

pub trait Eval {
    fn eval(&self, schema: &CreateTableStatement, row: &[Column]) -> Result<Literal>;
}

impl Eval for ConditionExpression {
    fn eval(&self, schema: &CreateTableStatement, row: &[Column]) -> Result<Literal> {
        match self {
            ConditionExpression::ComparisonOp(cond) => eval_cond(cond, schema, row),
            ConditionExpression::LogicalOp(cond) => eval_logical(cond, schema, row),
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

fn eval_logical(
    cond: &ConditionTree,
    schema: &CreateTableStatement,
    row: &[Column],
) -> Result<Literal> {
    match cond.operator {
        Operator::And => {
            let eval_left = cond.left.eval(schema, row)?;
            let eval_right = cond.right.eval(schema, row)?;
            match (eval_left, eval_right) {
                (Literal::Integer(left), Literal::Integer(right)) => {
                    Ok(Literal::Integer(if left & right == 0 { 0 } else { 1 }))
                }
                _ => bail!("Invalid condition {}", cond.operator),
            }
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

pub trait ConditionLiterals<'a> {
    fn literals(&'a self) -> HashSet<(&'a str, &'a Operator, &'a Literal)>;
}

impl<'a> ConditionLiterals<'a> for ConditionExpression {
    fn literals(&'a self) -> HashSet<(&'a str, &'a Operator, &'a Literal)> {
        let mut s = HashSet::<(&'a str, &'a Operator, &'a Literal)>::new();
        let mut q = VecDeque::<&Self>::new();
        q.push_back(self);
        while let Some(ce) = q.pop_front() {
            match ce {
                ConditionExpression::ComparisonOp(cond) | ConditionExpression::LogicalOp(cond) => {
                    match (cond.left.as_ref(), cond.right.as_ref()) {
                        (
                            ConditionExpression::Base(ConditionBase::Field(column)),
                            ConditionExpression::Base(ConditionBase::Literal(lit)),
                        ) => {
                            s.insert((column.name.as_str(), &cond.operator, lit));
                        }
                        _ => {
                            q.push_back(&cond.left);
                            q.push_back(&cond.right);
                        }
                    }
                }
                ConditionExpression::NegationOp(ce) | ConditionExpression::Bracketed(ce) => {
                    q.push_back(ce);
                }
                _ => {}
            }
        }
        s
    }
}

pub fn literal_to_col(lit: &Literal) -> Result<Column> {
    match lit {
        Literal::Null => Ok(Column::Null),
        Literal::Integer(0) => Ok(Column::Zero),
        Literal::Integer(1) => Ok(Column::One),
        Literal::Integer(n) => literal_to_col(&Literal::UnsignedInteger(*n as u64)),
        Literal::UnsignedInteger(n) => match n {
            0..255 => Ok(Column::U8(*n as u8)),
            0..65_535 => Ok(Column::U16(*n as u16)),
            0..16_777_215 => Ok(Column::U24(*n as u32)),
            0..4_294_967_295 => Ok(Column::U32(*n as u32)),
            0..281_474_976_710_655 => Ok(Column::U48(*n as u64)),
            _ => Ok(Column::U64(*n as u64)),
        },
        Literal::FixedPoint(real) => {
            let int_f = real.integral as f64;
            let frac_f = (real.fractional as f64) / (i32::MAX as f64 + 1.0);
            Ok(Column::F64(ordered_float::OrderedFloat(int_f + frac_f)))
        }
        Literal::String(s) => Ok(Column::Text(s.to_owned())),
        Literal::Blob(bytes) => Ok(Column::Blob(bytes.to_owned())),
        _ => bail!("Unsupported column type: {:?}", lit),
    }
}
