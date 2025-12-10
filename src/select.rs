use std::fs::File;

use anyhow::*;
use nom_sql::*;

use crate::condition::Eval;
use crate::page;
use crate::schema;

#[derive(Clone, Debug)]
pub enum ColSpec {
    Star,
    Column(usize),
}

impl ColSpec {
    pub fn matches_column(&self, col_index: usize) -> bool {
        match self {
            ColSpec::Star => true,
            ColSpec::Column(idx) => *idx == col_index,
        }
    }
}

#[derive(Clone, Debug)]
pub enum AggSpec {
    Count(ColSpec),
}

impl AggSpec {
    pub fn eval(&self, records: &Vec<Vec<page::Column>>) -> page::Column {
        match self {
            AggSpec::Count(col_spec) => {
                let count = records
                    .iter()
                    .filter(|record| match col_spec {
                        ColSpec::Star => true,
                        ColSpec::Column(idx) => record
                            .get(*idx)
                            .is_some_and(|col| col != &page::Column::Null),
                    })
                    .count();
                page::Column::U64(count as u64)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum WhereSpec {
    None,
    Prim(usize, page::Column),
    Rich(ConditionExpression),
}

impl WhereSpec {
    pub fn prim(col_index: usize, column: page::Column) -> Self {
        WhereSpec::Prim(col_index, column)
    }

    pub fn rich(exp: ConditionExpression) -> Self {
        WhereSpec::Rich(exp)
    }

    pub fn satisfied_by(
        &self,
        schema_opt: Option<&CreateTableStatement>,
        row: &page::Record,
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

    pub fn matches_column(&self, col_index: usize) -> bool {
        self.col_specs
            .iter()
            .any(|spec| spec.matches_column(col_index))
    }

    pub fn satisfied_by(
        &self,
        schema_opt: Option<&CreateTableStatement>,
        record: &page::Record,
    ) -> Result<bool> {
        self.where_spec.satisfied_by(schema_opt, record)
    }
}

pub fn select(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    stmt: &SelectStatement,
) -> Result<Vec<Vec<page::Column>>> {
    let adapted_select = adapt(file, db_header, &stmt)?;
    if let Some(ref table) = adapted_select.table_name {
        let schema = schema::get_schema(file, db_header, table)?;
        exec_select(file, db_header, Some(&schema), &adapted_select)
    } else {
        bail!("Invalid select statement {}", stmt)
    }
}

pub fn exec_select(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    schema: Option<&CreateTableStatement>,
    select_spec: &SelectSpec,
) -> Result<Vec<Vec<page::Column>>> {
    let mut results: Vec<Vec<page::Column>> = Vec::new();

    let table_name = select_spec.table_name.as_ref().map(|t| t.as_ref());
    let initial_page_number = schema::get_root_page(file, db_header, table_name)?;
    let page = page::BTreePage::from_file(file, db_header, initial_page_number)?;

    for cell in page.cells {
        if select_spec.satisfied_by(schema, &cell.record)? {
            let mut selected_columns: Vec<page::Column> = Vec::new();
            for (i, column) in cell.record.columns.iter().enumerate() {
                if select_spec.matches_column(i) {
                    selected_columns.push(column.clone());
                }
            }
            results.push(selected_columns);
        }
    }

    if select_spec.agg_specs.len() == 0 {
        Ok(results)
    } else {
        let mut agg_results: Vec<page::Column> = Vec::new();
        for agg_spec in &select_spec.agg_specs {
            agg_results.push(agg_spec.eval(&results));
        }
        Ok(vec![agg_results])
    }
}

fn adapt(
    db_file: &mut File,
    db_header: &page::DbHeader,
    stmt: &SelectStatement,
) -> Result<SelectSpec> {
    if stmt.tables.len() > 1 {
        bail!("Select from tables not suppored");
    };
    let table_name: &str = stmt.tables[0].name.as_ref();
    let table_schema = &schema::get_schema(db_file, db_header, table_name)?;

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
            FieldDefinitionExpression::Col(column) => {
                Ok(acc.with_col(to_colspec(column, table_schema)?))
            }
            other => bail!("Field definition not supported: {}", other),
        },
    )?;

    let spec_with_aggs = aggs
        .iter()
        .try_fold(spec_with_cols, |acc, &field| match field {
            FieldDefinitionExpression::Col(column) => {
                Ok(acc.with_agg(to_aggspec(column, table_schema)?))
            }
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
