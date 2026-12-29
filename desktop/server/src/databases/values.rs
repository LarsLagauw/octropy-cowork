//! What a cell holds: how it is kept, whether it fits its column, how it reads as text, what it
//! becomes when the column changes type, and what a formula computes.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use database_sql_engine::catalog as engine;
use database_sql_engine::fold::Cell;
use databases_types::cast::{CastKind, number_label};
use databases_types::{
    CellValue, ColumnId, ColumnKind, DatabaseId, DateRange, EntityKind, EntityRef, OptionRef, RowId, TableId,
};
use serde_json::{Value, json};

use super::{Column, Db, key, parse};
use crate::data::Data;

const ROW: &str = "DATABASE_ROW";

/// The value as it is kept, `{type, value}`; `None` for an empty cell.
pub fn stored(value: &CellValue) -> Option<Value> {
    let kept = match value {
        CellValue::Clear => return None,
        CellValue::Text(s) if s.is_empty() => return None,
        CellValue::Text(s) => json!({ "type": "String", "value": s }),
        CellValue::Number(n) => json!({ "type": "Number", "value": n }),
        CellValue::Boolean(b) => json!({ "type": "Boolean", "value": b }),
        CellValue::Date(d) => json!({ "type": "Date", "value": d, "has_time": d.time() != NaiveTime::MIN }),
        CellValue::DateRange(r) => json!({ "type": "DateRange", "value": r }),
        CellValue::Link(urls) if urls.is_empty() => return None,
        CellValue::Link(urls) => json!({ "type": "Link", "value": urls }),
        CellValue::Options(options) if options.is_empty() => return None,
        CellValue::Options(options) => {
            let ids: Vec<String> = options
                .iter()
                .filter_map(|o| match o {
                    OptionRef::Id(id) => Some(key(id)),
                    OptionRef::Label(_) => None,
                })
                .collect();
            json!({ "type": "SelectOption", "value": ids })
        }
        CellValue::Entities(all) if all.is_empty() => return None,
        CellValue::Entities(all) => {
            let all: Vec<Value> = all
                .iter()
                .map(|e| json!({ "entity_type": e.entity_type, "entity_id": e.entity_id }))
                .collect();
            json!({ "type": "EntityReference", "value": all })
        }
        CellValue::Rows(rows) if rows.is_empty() => return None,
        CellValue::Rows(rows) => {
            let all: Vec<Value> =
                rows.iter().map(|r| json!({ "entity_type": ROW, "entity_id": r })).collect();
            json!({ "type": "EntityReference", "value": all })
        }
    };
    Some(kept)
}

/// A kept value as the type the database's ops speak.
pub fn cell(kept: &Value) -> Option<CellValue> {
    let value = &kept["value"];
    let list = || value.as_array().cloned().unwrap_or_default();
    Some(match kept["type"].as_str()? {
        "String" => CellValue::Text(value.as_str()?.to_owned()),
        "Number" => CellValue::Number(value.as_f64()?),
        "Boolean" => CellValue::Boolean(value.as_bool()?),
        "Date" => CellValue::Date(serde_json::from_value(value.clone()).ok()?),
        "DateRange" => CellValue::DateRange(serde_json::from_value(value.clone()).ok()?),
        "Link" => CellValue::Link(list().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()),
        "SelectOption" => CellValue::Options(
            list().iter().filter_map(|v| parse(v.as_str()?).map(OptionRef::Id)).collect(),
        ),
        "EntityReference" => {
            let all = list();
            if all.iter().all(|r| r["entity_type"] == ROW) {
                CellValue::Rows(all.iter().filter_map(|r| parse(r["entity_id"].as_str()?)).collect())
            } else {
                CellValue::Entities(
                    all.iter()
                        .filter_map(|r| {
                            Some(EntityRef {
                                entity_type: serde_json::from_value(r["entity_type"].clone()).ok()?,
                                entity_id: r["entity_id"].as_str()?.to_owned(),
                            })
                        })
                        .collect(),
                )
            }
        }
        _ => return None,
    })
}

/// The id of the option a label names, whatever its case.
pub fn option_named(db: &Db, column: ColumnId, label: &str) -> Option<databases_types::OptionId> {
    let wanted = label.trim().to_lowercase();
    db.choices(column).into_iter().find(|(_, o)| option_label(&o.value).to_lowercase() == wanted).map(|(id, _)| id)
}

pub fn option_label(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| number_label(value.as_f64().unwrap_or_default()))
}

