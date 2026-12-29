use cowork_core::{Ctx, MemoryHub, Origin, Store};
use serde_json::{Value, json};

use super::agents::call;
use super::{Db, load, save};
use crate::Shared;

fn server(name: &str) -> Shared {
    let dir = std::env::temp_dir().join(format!("cowork-db-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir).unwrap();
    crate::server(Ctx { store, link: MemoryHub::default().node("aaaa", "Alex"), data_dir: dir })
}

fn tool(server: &Shared, name: &str, args: Value) -> Value {
    call(server, name, &args).unwrap().unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn rows_go_in_change_filter_and_survive_type_changes() {
    let server = server("rows");
    let made = tool(&server, "create_database", json!({
        "name": "Stock",
        "columns": [
            { "name": "Item" }, { "name": "Count", "type": "number" },
            { "name": "Kind", "type": "select", "options": ["tool", "food"] }, { "name": "Due", "type": "date" },
        ],
        "rows": [
            { "Item": "Saw", "Count": 2, "Kind": "tool" },
            { "Item": "Bread", "Count": 5, "Kind": "food", "Due": "2027-01-05" },
            { "Item": "Nail", "Count": 200, "Kind": "Metal" },
        ],
    }));
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["rows"][0]["values"]["Item"], "Saw");
    assert_eq!(made["rows"][2]["values"]["Kind"], "Metal", "a new choice is added");
    assert_eq!(made["rows"][1]["values"]["Due"], "2027-01-05");

    // The view the page asks for: more than two, biggest first.
    let detail = super::api::detail(&server.data, &id).unwrap();
    let columns = &detail["tables"][0]["columns"];
    let count = columns[1]["column"]["id"].clone();
    let table = detail["tables"][0]["table"]["id"].clone();
    let page = super::view_rows(&server.data, &id, &json!({
        "tableId": table,
        "query": {
            "filter": { "conjunction": "AND", "conditions": [
                { "condition": { "column": count, "test": { "number": { "operator": "GREATER_THAN", "value": 2 } } } },
            ] },
            "sort": [{ "column": count, "direction": "DESCENDING" }],
        },
    }))
    .unwrap();
    let names: Vec<&str> = page["items"].as_array().unwrap().iter().map(|r| r["displayName"].as_str().unwrap()).collect();
    assert_eq!(names, ["Nail", "Bread"]);

    // Changing the count to text and back keeps every value.
    let column = super::key(&super::parse::<databases_types::ColumnId>(count.as_str().unwrap()).unwrap());
    for kind in ["text", "number"] {
        let (status, answer) = super::run(
            &server,
            &id,
            &[serde_json::from_value(json!({
                "kind": "column", "table": table, "column": column,
                "change": { "kind": "change_type", "to": { "type": kind } },
            }))
            .unwrap()],
            &Value::Null,
        )
        .unwrap();
        assert_eq!(status, 200, "{answer}");
    }
    assert_eq!(tool(&server, "read_database", json!({ "item": "Stock" }))["rows"][2]["values"]["Count"], 200.0);

    // A word cannot become a number: nothing changes.
    let refused = call(&server, "add_rows", &json!({ "item": "Stock", "rows": [{ "Count": "many" }] })).unwrap();
    assert!(refused.is_err());
    assert_eq!(tool(&server, "read_database", json!({ "item": "Stock" }))["tables"][0]["rows"], 3);

    let row = made["rows"][0]["id"].clone();
    tool(&server, "update_rows", json!({ "item": "Stock", "rows": [{ "id": row, "values": { "Count": 3, "Kind": null } }] }));
    tool(&server, "delete_rows", json!({ "item": "Stock", "ids": [row] }));
    let after = tool(&server, "read_database", json!({ "item": "Stock" }));
    assert_eq!(after["tables"][0]["rows"], 2);
    tool(&server, "change_columns", json!({
        "item": "Stock", "add": [{ "name": "Note" }], "rename": [{ "from": "Count", "to": "Amount" }], "remove": ["Due"],
    }));
    let after = tool(&server, "read_database", json!({ "item": "Stock" }));
    let names: Vec<&str> =
        after["tables"][0]["columns"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Item", "Amount", "Kind", "Note"]);

    // A copy has ids of its own and the same words.
    let copy = super::duplicate(&server.data, &id, "Copy", "personal").unwrap();
    let copied = load(&server.data, &copy.id).unwrap();
    let original = load(&server.data, &id).unwrap();
    assert_eq!(copied.rows.len(), original.rows.len());
    assert!(copied.rows.keys().all(|r| !original.rows.contains_key(r)));
    assert!(copied.columns.keys().all(|c| !original.columns.contains_key(c)));
    let words = |v: &Value| -> Vec<Value> { v["rows"].as_array().unwrap().iter().map(|r| r["values"].clone()).collect() };
    assert_eq!(words(&tool(&server, "read_database", json!({ "item": "Copy" }))), words(&after));
}

#[test]
fn edits_to_different_cells_on_two_computers_both_stay() {
    let a = server("merge-a");
    let made = tool(&a, "create_database", json!({
        "name": "Shared", "columns": [{ "name": "Name" }, { "name": "Left" }, { "name": "Right" }],
        "rows": [{ "Name": "one" }],
    }));
    let id = made["id"].as_str().unwrap().to_owned();
    let row = made["rows"][0]["id"].clone();
    let other = server("merge-b");
    other.data.store.create(&id, "personal", "database").unwrap();
    other.data.store.import(&id, &a.data.store.snapshot(&id).unwrap(), Origin::Peer("aaaa".into())).unwrap();

    let edit = |server: &Shared, column: &str| {
        tool(server, "update_rows", json!({ "item": id, "rows": [{ "id": row, "values": { column: column } }] }))
    };
    edit(&a, "Left");
    edit(&other, "Right");
    let theirs = other.data.store.snapshot(&id).unwrap();
    a.data.store.import(&id, &theirs, Origin::Peer("bbbb".into())).unwrap();
    let merged = tool(&a, "read_database", json!({ "item": id }));
    assert_eq!(merged["rows"][0]["values"]["Left"], "Left");
    assert_eq!(merged["rows"][0]["values"]["Right"], "Right");

    // A row removed on one computer stays gone though the other wrote in it.
    let before = load(&a.data, &id).unwrap();
    save(&a.data, &id, &before, &Db { rows: Default::default(), ..before.clone() }).unwrap();
    edit(&other, "Left");
    a.data.store.import(&id, &other.data.store.snapshot(&id).unwrap(), Origin::Peer("bbbb".into())).unwrap();
    assert!(load(&a.data, &id).unwrap().rows.is_empty());
}

#[test]
fn a_trashed_database_leaves_the_lists() {
    let server = server("trash");
    let made = tool(&server, "create_database", json!({ "name": "Gone" }));
    let id = made["id"].as_str().unwrap();
    let listed = |filters: Value| {
        crate::soup::View::new(&server.data).select(&filters, "NAME", "", true).iter().any(|(i, _)| i.id == id)
    };
    let every = json!({ "databaseFilter": { "literal": { "include": true } } });
    assert!(listed(every.clone()));
    assert!(!listed(json!({})), "databases are opt-in");
    crate::items::trash(&server.data, id, true).unwrap();
    assert!(!listed(every));
    assert!(listed(json!({ "databaseFilter": { "literal": { "trashed": true } } })));
}
