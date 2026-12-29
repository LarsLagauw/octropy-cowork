//! The database's ops: upstream's whole write surface. A request's ops apply together or not at
//! all: they change a copy, which is kept only when every one of them went through.

use chrono::Utc;
use cowork_core::now_ms;
use databases_types::cast::{CastKind, Contents, cast};
use databases_types::position::{Position, key_between, keys_between};
use databases_types::views::{
    CardPosition, DatabaseView, FilterGroup, FilterNode, LaneKey, NewView, RequestedLayout, ViewLayout,
    ViewPosition, arrange_lane, place_card,
};
use databases_types::{
    CellValue, CellWrite, ColumnChange, ColumnId, ColumnKind, ColumnResult, DatabaseId, DatabaseOp, NewColumn,
    NewOption, OpResult, OptionId, OptionRef, RowChanges, RowId, RowsChange, RowsResult, TableChange, TableId,
    TableResult, TableVersion, TakenId, VersionedTable, FormulaType, ViewChange, ViewId, ViewResult,
};
use serde_json::{Value, json};

use super::values::{self, Read};
use super::{Choice, Column, Db, Row, Table};
use crate::data::Data;
use crate::properties::Definitions;

/// Why a request was refused, in upstream's form.
pub struct Refused {
    pub message: String,
    pub op: usize,
    pub row: Option<usize>,
    pub column: Option<ColumnId>,
    pub taken: Option<TakenId>,
}

struct Fault {
    message: String,
    row: Option<usize>,
    column: Option<ColumnId>,
    taken: Option<TakenId>,
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Fault { message, row: None, column: None, taken: None }
    }
}

impl From<&str> for Fault {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl<E: std::fmt::Display> From<(E,)> for Fault {
    fn from((e,): (E,)) -> Self {
        e.to_string().into()
    }
}

fn taken(id: TakenId) -> Fault {
    Fault { message: "that id is taken".into(), row: None, column: None, taken: Some(id) }
}

/// What an op did, before the tables' new versions are known.
enum Done {
    Table(TableId, TableResult),
    Column(TableId, ColumnId, ColumnResult),
    Rows(TableId, RowsResult),
    View(TableId, ViewId, ViewResult),
    Tables(Vec<TableId>),
}

struct Batch<'a> {
    db: &'a mut Db,
    data: &'a Data,
    database: DatabaseId,
}

/// Applies `ops` to `db`. After an error `db` is half changed and must be thrown away.
pub fn apply(data: &Data, database: DatabaseId, db: &mut Db, ops: &[DatabaseOp]) -> Result<Vec<OpResult>, Refused> {
    let mut batch = Batch { db, data, database };
    let mut done = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        done.push(batch.one(op).map_err(|f| Refused {
            message: f.message,
            op: index,
            row: f.row,
            column: f.column,
            taken: f.taken,
        })?);
    }
    // A later version than any this table has had, on this computer or another.
    let now = now_ms() as i64;
    let mut touched: Vec<TableId> = done
        .iter()
        .flat_map(|d| match d {
            Done::Table(t, _) | Done::Column(t, _, _) | Done::Rows(t, _) | Done::View(t, _, _) => vec![*t],
            Done::Tables(all) => all.clone(),
        })
        .collect();
    touched.sort();
    touched.dedup();
    for id in touched {
        if let Some(table) = db.tables.get_mut(&id) {
            table.version = now.max(table.version + 1);
        }
    }
    let version = |t: TableId| TableVersion(db.tables.get(&t).map_or(now, |t| t.version));
    Ok(done
        .into_iter()
        .map(|d| match d {
            Done::Table(table, change) => {
                let table_version = db.tables.contains_key(&table).then(|| version(table));
                OpResult::Table { table, table_version, change }
            }
            Done::Column(table, column, change) => {
                OpResult::Column { table, column, table_version: version(table), change }
            }
            Done::Rows(table, change) => OpResult::Rows { table, table_version: version(table), change },
            Done::View(table, view, change) => OpResult::View { table, view, table_version: version(table), change },
            Done::Tables(all) => OpResult::ReorderTables {
                tables: all.iter().map(|t| VersionedTable { table: *t, version: version(*t) }).collect(),
            },
        })
        .collect())
}

