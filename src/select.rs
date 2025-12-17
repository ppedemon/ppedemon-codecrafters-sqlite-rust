use anyhow::*;
use nom_sql::*;
use std::collections::HashSet;

use crate::column;
use crate::condition::{ConditionLiterals, Eval, literal_to_col};
use crate::index::{CreateIndexStatement, index_for};
use crate::page::{BTreeLeafCell, BTreePage, DbHeader, Page};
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
    Prim(Vec<(usize, column::Column)>),
    Rich(ConditionExpression),
}

impl WhereSpec {
    pub fn prim(col_index: usize, column: column::Column) -> Self {
        WhereSpec::Prim(vec![(col_index, column)])
    }

    pub fn prim_many(pairs: Vec<(usize, column::Column)>) -> Self {
        WhereSpec::Prim(pairs)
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
            WhereSpec::Prim(cols) => Ok(cols
                .iter()
                .all(|(col_num, column)| row.columns[*col_num] == *column)),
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
    db_header: &DbHeader,
    stmt: &SelectStatement,
) -> Result<Vec<Vec<column::Column>>> {
    let table = get_table_name(stmt)?;
    let schema = schema::get_schema(file, db_header, table)?;
    let adapted_select = adapt(&schema, &stmt)?;

    let result = if let Some((index_root, _)) = get_usable_index(file, db_header, stmt)? {
        let (_, _, lit) = get_where_lits(stmt).iter().next().unwrap().clone();
        let table_root = schema::get_root_page(file, db_header, Some(table))?;
        index_select(
            file,
            db_header,
            &schema,
            &adapted_select.col_specs,
            lit,
            index_root,
            table_root,
        )
    } else {
        full_scan_select(file, db_header, Some(&schema), &adapted_select)
    };

    result.map(|records| process_aggregation(&adapted_select, records))
}

fn get_where_lits(stmt: &SelectStatement) -> HashSet<(&str, &Operator, &Literal)> {
    let where_cond = stmt.where_clause.as_ref();
    where_cond.map_or(HashSet::new(), |ce| ce.literals())
}

fn get_usable_index(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    stmt: &SelectStatement,
) -> Result<Option<(u64, CreateIndexStatement)>> {
    let cond_literals = get_where_lits(stmt);

    // We only support indexing on a single condition
    if cond_literals.len() != 1 {
        return Ok(None);
    }

    let (col, op, _) = cond_literals.iter().next().unwrap();

    // And the sole indexing condition must be: column = literal
    if **op != Operator::Equal {
        return Ok(None);
    }

    let table_name = get_table_name(stmt)?;
    index_for(file, db_header, table_name, col)
}

pub fn full_scan_select(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    schema: Option<&CreateTableStatement>,
    select_spec: &SelectSpec,
) -> Result<Vec<Vec<column::Column>>> {
    let mut results: Vec<Vec<column::Column>> = Vec::new();

    let table_name = select_spec.table_name.as_ref().map(|t| t.as_ref());
    let root_page_number = schema::get_root_page(file, db_header, table_name)?;
    let page = BTreePage::from_file(file, db_header, root_page_number)?;

    let mut stack = Vec::<(BTreePage, Option<u16>)>::with_capacity(10);
    stack.push((page, Some(0)));

    while !stack.is_empty() {
        let (page, index_opt) = stack.pop().unwrap();
        match page {
            BTreePage::Leaf(leaf_page) => {
                let mut collected = collect_leaf_cells(&leaf_page, schema, select_spec)?;
                results.append(&mut collected);
            }
            BTreePage::Interior(interior_page) => match index_opt {
                None => {
                    if let Some(page_number) = interior_page.get_header().rightmost_pointer {
                        let next_page = BTreePage::from_file(file, db_header, page_number as u64)?;
                        stack.push((next_page, Some(0)));
                    }
                }
                Some(index) => {
                    let next_index = if index + 1 == interior_page.get_header().num_cells {
                        None
                    } else {
                        Some(index + 1)
                    };
                    let cell_ptr = interior_page.cell_pointers[index as usize];
                    let page_number = interior_page.cells[&cell_ptr].child_page_number;
                    stack.push((BTreePage::Interior(interior_page), next_index));
                    let next_page = BTreePage::from_file(file, db_header, page_number as u64)?;
                    stack.push((next_page, Some(0)));
                }
            },
            _ => bail!("Unexpected page type {}", page.page_type()),
        };
    }

    Ok(results)
}

fn collect_leaf_cells(
    leaf_page: &Page<BTreeLeafCell>,
    schema: Option<&CreateTableStatement>,
    select_spec: &SelectSpec,
) -> Result<Vec<Vec<column::Column>>> {
    let mut results: Vec<Vec<column::Column>> = Vec::new();
    for cell_ptr in &leaf_page.cell_pointers {
        let cell = &leaf_page.cells[cell_ptr];
        if select_spec.satisfied_by(schema, &cell.record)? {
            let selected_columns = collect_cells(
                cell.rowid as u64,
                &cell.record,
                schema,
                &select_spec.col_specs,
            );
            results.push(selected_columns);
        }
    }
    Ok(results)
}

fn collect_cells(
    rowid: u64,
    record: &record::Record,
    schema: Option<&CreateTableStatement>,
    col_specs: &[ColSpec],
) -> Vec<column::Column> {
    let mut result = Vec::<column::Column>::new();
    for col_spec in col_specs {
        match col_spec {
            ColSpec::Star => {
                record.columns.iter().enumerate().for_each(|(i, col)| {
                    if schema.is_some_and(|sc| schema::index_is_rowid(i, sc)) {
                        result.push(column::Column::U64(rowid));
                    } else {
                        result.push(col.clone());
                    }
                });
            }
            ColSpec::Column(i) => {
                if schema.is_some_and(|sc| schema::index_is_rowid(*i, sc)) {
                    result.push(column::Column::U64(rowid));
                } else {
                    result.push(record.columns[*i].clone());
                }
            }
        }
    }
    result
}

fn index_select(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    table_schema: &CreateTableStatement,
    col_specs: &[ColSpec],
    key_lit: &Literal,
    index_root: u64,
    table_root: u64,
) -> Result<Vec<Vec<column::Column>>> {
    let key_col = literal_to_col(key_lit)?;
    let index_key = record::Record::from_columns(vec![key_col.clone(), column::Column::U8(0)]);
    index_walk(
        file,
        db_header,
        table_schema,
        col_specs,
        table_root,
        index_root,
        &index_key,
        1,
    )
}

#[derive(Debug)]
enum PageState {
    New,
    At(usize),
    Last(usize),
}

fn index_walk(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    table_schema: &CreateTableStatement,
    col_specs: &[ColSpec],
    table_root: u64,
    index_root: u64,
    key: &record::Record,
    key_len: usize,
) -> anyhow::Result<Vec<Vec<column::Column>>> {
    let mut result = Vec::<Vec<column::Column>>::new();

    let mut stack: Vec<(PageState, BTreePage)> = Vec::new();
    let root_page = BTreePage::from_file(file, db_header, index_root)?;
    stack.push((PageState::New, root_page));

    while !stack.is_empty() {
        let (st, curr_page) = stack.pop().unwrap();

        match (st, curr_page) {
            (PageState::New, BTreePage::IndexInterior(p)) => {
                let r = p.cell_pointers.binary_search_by_key(key, |ptr| {
                    let cell = &p.cells[ptr];
                    cell.record.clone()
                });
                let i = r.unwrap_or_else(|i| i);
                if i < p.cell_pointers.len() {
                    let cell = &p.cells[&p.cell_pointers[i]];
                    let page_number = cell.child_page_number as u64;
                    let page = BTreePage::from_file(file, db_header, page_number)?;
                    stack.push((PageState::At(i), BTreePage::IndexInterior(p)));
                    stack.push((PageState::New, page));
                } else {
                    let page_number = p.page_header.rightmost_pointer.unwrap() as u64;
                    let page = BTreePage::from_file(file, db_header, page_number)?;
                    stack.push((PageState::New, page));
                }
            }
            (PageState::At(i), BTreePage::IndexInterior(p)) => {
                let mut found = false;
                let cell = &p.cells[&p.cell_pointers[i]];
                if cell.record.columns[0..key_len] == key.columns[0..key_len] {
                    let cols = find_record(
                        file,
                        db_header,
                        table_schema,
                        col_specs,
                        table_root,
                        &cell.record,
                    )?;
                    result.push(cols);
                    found = true;
                }
                let next = i + 1;
                if next < p.cell_pointers.len() {
                    let cell = &p.cells[&p.cell_pointers[next]];
                    let page_number = cell.child_page_number as u64;
                    let page = BTreePage::from_file(file, db_header, page_number)?;
                    let parent_state = if found {
                        PageState::At(next)
                    } else {
                        PageState::Last(next)
                    };
                    stack.push((parent_state, BTreePage::IndexInterior(p)));
                    stack.push((PageState::New, page));
                } else {
                    let page_number = p.page_header.rightmost_pointer.unwrap() as u64;
                    let page = BTreePage::from_file(file, db_header, page_number)?;
                    stack.push((PageState::New, page));
                }
            }
            (PageState::Last(i), BTreePage::IndexInterior(p)) => {
                let cell = &p.cells[&p.cell_pointers[i]];
                let page_number = cell.child_page_number as u64;
                let page = BTreePage::from_file(file, db_header, page_number)?;
                stack.push((PageState::New, page));
            }
            (_, BTreePage::IndexLeaf(p)) => {
                let r = p.cell_pointers.binary_search_by_key(key, |ptr| {
                    let cell = &p.cells[ptr];
                    cell.record.clone()
                });
                let mut i = r.unwrap_or_else(|i| i);
                while i < p.cell_pointers.len() {
                    let cell = &p.cells[&p.cell_pointers[i]];
                    if cell.record.columns[0..key_len] == key.columns[0..key_len] {
                        let cols = find_record(
                            file,
                            db_header,
                            table_schema,
                            col_specs,
                            table_root,
                            &cell.record,
                        )?;
                        result.push(cols);
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            (_, page) => bail!("Not an index page {}", page.page_type()),
        }
    }

    Ok(result)
}

fn find_record(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    table_schema: &CreateTableStatement,
    col_specs: &[ColSpec],
    root_page_number: u64,
    index_record: &record::Record,
) -> Result<Vec<column::Column>> {
    let rowid = index_record.columns.last().unwrap().to_integer()?;
    let result = find_by_rowid(file, db_header, rowid, root_page_number)?
        .ok_or_else(|| anyhow!("Impossible: now record for rowid {}", rowid));
    result.map(|rec| collect_cells(rowid, &rec, Some(table_schema), col_specs))
}

fn find_by_rowid(
    file: &mut std::fs::File,
    db_header: &DbHeader,
    rowid: u64,
    root_page_number: u64,
) -> Result<Option<record::Record>> {
    let mut curr_page = BTreePage::from_file(file, db_header, root_page_number)?;
    let result = loop {
        match &curr_page {
            BTreePage::Interior(p) => {
                let r = p.cell_pointers.binary_search_by_key(&rowid, |ptr| {
                    let cell = &p.cells[ptr];
                    cell.rowid as u64
                });
                match r {
                    Result::Ok(i) => {
                        let cell = &p.cells[&p.cell_pointers[i]];
                        let page_number = cell.child_page_number as u64;
                        curr_page = BTreePage::from_file(file, db_header, page_number)?;
                    }
                    Err(i) => {
                        let page_number = if i < p.cell_pointers.len() {
                            p.cells[&p.cell_pointers[i]].child_page_number as u64
                        } else {
                            p.page_header.rightmost_pointer.unwrap() as u64
                        };
                        curr_page = BTreePage::from_file(file, db_header, page_number)?;
                    }
                }
            }
            BTreePage::Leaf(p) => {
                let r = p.cell_pointers.binary_search_by_key(&rowid, |ptr| {
                    let cell = &p.cells[ptr];
                    cell.rowid as u64
                });
                match r {
                    Result::Ok(i) => break Some(p.cells[&p.cell_pointers[i]].record.clone()),
                    Err(_) => break None,
                }
            }
            _ => bail!("Not a table page {}", curr_page.page_type()),
        }
    };
    Ok(result)
}

fn process_aggregation(
    select_spec: &SelectSpec,
    results: Vec<Vec<column::Column>>,
) -> Vec<Vec<column::Column>> {
    if select_spec.agg_specs.len() == 0 {
        results
    } else {
        let mut agg_results: Vec<column::Column> = Vec::new();
        for agg_spec in &select_spec.agg_specs {
            agg_results.push(agg_spec.eval(&results));
        }
        vec![agg_results]
    }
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
    let col_index = schema::index_in_schema(column.name.as_ref(), schema)?;
    Ok(ColSpec::Column(col_index))
}

fn to_aggspec(column: &Column, schema: &CreateTableStatement) -> Result<AggSpec> {
    if let Some(function_box) = &column.function {
        match function_box.as_ref() {
            FunctionExpression::CountStar => Ok(AggSpec::Count(ColSpec::Star)),
            FunctionExpression::Count(FunctionArguments::Column(column), _) => {
                let col_index = schema::index_in_schema(column.name.as_ref(), schema)?;
                Ok(AggSpec::Count(ColSpec::Column(col_index)))
            }
            other => bail!("Function not supported: {}", other),
        }
    } else {
        bail!("Impossible: using col spec column as function {}", column)
    }
}
