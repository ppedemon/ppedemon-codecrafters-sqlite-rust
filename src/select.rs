use anyhow::Result;

use crate::page;

#[allow(dead_code)]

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

pub enum AggSpec {
    Count(ColSpec),
}

impl AggSpec {
  pub fn eval(&self, records: &Vec<Vec<page::Column>>) -> page::Column {
        match self {
            AggSpec::Count(col_spec) => {
                let count = records
                    .iter()
                    .filter(|record| {
                        match col_spec {
                            ColSpec::Star => true,
                            ColSpec::Column(idx) => record.get(*idx).is_some_and(|col| col != &page::Column::Null),
                        }
                    })
                    .count();
                page::Column::U64(count as u64)
            }
        }
    }
}

pub struct SelectSpec {
    col_specs: Vec<ColSpec>,
    agg_specs: Vec<AggSpec>,
}

impl SelectSpec {
    pub fn empty() -> Self {
        SelectSpec {
            col_specs: Vec::new(),
            agg_specs: Vec::new(),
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

    pub fn matches_column(&self, col_index: usize) -> bool {
        self.col_specs.iter().any(|spec| spec.matches_column(col_index))
    }
}

#[allow(dead_code)]
pub enum WhereSpec {
    All,
    Equals(usize, page::Column),
}

impl WhereSpec {
    pub fn eq(col_index: usize, value: page::Column) -> Self {
        WhereSpec::Equals(col_index, value)
    }

    pub fn satisfied_by(&self, record: &page::Record) -> bool {
        match self {
            WhereSpec::All => true,
            WhereSpec::Equals(col_index, value) => {
                record.columns.get(*col_index).is_some_and(|x| x == value)
            }
        }
    }
}

pub fn get_root_page(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    table_name: Option<&str>,
) -> Result<u64> {
    match table_name {
        None => Ok(1),
        Some(name) => {
            let select_spec = SelectSpec::empty().with_col(ColSpec::Column(3));

            let result = select(
                file,
                db_header,
                None,
                &select_spec,
                &WhereSpec::eq(1, page::Column::Text(name.to_string())),
            )?;
            assert!(
                result.len() == 1,
                "Expected exactly one table named {}",
                name
            );
            result[0][0].to_integer()
        }
    }
}

pub fn select(
    file: &mut std::fs::File,
    db_header: &page::DbHeader,
    table_name: Option<&str>,
    select_spec: &SelectSpec,
    where_spec: &WhereSpec,
) -> Result<Vec<Vec<page::Column>>> {
    let mut results: Vec<Vec<page::Column>> = Vec::new();

    let initial_page_number = get_root_page(file, db_header, table_name)?;
    let page = page::BTreePage::from_file(file, db_header, initial_page_number)?;

    for cell in page.cells {
        if where_spec.satisfied_by(&cell.record) {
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