fn clean(name: &str) -> Result<String, Fault> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a name is needed".into());
    }
    if name.chars().count() > 200 {
        return Err("that name is too long".into());
    }
    Ok(name.to_owned())
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn last<'a>(all: impl Iterator<Item = &'a Position>) -> Result<Position, Fault> {
    Ok(key_between(all.max(), None).map_err(|e| (e,))?)
}

/// `order` as fresh keys, when it names exactly `have`.
fn reorder<T: Ord + Copy>(have: Vec<T>, order: &[T]) -> Result<Vec<(T, Position)>, Fault> {
    let (mut a, mut b) = (have, order.to_vec());
    a.sort();
    b.sort();
    if a != b {
        return Err("the new order must name each of them once".into());
    }
    let keys = keys_between(None, None, order.len()).map_err(|e| (e,))?;
    Ok(order.iter().copied().zip(keys).collect())
}

fn takes_options(kind: ColumnKind) -> bool {
    matches!(kind, ColumnKind::Select { .. } | ColumnKind::SelectNumber { .. } | ColumnKind::Tag)
}

impl Batch<'_> {
    fn one(&mut self, op: &DatabaseOp) -> Result<Done, Fault> {
        match op {
            DatabaseOp::Table { table, change } => self.table(*table, change),
            DatabaseOp::Column { table, column, change } => {
                self.existing(*table)?;
                self.column(*table, *column, change).map(|c| Done::Column(*table, *column, c))
            }
            DatabaseOp::Rows { table, change } => {
                self.existing(*table)?;
                self.rows(*table, change).map(|r| Done::Rows(*table, r))
            }
            DatabaseOp::View { table, view, change } => {
                self.existing(*table)?;
                self.view(*table, *view, change).map(|v| Done::View(*table, *view, v))
            }
            DatabaseOp::ReorderTables { order } => {
                for (id, at) in reorder(self.db.tables.keys().copied().collect(), order)? {
                    if let Some(table) = self.db.tables.get_mut(&id) {
                        table.at = at;
                    }
                }
                Ok(Done::Tables(order.clone()))
            }
        }
    }

    fn existing(&self, table: TableId) -> Result<&Table, Fault> {
        self.db.tables.get(&table).ok_or_else(|| "there is no such table".into())
    }

    fn table(&mut self, id: TableId, change: &TableChange) -> Result<Done, Fault> {
        let free = |db: &Db, name: &str| -> Result<(), Fault> {
            if db.tables.iter().any(|(t, x)| *t != id && same(&x.name, name)) {
                return Err(format!("there is already a table called \"{name}\"").into());
            }
            Ok(())
        };
        let result = match change {
            TableChange::Create { name } => {
                if self.db.tables.contains_key(&id) {
                    return Err(taken(TakenId::Table(id)));
                }
                let name = clean(name)?;
                free(self.db, &name)?;
                let at = last(self.db.tables.values().map(|t| &t.at))?;
                self.db.tables.insert(id, Table { name, at, version: 0 });
                TableResult::Created
            }
            TableChange::Rename { name, previous_name } => {
                let current = self.existing(id)?.name.clone();
                if previous_name.as_ref().is_some_and(|p| *p != current) {
                    return Err("somebody else renamed the table".into());
                }
                let name = clean(name)?;
                free(self.db, &name)?;
                if let Some(table) = self.db.tables.get_mut(&id) {
                    table.name = name;
                }
                TableResult::Renamed
            }
            TableChange::Delete => {
                self.existing(id)?;
                if self.db.tables.len() == 1 {
                    return Err("a database keeps at least one table".into());
                }
                let pointed = self.db.columns.values().any(|c| {
                    c.table != id && matches!(c.kind, ColumnKind::Relation { table, .. } if table == id)
                });
                if pointed {
                    return Err("another table's relation points at this one".into());
                }
                self.db.tables.remove(&id);
                let columns: Vec<ColumnId> = self.db.columns_of(id).iter().map(|(c, _)| *c).collect();
                self.db.columns.retain(|c, _| !columns.contains(c));
                self.db.options.retain(|(c, _), _| !columns.contains(c));
                self.db.rows.retain(|_, r| r.table != id);
                self.db.views.retain(|_, v| v.table_id != id);
                self.tidy_positions();
                TableResult::Deleted
            }
            TableChange::ReorderColumns { order } => {
                self.existing(id)?;
                let have = self.db.columns_of(id).iter().map(|(c, _)| *c).collect();
                for (column, at) in reorder(have, order)? {
                    if let Some(column) = self.db.columns.get_mut(&column) {
                        column.at = at;
                    }
                }
                TableResult::ColumnsReordered
            }
            TableChange::ReorderViews { order } => {
                self.existing(id)?;
                let have = self.db.views_of(id).iter().map(|v| v.id).collect();
                let placed = reorder(have, order)?;
                for (view, at) in &placed {
                    if let Some(view) = self.db.views.get_mut(view) {
                        view.position = at.clone();
                    }
                }
                TableResult::ViewsReordered {
                    positions: placed.into_iter().map(|(view, position)| ViewPosition { view, position }).collect(),
                }
            }
        };
        Ok(Done::Table(id, result))
    }

    fn tidy_positions(&mut self) {
        let db = &mut *self.db;
        db.positions.retain(|(view, row), _| db.views.contains_key(view) && db.rows.contains_key(row));
    }

    fn name_free(&self, table: TableId, column: ColumnId, name: &str) -> Result<(), Fault> {
        if self.db.columns_of(table).iter().any(|(id, c)| *id != column && same(&c.name, name)) {
            return Err(format!("there is already a column called \"{name}\"").into());
        }
        Ok(())
    }

    fn here(&self, table: TableId, column: ColumnId) -> Result<&Column, Fault> {
        self.db.columns.get(&column).filter(|c| c.table == table).ok_or_else(|| "there is no such column".into())
    }

    /// Adds choices a column does not have yet; answers those it added.
    fn add_options(&mut self, column: ColumnId, options: &[NewOption]) -> Result<Vec<OptionId>, Fault> {
        let numbers = matches!(
            self.db.columns.get(&column).map(|c| c.kind),
            Some(ColumnKind::SelectNumber { .. })
        );
        let mut added = Vec::new();
        for option in options {
            if self.db.options.keys().any(|(_, o)| *o == option.id) {
                return Err(taken(TakenId::Option(option.id)));
            }
            let label = clean(&option.label)?;
            if values::option_named(self.db, column, &label).is_some() {
                continue;
            }
            let value = if numbers {
                json!(label.parse::<f64>().map_err(|_| format!("\"{label}\" is not a number"))?)
            } else {
                json!(label)
            };
            let at = last(self.db.choices(column).iter().map(|(_, o)| &o.at))?;
            self.db.options.insert((column, option.id), Choice { value, color: None, at });
            added.push(option.id);
        }
        Ok(added)
    }

    /// The option with a label, added when the column lacks it.
    fn option_for(&mut self, column: ColumnId, label: &str) -> Result<OptionId, Fault> {
        if let Some(found) = values::option_named(self.db, column, label) {
            return Ok(found);
        }
        let id = OptionId::generate();
        self.add_options(column, &[NewOption { id, label: label.to_owned() }])?;
        Ok(id)
    }

    fn formula_type(&self, table: TableId, own: ColumnId, formula: &databases_types::Formula) -> Result<ColumnKind, Fault> {
        let shape = values::shape(self.db, table);
        Ok(match database_sql_engine::formula::check(&shape, Some(own), formula)? {
            FormulaType::Number => ColumnKind::Number,
            FormulaType::Date => ColumnKind::Date,
        })
    }

    fn column(&mut self, table: TableId, id: ColumnId, change: &ColumnChange) -> Result<ColumnResult, Fault> {
        Ok(match change {
            ColumnChange::Create { definition, after } => {
                if self.db.columns.contains_key(&id) {
                    return Err(taken(TakenId::Column(id)));
                }
                let at = {
                    let all = self.db.columns_of(table);
                    let index = after.and_then(|a| all.iter().position(|(c, _)| *c == a));
                    let lower = match index {
                        Some(i) => Some(&all[i].1.at),
                        None => all.last().map(|(_, c)| &c.at),
                    };
                    let upper = index.and_then(|i| all.get(i + 1)).map(|(_, c)| &c.at);
                    key_between(lower, upper).map_err(|e| (e,))?
                };
                self.create_column(table, id, at, definition)?;
                ColumnResult::Created
            }
            ColumnChange::Rename { name, previous_name } => {
                let current = self.here(table, id)?.name.clone();
                if previous_name.as_ref().is_some_and(|p| *p != current) {
                    return Err("somebody else renamed the column".into());
                }
                let name = clean(name)?;
                self.name_free(table, id, &name)?;
                if let Some(column) = self.db.columns.get_mut(&id) {
                    column.name = name;
                }
                ColumnResult::Renamed
            }
            ColumnChange::ChangeType { to } => {
                self.change_type(table, id, *to)?;
                ColumnResult::TypeChanged
            }
            ColumnChange::Delete => {
                self.delete_column(table, id)?;
                ColumnResult::Deleted
            }
            ColumnChange::AddOptions { options } => {
                if !takes_options(self.here(table, id)?.kind) {
                    return Err("that column has no options".into());
                }
                ColumnResult::OptionsAdded { added: self.add_options(id, options)? }
            }
            ColumnChange::UpdateOption { option, label, color } => {
                self.here(table, id)?;
                if let Some(label) = label {
                    let label = clean(label)?;
                    if values::option_named(self.db, id, &label).is_some_and(|o| o != *option) {
                        return Err(format!("there is already an option called \"{label}\"").into());
                    }
                    let numbers = matches!(self.here(table, id)?.kind, ColumnKind::SelectNumber { .. });
                    let value = if numbers {
                        json!(label.parse::<f64>().map_err(|_| format!("\"{label}\" is not a number"))?)
                    } else {
                        json!(label)
                    };
                    self.db.options.get_mut(&(id, *option)).ok_or("there is no such option")?.value = value;
                }
                if let Some(color) = color {
                    self.db.options.get_mut(&(id, *option)).ok_or("there is no such option")?.color = color.clone();
                }
                ColumnResult::OptionUpdated
            }
            ColumnChange::DeleteOption { option } => {
                self.here(table, id)?;
                self.db.options.remove(&(id, *option)).ok_or("there is no such option")?;
                for row in self.db.rows.values_mut() {
                    let Some(CellValue::Options(mut refs)) = row.cells.get(&id).and_then(values::cell) else {
                        continue;
                    };
                    refs.retain(|r| *r != OptionRef::Id(*option));
                    match values::stored(&CellValue::Options(refs)) {
                        Some(value) => row.cells.insert(id, value),
                        None => row.cells.remove(&id),
                    };
                }
                for view in self.db.views.values_mut() {
                    if let ViewLayout::Board { lanes, .. } = &mut view.layout {
                        lanes.retain(|lane| lane.key != LaneKey::Option(*option));
                    }
                }
                ColumnResult::OptionDeleted
            }
            ColumnChange::SetFormula { formula } => {
                if self.here(table, id)?.formula.is_none() {
                    return Err("that column is not computed".into());
                }
                let kind = self.formula_type(table, id, formula)?;
                if let Some(column) = self.db.columns.get_mut(&id) {
                    column.kind = kind;
                    column.formula = Some(formula.clone());
                }
                ColumnResult::FormulaSet
            }
            ColumnChange::SetEntityProperty { .. } => {
                return Err("columns that show another item's property are not part of this app".into());
            }
        })
    }

    fn create_column(&mut self, table: TableId, id: ColumnId, at: Position, definition: &NewColumn) -> Result<(), Fault> {
        match definition {
            NewColumn::New { name, kind, options, infer_type } => {
                let name = clean(name)?;
                self.name_free(table, id, &name)?;
                if let ColumnKind::Relation { database, table: target } = *kind
                    && database == self.database
                {
                    self.existing(target)?;
                }
                let column = Column { table, name, at, kind: *kind, formula: None, infer: *infer_type };
                self.db.columns.insert(id, column);
                if !options.is_empty() {
                    if !takes_options(*kind) {
                        return Err("that type has no options".into());
                    }
                    self.add_options(id, options)?;
                }
            }
            NewColumn::Derived { name, formula } => {
                let name = clean(name)?;
                self.name_free(table, id, &name)?;
                let kind = self.formula_type(table, id, formula)?;
                let column = Column { table, name, at, kind, formula: Some(formula.clone()), infer: false };
                self.db.columns.insert(id, column);
            }
            // A property the person made elsewhere comes in as a column of the same type and options.
            NewColumn::Existing { property } => {
                let property = super::key(property);
                let all = Definitions::load(self.data);
                let found = all.0.get(&property).ok_or("there is no such property")?;
                let multi = found.multi;
                let kind = match found.data_type.as_str() {
                    "NUMBER" => ColumnKind::Number,
                    "BOOLEAN" => ColumnKind::Boolean,
                    "DATE" => ColumnKind::Date,
                    "DATE_RANGE" => ColumnKind::DateRange,
                    "LINK" => ColumnKind::Link,
                    "SELECT_STRING" => ColumnKind::Select { multi },
                    "SELECT_NUMBER" => ColumnKind::SelectNumber { multi },
                    "TAG" => ColumnKind::Tag,
                    "ENTITY" => ColumnKind::Entity {
                        target: serde_json::from_value(json!(found.entity)).map_err(|e| (e,))?,
                        multi,
                    },
                    _ => ColumnKind::Text,
                };
                let name = clean(&found.name)?;
                self.name_free(table, id, &name)?;
                self.db.columns.insert(id, Column { table, name, at, kind, formula: None, infer: false });
                let options: Vec<NewOption> = found
                    .options
                    .iter()
                    .map(|o| NewOption { id: OptionId::generate(), label: values::option_label(&o.value) })
                    .collect();
                if takes_options(kind) {
                    self.add_options(id, &options)?;
                }
            }
            NewColumn::EntityProperty { .. } => {
                return Err("columns that show another item's property are not part of this app".into());
            }
        }
        Ok(())
    }

    fn change_type(&mut self, table: TableId, id: ColumnId, to: ColumnKind) -> Result<(), Fault> {
        let column = self.here(table, id)?.clone();
        if column.formula.is_some() {
            return Err("a computed column's type follows its formula".into());
        }
        if column.kind == to {
            return Ok(());
        }
        let filled: Vec<(RowId, Value)> =
            self.db.rows.iter().filter_map(|(r, row)| Some((*r, row.cells.get(&id)?.clone()))).collect();
        let contents = if filled.is_empty() { Contents::Empty } else { Contents::Filled };
        if let databases_types::cast::Cast::Never(why) = cast(CastKind::from(column.kind), CastKind::from(to), contents)
        {
            return Err(why.into());
        }
        // Read every cell as text under the old type before the column changes.
        let texts: Vec<(RowId, String)> =
            filled.iter().map(|(r, v)| (*r, values::text(self.db, id, v, self.data))).collect();
        let converted: Vec<(RowId, Read)> = texts
            .iter()
            .map(|(r, text)| {
                values::read_text(text, to)
                    .map(|read| (*r, read))
                    .ok_or_else(|| format!("\"{text}\" does not fit a {to} column"))
            })
            .collect::<Result<_, _>>()?;
        if let Some(column) = self.db.columns.get_mut(&id) {
            column.kind = to;
            column.infer = false;
        }
        if !(takes_options(column.kind) && takes_options(to)) {
            self.db.options.retain(|(c, _), _| *c != id);
        }
        for (row, read) in converted {
            let value = match read {
                Read::Value(value) => values::stored(&value),
                Read::Labels(labels) => {
                    let mut refs = Vec::new();
                    for label in labels {
                        refs.push(OptionRef::Id(self.option_for(id, &label)?));
                    }
                    values::stored(&CellValue::Options(refs))
                }
            };
            if let Some(row) = self.db.rows.get_mut(&row) {
                match value {
                    Some(value) => row.cells.insert(id, value),
                    None => row.cells.remove(&id),
                };
                row.updated = now_ms();
            }
        }
        Ok(())
    }

    fn delete_column(&mut self, table: TableId, id: ColumnId) -> Result<(), Fault> {
        self.here(table, id)?;
        if self.db.columns_of(table).len() == 1 {
            return Err("a table keeps at least one column".into());
        }
        let used = self.db.columns.values().any(|c| c.formula.as_ref().is_some_and(|f| f.columns().contains(&id)));
        if used {
            return Err("a formula uses this column".into());
        }
        let grouping = self.db.views.values().any(|v| match &v.layout {
            ViewLayout::Board { group_by, .. } => *group_by == id,
            ViewLayout::Timeline { range, .. } => *range == id,
            ViewLayout::Table { .. } => false,
        });
        if grouping {
            return Err("a board or timeline is built on this column".into());
        }
        self.db.columns.remove(&id);
        self.db.options.retain(|(c, _), _| *c != id);
        for row in self.db.rows.values_mut() {
            row.cells.remove(&id);
        }
        let first = self.db.columns_of(table).first().map(|(c, _)| *c);
        for view in self.db.views.values_mut().filter(|v| v.table_id == table) {
            match &mut view.layout {
                ViewLayout::Table { columns } => columns.retain(|c| c.column != id),
                ViewLayout::Board { title, card_fields, .. } => {
                    card_fields.retain(|c| *c != id);
                    if *title == id && let Some(first) = first {
                        *title = first;
                    }
                }
                ViewLayout::Timeline { title, group_by, bar_fields, color_by, .. } => {
                    bar_fields.retain(|c| *c != id);
                    group_by.take_if(|c| *c == id);
                    color_by.take_if(|c| *c == id);
                    if *title == id && let Some(first) = first {
                        *title = first;
                    }
                }
            }
            view.query.sort.retain(|s| s.column != id);
            if let Some(filter) = &mut view.query.filter {
                forget(filter, id);
            }
            if let Some(display) = &view.display {
                view.display = Some(display.without_column(id));
            }
        }
        Ok(())
    }

    /// The cells a write gives a row, checked.
    fn cells(&self, table: TableId, writes: &[CellWrite], row: usize) -> Result<Vec<(ColumnId, Option<Value>)>, Fault> {
        writes
            .iter()
            .map(|write| {
                let fault = |message: String| Fault {
                    message,
                    row: Some(row),
                    column: Some(write.column),
                    taken: None,
                };
                let column = self
                    .db
                    .columns
                    .get(&write.column)
                    .filter(|c| c.table == table)
                    .ok_or_else(|| fault("there is no such column".into()))?;
                Ok((write.column, values::fit(self.db, write.column, column, &write.value).map_err(fault)?))
            })
            .collect()
    }

    fn write(&mut self, table: TableId, row: RowId, index: usize, writes: &[CellWrite]) -> Result<(), Fault> {
        if self.db.rows.get(&row).is_none_or(|r| r.table != table) {
            return Err(Fault { message: "there is no such row".into(), row: Some(index), column: None, taken: None });
        }
        let cells = self.cells(table, writes, index)?;
        if let Some(row) = self.db.rows.get_mut(&row) {
            for (column, value) in cells {
                match value {
                    Some(value) => row.cells.insert(column, value),
                    None => row.cells.remove(&column),
                };
            }
            row.updated = now_ms();
        }
        Ok(())
    }

    fn rows(&mut self, table: TableId, change: &RowsChange) -> Result<RowsResult, Fault> {
        Ok(match change {
            RowsChange::Insert { rows, ids } => {
                if ids.as_ref().is_some_and(|ids| ids.len() != rows.len()) {
                    return Err("there must be one id for each row".into());
                }
                let lower = self.db.rows_of(table).last().map(|(_, r)| r.at.clone());
                let places = keys_between(lower.as_ref(), None, rows.len()).map_err(|e| (e,))?;
                // Each row a moment later than the one before, so lists by age keep the order.
                let mut created = self.db.rows.values().map(|r| r.created + 1).max().unwrap_or(0).max(now_ms());
                let mut added = Vec::new();
                for (index, (writes, at)) in rows.iter().zip(places).enumerate() {
                    let id = ids.as_ref().map_or_else(RowId::generate, |ids| ids[index]);
                    if self.db.rows.contains_key(&id) {
                        return Err(taken(TakenId::Row(id)));
                    }
                    let row = Row {
                        table,
                        at,
                        created,
                        updated: created,
                        by: self.data.me().0,
                        cells: Default::default(),
                    };
                    self.db.rows.insert(id, row);
                    self.write(table, id, index, writes)?;
                    if let Some(row) = self.db.rows.get_mut(&id) {
                        row.updated = created;
                    }
                    created += 1;
                    added.push(id);
                }
                RowsResult::Inserted { rows: added }
            }
            RowsChange::Update { changes } => {
                let affected = match changes {
                    RowChanges::Uniform { rows, cells } => {
                        for (index, row) in rows.iter().enumerate() {
                            self.write(table, *row, index, cells)?;
                        }
                        rows.len()
                    }
                    RowChanges::PerRow { rows } => {
                        for (index, change) in rows.iter().enumerate() {
                            self.write(table, change.row, index, &change.cells)?;
                        }
                        rows.len()
                    }
                };
                RowsResult::Updated { affected: affected as u32 }
            }
            RowsChange::Delete { rows } => {
                for (index, row) in rows.iter().enumerate() {
                    if self.db.rows.get(row).is_none_or(|r| r.table != table) {
                        return Err(Fault {
                            message: "there is no such row".into(),
                            row: Some(index),
                            column: None,
                            taken: None,
                        });
                    }
                    self.db.rows.remove(row);
                }
                self.unlink(rows);
                self.tidy_positions();
                RowsResult::Deleted { affected: rows.len() as u32 }
            }
        })
    }

    /// Takes removed rows out of the relations that pointed at them.
    fn unlink(&mut self, gone: &[RowId]) {
        for row in self.db.rows.values_mut() {
            row.cells.retain(|_, value| {
                let Some(CellValue::Rows(mut linked)) = values::cell(value) else { return true };
                linked.retain(|r| !gone.contains(r));
                match values::stored(&CellValue::Rows(linked)) {
                    Some(kept) => {
                        *value = kept;
                        true
                    }
                    None => false,
                }
            });
        }
    }

    fn layout(&self, table: TableId, requested: &RequestedLayout, kept: Option<ColumnId>) -> Result<ViewLayout, Fault> {
        let first = || kept.or_else(|| self.db.columns_of(table).first().map(|(c, _)| *c)).ok_or("the table has no column");
        let groups = |column: ColumnId| -> Result<(), Fault> {
            match self.here(table, column)?.kind {
                ColumnKind::Select { multi: false }
                | ColumnKind::SelectNumber { multi: false }
                | ColumnKind::Entity { multi: false, .. } => Ok(()),
                _ => Err("group by a column holding one choice or one person".into()),
            }
        };
        Ok(match requested {
            RequestedLayout::Table { columns } => ViewLayout::Table { columns: columns.clone() },
            RequestedLayout::Board { group_by, title, lanes, card_fields, hide_empty_lanes } => {
                groups(*group_by)?;
                ViewLayout::Board {
                    group_by: *group_by,
                    title: match title {
                        Some(title) => *title,
                        None => first()?,
                    },
                    lanes: lanes.clone(),
                    card_fields: card_fields.clone(),
                    hide_empty_lanes: *hide_empty_lanes,
                }
            }
            RequestedLayout::Timeline { range, title, group_by, bar_fields, color_by } => {
                if self.here(table, *range)?.kind != ColumnKind::DateRange {
                    return Err("a timeline is built on a date range column".into());
                }
                if let Some(group_by) = group_by {
                    groups(*group_by)?;
                }
                ViewLayout::Timeline {
                    range: *range,
                    title: match title {
                        Some(title) => *title,
                        None => first()?,
                    },
                    group_by: *group_by,
                    bar_fields: bar_fields.clone(),
                    color_by: *color_by,
                }
            }
        })
    }

    fn view_name_free(&self, table: TableId, view: ViewId, name: &str) -> Result<(), Fault> {
        if self.db.views_of(table).iter().any(|v| v.id != view && same(&v.name, name)) {
            return Err(format!("there is already a view called \"{name}\"").into());
        }
        Ok(())
    }

    fn view(&mut self, table: TableId, id: ViewId, change: &ViewChange) -> Result<ViewResult, Fault> {
        Ok(match change {
            ViewChange::Create { view: NewView { name, query, layout, display } } => {
                if self.db.views.contains_key(&id) {
                    return Err(taken(TakenId::View(id)));
                }
                let name = clean(name)?;
                self.view_name_free(table, id, &name)?;
                let position = last(self.db.views_of(table).iter().map(|v| &v.position))?;
                let now = Utc::now();
                let view = DatabaseView {
                    id,
                    database_id: self.database,
                    table_id: table,
                    name,
                    position,
                    query: query.clone(),
                    layout: self.layout(table, layout, None)?,
                    display: display.clone(),
                    created_at: now,
                    updated_at: now,
                };
                self.db.views.insert(id, view.clone());
                ViewResult::Created { view: Box::new(view) }
            }
            ViewChange::Update { name, query, layout, display } => {
                let mut view = self.db.views.get(&id).filter(|v| v.table_id == table).ok_or("there is no such view")?.clone();
                if let Some(name) = name {
                    view.name = clean(name)?;
                    self.view_name_free(table, id, &view.name)?;
                }
                if let Some(query) = query {
                    view.query = query.clone();
                }
                if let Some(layout) = layout {
                    let (title, group) = match &view.layout {
                        ViewLayout::Board { title, group_by, .. } => (Some(*title), Some(*group_by)),
                        ViewLayout::Timeline { title, .. } => (Some(*title), None),
                        ViewLayout::Table { .. } => (None, None),
                    };
                    view.layout = self.layout(table, layout, title)?;
                    if !matches!(&view.layout, ViewLayout::Board { group_by, .. } if Some(*group_by) == group) {
                        self.db.positions.retain(|(v, _), _| *v != id);
                    }
                }
                if let Some(display) = display {
                    view.display = Some(display.clone());
                }
                view.updated_at = Utc::now();
                self.db.views.insert(id, view.clone());
                ViewResult::Updated { view: Box::new(view) }
            }
            ViewChange::Delete => {
                self.db.views.get(&id).filter(|v| v.table_id == table).ok_or("there is no such view")?;
                self.db.views.remove(&id);
                self.tidy_positions();
                ViewResult::Deleted
            }
            ViewChange::MoveCard { row, lane, before, after } => {
                ViewResult::CardMoved { positions: self.move_card(table, id, *row, lane, *before, *after)? }
            }
        })
    }

    fn move_card(
        &mut self,
        table: TableId,
        view: ViewId,
        row: RowId,
        lane: &LaneKey,
        before: Option<RowId>,
        after: Option<RowId>,
    ) -> Result<Vec<CardPosition>, Fault> {
        let found = self.db.views.get(&view).filter(|v| v.table_id == table).ok_or("there is no such view")?;
        let ViewLayout::Board { group_by, .. } = found.layout else {
            return Err("only a board's cards move".into());
        };
        if !found.query.sort.is_empty() {
            return Err("a sorted board's cards cannot be moved by hand".into());
        }
        self.write(table, row, 0, &[CellWrite { column: group_by, value: lane.cell() }])?;
        let mut cards: Vec<(RowId, Option<Position>)> = self
            .db
            .rows_of(table)
            .into_iter()
            .filter(|(id, r)| *id != row && LaneKey::of_cell(r.cells.get(&group_by).and_then(values::cell).as_ref()) == *lane)
            .map(|(id, _)| (id, self.db.positions.get(&(view, id)).filter(|(l, _)| l == lane).map(|(_, p)| p.clone())))
            .collect();
        arrange_lane(&mut cards);
        let placed = place_card(&cards, row, before, after).map_err(|e| (e,))?;
        Ok(placed
            .into_iter()
            .map(|(row, position)| {
                self.db.positions.insert((view, row), (lane.clone(), position.clone()));
                CardPosition { row, lane: lane.clone(), position }
            })
            .collect())
    }
}

/// Drops a removed column's conditions from a filter.
fn forget(group: &mut FilterGroup, column: ColumnId) {
    group.conditions.retain_mut(|node| match node {
        FilterNode::Condition(c) => c.column != column,
        FilterNode::Group(g) => {
            forget(g, column);
            !g.conditions.is_empty()
        }
    });
}
