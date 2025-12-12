use anyhow::*;
use nom_sql::*;

use crate::column;
use crate::condition::Eval;
use crate::page;
use crate::page::BTreeLeafCell;
use crate::page::BTreePage;
use crate::record;
use crate::schema;

#[derive(Clone, Debug)]
pub enum ColSpec {
    Star,
    Column(usize),
}

#[derive(Clone, Debug)]
pub enum AggSpec {
    Count(ColSpec),
}

impl AggSpec {
    pub fn eval(&self, records: &Vec<Vec<column::Column>>) -> column::Column {
        match self {
            AggSpec::Count(col_spec) => {
                let count = records
                    .iter()
                    .filter(|record| match col_spec {
                        ColSpec::Star => true,
                        ColSpec::Column(idx) => record
                            .get(*idx)
                            .is_some_and(|col| col != &column::Column::Null),
                    })
                    .count();
                column::Column::U64(count as u64)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum WhereSpec {
    None,
    Prim(usize, column::Column),
    Rich(ConditionExpression),
}

impl WhereSpec {
    pub fn prim(col_index: usize, column: column::Column) -> Self {
        WhereSpec::Prim(col_index, column)
    }

    pub fn rich(exp: ConditionExpression) -> Self {
        WhereSpec::Rich(exp)
    }

    pub fn satisfied_by(
        &self,
        schema_opt: Option<&CreateTableStatement>,
        row: &record::Record,
    ) -> Result<bool> {
        match self {
            WhereSpec::None => Ok(true),
            WhereSpec::Prim(col_num, column) => Ok(row.columns[*col_num] == *column),
            WhereSpec::Rich(exp) => {
                if let Some(schema) = schema_opt {
                    let result = exp.eval(schema, &row.columns)?;
                    match result {
                        Literal::Integer(n) => Ok(n == 1),
                        _ => bail!("Unexpected where condition result {:?}", result),
                    }
                } else {
                    bail!("No schema specified for rich where condition {}", exp)
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct SelectSpec {
    table_name: Option<String>,
    col_specs: Vec<ColSpec>,
    agg_specs: Vec<AggSpec>,
    where_spec: WhereSpec,
}

impl SelectSpec {
    pub fn for_master_table() -> Self {
        SelectSpec {
            table_name: None,
            col_specs: Vec::new(),
            agg_specs: Vec::new(),
            where_spec: WhereSpec::None,
        }
    }

    pub fn for_table<T: AsRef<str>>(table: T) -> Self {
        SelectSpec {
            table_name: Some(table.as_ref().to_owned()),
            col_specs: Vec::new(),
            agg_specs: Vec::new(),
            where_spec: WhereSpec::None,
        }
    }

    pub fn with_col(mut self, col_spec: ColSpec) -> Self {
        self.col_specs.push(col_spec);
        self
    }

    pub fn with_agg(mut self, agg_spec: AggSpec) -> Self {
        self.agg_specs.push(agg_spec);
        self
    }

    pub fn with_cond(mut self, where_spec: WhereSpec) -> Self {
        self.where_spec = where_spec;
        self
    }

    pub fn satisfied_by(
        &self,
        schema_opt: Option<&CreateTableStatement>,
        record: &record::Record,
    ) -> Result<bool> {
        self.where_spec.satisfied_by(schema_opt, record)
    }
}

pub fn select(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    stmt: &SelectStatement,
) -> Result<Vec<Vec<column::Column>>> {
    let table = get_table_name(stmt)?;
    let schema = schema::get_schema(file, db_header, table)?;
    let adapted_select = adapt(&schema, &stmt)?;
    basic_select(file, db_header, Some(&schema), &adapted_select)
}

pub fn basic_select(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    schema: Option<&CreateTableStatement>,
    select_spec: &SelectSpec,
) -> Result<Vec<Vec<column::Column>>> {
    let mut results: Vec<Vec<column::Column>> = Vec::new();

    let table_name = select_spec.table_name.as_ref().map(|t| t.as_ref());
    let root_page_number = schema::get_root_page(file, db_header, table_name)?;
    let page = page::BTreePage::from_file(file, db_header, root_page_number)?;

    let mut stack = Vec::<(BTreePage, Option<u16>)>::with_capacity(10);
    stack.push((page, Some(0)));

    while !stack.is_empty() {
        let (page, index_opt) = stack.pop().unwrap();
        match page {
            page::BTreePage::Leaf(leaf_page) => {
                let mut collected = collect_leaf_cells(leaf_page.cells, schema, select_spec)?;
                results.append(&mut collected);
            }
            page::BTreePage::Interior(interior_page) => match index_opt {
                None => {
                    if let Some(page_number) = interior_page.get_header().rightmost_pointer {
                        let next_page =
                            page::BTreePage::from_file(file, db_header, page_number as u64)?;
                        stack.push((next_page, Some(0)));
                    }
                }
                Some(index) => {
                    let next_index = if index + 1 == interior_page.get_header().num_cells {
                        None
                    } else {
                        Some(index + 1)
                    };
                    let page_number = interior_page.cells[index as usize].child_page_number;
                    stack.push((page::BTreePage::Interior(interior_page), next_index));
                    let next_page =
                        page::BTreePage::from_file(file, db_header, page_number as u64)?;
                    stack.push((next_page, Some(0)));
                }
            },
        };
    }

    if select_spec.agg_specs.len() == 0 {
        Ok(results)
    } else {
        let mut agg_results: Vec<column::Column> = Vec::new();
        for agg_spec in &select_spec.agg_specs {
            agg_results.push(agg_spec.eval(&results));
        }
        Ok(vec![agg_results])
    }
}

fn collect_leaf_cells(
    cells: Vec<BTreeLeafCell>,
    schema: Option<&CreateTableStatement>,
    select_spec: &SelectSpec,
) -> Result<Vec<Vec<column::Column>>> {
    let mut results: Vec<Vec<column::Column>> = Vec::new();
    for cell in cells {
        if select_spec.satisfied_by(schema, &cell.record)? {
            let mut selected_columns: Vec<column::Column> = Vec::new();
            for col_spec in &select_spec.col_specs {
                match col_spec {
                    ColSpec::Star => {
                        cell.record.columns.iter().enumerate().for_each(|(i, col)| {
                            if schema.is_some_and(|sc| schema::index_is_rowid(i, sc)) {
                                selected_columns.push(column::Column::U64(cell.rowid as u64));
                            } else {
                                selected_columns.push(col.clone());
                            }
                        });
                    }
                    ColSpec::Column(i) => {
                        if schema.is_some_and(|sc| schema::index_is_rowid(*i, sc)) {
                            selected_columns.push(column::Column::U64(cell.rowid as u64));
                        } else {
                            selected_columns.push(cell.record.columns[*i].clone());
                        }
                    }
                }
            }
            results.push(selected_columns);
        }
    }
    Ok(results)
}

fn get_table_name(stmt: &SelectStatement) -> Result<&str> {
    if stmt.tables.len() > 1 {
        bail!("Unsupported select from multiple tables {}", stmt);
    }
    Ok(stmt.tables[0].name.as_ref())
}

fn adapt(schema: &CreateTableStatement, stmt: &SelectStatement) -> Result<SelectSpec> {
    if stmt.tables.len() > 1 {
        bail!("Select from tables not suppored");
    };
    let table_name: &str = stmt.tables[0].name.as_ref();

    let (cols, aggs): (Vec<_>, Vec<_>) = stmt.fields.iter().partition(|&field| match field {
        FieldDefinitionExpression::All | FieldDefinitionExpression::AllInTable(_) => true,
        FieldDefinitionExpression::Col(column) => column.function.is_none(),
        _ => false,
    });

    let spec_with_cols = cols.iter().try_fold(
        SelectSpec::for_table(table_name),
        |acc, &field| match field {
            FieldDefinitionExpression::All => Ok(acc.with_col(ColSpec::Star)),
            FieldDefinitionExpression::AllInTable(table) if table == table_name => {
                Ok(acc.with_col(ColSpec::Star))
            }
            FieldDefinitionExpression::Col(column) => Ok(acc.with_col(to_colspec(column, schema)?)),
            other => bail!("Field definition not supported: {}", other),
        },
    )?;

    let spec_with_aggs = aggs
        .iter()
        .try_fold(spec_with_cols, |acc, &field| match field {
            FieldDefinitionExpression::Col(column) => Ok(acc.with_agg(to_aggspec(column, schema)?)),
            other => bail!("Field definition not supported: {}", other),
        })?;

    match &stmt.where_clause {
        None => Ok(spec_with_aggs),
        Some(cond) => Ok(spec_with_aggs.with_cond(WhereSpec::rich(cond.to_owned()))),
    }
}

fn to_colspec(column: &Column, schema: &CreateTableStatement) -> Result<ColSpec> {
    if column.function.is_some() {
        bail!(
            "Impossible: using function column {} as col spec",
            column.name
        );
    }
    let col_index = index_in_schema(column.name.as_ref(), schema)?;
    Ok(ColSpec::Column(col_index))
}

fn to_aggspec(column: &Column, schema: &CreateTableStatement) -> Result<AggSpec> {
    if let Some(function_box) = &column.function {
        match function_box.as_ref() {
            FunctionExpression::CountStar => Ok(AggSpec::Count(ColSpec::Star)),
            FunctionExpression::Count(FunctionArguments::Column(column), _) => {
                let col_index = index_in_schema(column.name.as_ref(), schema)?;
                Ok(AggSpec::Count(ColSpec::Column(col_index)))
            }
            other => bail!("Function not supported: {}", other),
        }
    } else {
        bail!("Impossible: using col spec column as function {}", column)
    }
}

pub fn index_in_schema(column_name: &str, schema: &CreateTableStatement) -> Result<usize> {
    schema
        .fields
        .iter()
        .position(|field| field.column.name == column_name)
        .ok_or_else(|| anyhow!("Column not in schema: {}", column_name))
}