/// Checks a written value against its column and returns what to keep.
pub fn fit(db: &Db, id: ColumnId, column: &Column, value: &CellValue) -> Result<Option<Value>, String> {
    if column.formula.is_some() {
        return Err(format!("\"{}\" is computed and cannot be written", column.name));
    }
    let wrong = || format!("that value does not fit \"{}\" ({})", column.name, column.kind);
    let one = |multi: bool, count: usize| {
        if !multi && count > 1 { Err(format!("\"{}\" holds one value", column.name)) } else { Ok(()) }
    };
    Ok(match (column.kind, value) {
        (_, CellValue::Clear) => None,
        (ColumnKind::Text, CellValue::Text(_))
        | (ColumnKind::Boolean, CellValue::Boolean(_))
        | (ColumnKind::Date, CellValue::Date(_)) => stored(value),
        (ColumnKind::Number | ColumnKind::Percentage, CellValue::Number(n)) if n.is_finite() => stored(value),
        (ColumnKind::DateRange, CellValue::DateRange(r)) if r.is_ordered() => stored(value),
        (ColumnKind::Link, CellValue::Link(urls)) => {
            if urls.iter().any(|u| !is_url(u)) {
                return Err("a link starts with http:// or https://".into());
            }
            stored(value)
        }
        (ColumnKind::Select { .. } | ColumnKind::SelectNumber { .. } | ColumnKind::Tag, CellValue::Options(refs)) => {
            let multi = matches!(
                column.kind,
                ColumnKind::Tag | ColumnKind::Select { multi: true } | ColumnKind::SelectNumber { multi: true }
            );
            let mut ids = Vec::new();
            for r in refs {
                let found = match r {
                    OptionRef::Id(o) => db.options.contains_key(&(id, *o)).then_some(*o),
                    OptionRef::Label(label) => option_named(db, id, label),
                };
                let Some(found) = found else {
                    return Err(format!("\"{}\" has no such option", column.name));
                };
                if !ids.contains(&OptionRef::Id(found)) {
                    ids.push(OptionRef::Id(found));
                }
            }
            one(multi, ids.len())?;
            stored(&CellValue::Options(ids))
        }
        (ColumnKind::Entity { target, multi }, CellValue::Entities(all)) => {
            if all.iter().any(|e| e.entity_type != target) {
                return Err(wrong());
            }
            one(multi, all.len())?;
            stored(value)
        }
        (ColumnKind::Relation { table, .. }, CellValue::Rows(rows)) => {
            if db.tables.contains_key(&table) && rows.iter().any(|r| db.rows.get(r).is_none_or(|r| r.table != table)) {
                return Err("that row is not in the related table".into());
            }
            stored(value)
        }
        // An emptied list of any kind empties the cell.
        (_, CellValue::Options(v)) if v.is_empty() => None,
        (_, CellValue::Entities(v)) if v.is_empty() => None,
        (_, CellValue::Rows(v)) if v.is_empty() => None,
        _ => return Err(wrong()),
    })
}

/// A cell as a person reads it.
pub fn text(db: &Db, column: ColumnId, kept: &Value, data: &Data) -> String {
    match cell(kept) {
        None | Some(CellValue::Clear) => String::new(),
        Some(CellValue::Text(s)) => s,
        Some(CellValue::Number(n)) => number_label(n),
        Some(CellValue::Boolean(b)) => b.to_string(),
        Some(CellValue::Date(d)) => date_text(d),
        Some(CellValue::DateRange(r)) => format!("{}/{}", date_text(r.start), date_text(r.end)),
        Some(CellValue::Link(urls)) => urls.join(" "),
        Some(CellValue::Options(refs)) => refs
            .iter()
            .filter_map(|r| match r {
                OptionRef::Id(o) => db.options.get(&(column, *o)).map(|o| option_label(&o.value)),
                OptionRef::Label(l) => Some(l.clone()),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Some(CellValue::Entities(all)) => all
            .iter()
            .map(|e| match e.entity_type {
                EntityKind::User => data.name_of(&e.entity_id),
                _ => data.item(&e.entity_id).map(|i| i.name().to_owned()).unwrap_or_else(|| e.entity_id.clone()),
            })
            .collect::<Vec<_>>()
            .join(", "),
        Some(CellValue::Rows(rows)) => rows.iter().map(|r| row_name(db, *r)).collect::<Vec<_>>().join(", "),
    }
}

/// A related row by its first column, when that is plain.
fn row_name(db: &Db, id: RowId) -> String {
    db.rows
        .get(&id)
        .and_then(|row| {
            let (title, _) = *db.columns_of(row.table).first()?;
            Some(match cell(row.cells.get(&title)?)? {
                CellValue::Text(s) => s,
                CellValue::Number(n) => number_label(n),
                _ => return None,
            })
        })
        .unwrap_or_else(|| key(&id))
}

fn date_text(d: DateTime<Utc>) -> String {
    if d.time() == NaiveTime::MIN {
        d.format("%Y-%m-%d").to_string()
    } else {
        d.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    }
}

pub fn is_url(text: &str) -> bool {
    (text.starts_with("http://") || text.starts_with("https://")) && !text.contains(char::is_whitespace)
}

pub fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(text) {
        return Some(d.to_utc());
    }
    if let Some(d) = ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
    {
        return Some(d.and_utc());
    }
    ["%Y-%m-%d", "%Y/%m/%d", "%d-%m-%Y", "%d.%m.%Y", "%m/%d/%Y", "%B %d, %Y", "%b %d, %Y", "%d %B %Y", "%d %b %Y"]
        .iter()
        .find_map(|f| NaiveDate::parse_from_str(text, f).ok())
        .map(|d| d.and_time(NaiveTime::MIN).and_utc())
}

fn parse_number(text: &str) -> Option<f64> {
    let clean: String = text.chars().filter(|c| !matches!(c, ',' | ' ' | '$' | '€' | '£' | '%')).collect();
    let n: f64 = clean.parse().ok().filter(|n: &f64| n.is_finite())?;
    Some(if text.trim_end().ends_with('%') { n / 100.0 } else { n })
}

/// What text means in a column of a type. Choices come back as labels, for the caller to find
/// or add; `None` when the text does not fit.
pub enum Read {
    Value(CellValue),
    Labels(Vec<String>),
}

pub fn read_text(text: &str, kind: ColumnKind) -> Option<Read> {
    let text = text.trim();
    if text.is_empty() {
        return Some(Read::Value(CellValue::Clear));
    }
    let list = || text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    Some(Read::Value(match kind {
        ColumnKind::Text => CellValue::Text(text.to_owned()),
        ColumnKind::Number | ColumnKind::Percentage => CellValue::Number(parse_number(text)?),
        ColumnKind::Boolean => CellValue::Boolean(match text.to_lowercase().as_str() {
            "true" | "yes" | "y" | "1" | "checked" | "x" => true,
            "false" | "no" | "n" | "0" | "unchecked" => false,
            _ => return None,
        }),
        ColumnKind::Date => CellValue::Date(parse_date(text)?),
        ColumnKind::DateRange => CellValue::DateRange(
            DateRange::parse_interval(text, parse_date)
                .or_else(|| parse_date(text).map(|d| DateRange { start: d, end: d }))?,
        ),
        ColumnKind::Link => {
            let urls: Vec<String> = text.split([' ', ',']).filter(|s| !s.is_empty()).map(str::to_owned).collect();
            if !urls.iter().all(|u| is_url(u)) {
                return None;
            }
            CellValue::Link(urls)
        }
        ColumnKind::Select { multi: false } => return Some(Read::Labels(vec![text.to_owned()])),
        ColumnKind::Select { multi: true } | ColumnKind::Tag => return Some(Read::Labels(list())),
        ColumnKind::SelectNumber { multi } => {
            let all = if multi { list() } else { vec![text.to_owned()] };
            let numbers: Option<Vec<String>> = all.iter().map(|s| parse_number(s).map(number_label)).collect();
            return Some(Read::Labels(numbers?));
        }
        ColumnKind::Entity { .. } | ColumnKind::Relation { .. } => return None,
    }))
}

/// A column as the query engine knows it, for its formulas.
fn engine_column(db: &Db, id: ColumnId, column: &Column) -> Option<engine::Column> {
    let options = db
        .choices(id)
        .into_iter()
        .map(|(o, choice)| engine::SelectOption { id: o, label: option_label(&choice.value) })
        .collect();
    Some(engine::Column {
        id: uuid::Uuid::parse_str(&key(&id)).ok()?,
        placement: id,
        name: column.name.clone(),
        kind: engine::ColumnKind::of(CastKind::from(column.kind), options),
        formula: column.formula.clone(),
        read_only: false,
    })
}

/// A table as the query engine knows it.
pub fn shape(db: &Db, table: TableId) -> engine::Table {
    engine::Table {
        id: table,
        // Formulas name columns only, never the database.
        database_id: DatabaseId::from_uuid(uuid::Uuid::nil()),
        database: String::new(),
        name: db.tables.get(&table).map(|t| t.name.clone()).unwrap_or_default(),
        columns: db.columns_of(table).into_iter().filter_map(|(id, c)| engine_column(db, id, c)).collect(),
        source: engine::TableSource::Database,
    }
}

/// The computed cells of every row of a table, under their columns.
pub fn computed(db: &Db, table: TableId) -> HashMap<RowId, Vec<(ColumnId, Value)>> {
    let columns = db.columns_of(table);
    let mut out = HashMap::new();
    if columns.iter().all(|(_, c)| c.formula.is_none()) {
        return out;
    }
    let shape = shape(db, table);
    for (row_id, row) in db.rows_of(table) {
        let cells: HashMap<uuid::Uuid, Cell> = columns
            .iter()
            .filter_map(|(id, _)| {
                let value = match cell(row.cells.get(id)?)? {
                    CellValue::Number(n) => Cell::Number(n),
                    CellValue::Date(d) => Cell::Date(d),
                    _ => return None,
                };
                Some((uuid::Uuid::parse_str(&key(id)).ok()?, value))
            })
            .collect();
        let values = columns
            .iter()
            .filter_map(|(id, c)| {
                let value = database_sql_engine::formula::evaluate(&shape, c.formula.as_ref()?, &cells, |d| d)?;
                let value = match value {
                    Cell::Number(n) => CellValue::Number(n),
                    Cell::Date(d) => CellValue::Date(d),
                    _ => return None,
                };
                Some((*id, stored(&value)?))
            })
            .collect();
        out.insert(row_id, values);
    }
    out
}
