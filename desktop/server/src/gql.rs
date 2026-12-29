//! A small GraphQL executor over JSON. The page speaks upstream's GraphQL; the resolvers here
//! answer with plain JSON objects and the upstream schema says what the rest looks like: a field
//! nobody filled in comes out as the empty value of its type, so a partial answer is still valid.

use std::collections::HashMap;

use anyhow::{Result, anyhow};
use graphql_parser::query::{
    Definition, Document, FragmentDefinition, OperationDefinition, Selection, SelectionSet,
    TypeCondition, Value as Literal,
};
use graphql_parser::schema::{self, Type, TypeDefinition};
use serde_json::{Map, Value, json};

const SDL: &str = include_str!("../../../static_assets/schema.graphql");

enum Kind {
    Object { interfaces: Vec<String> },
    Interface,
    Union(Vec<String>),
    Enum(String),
    Scalar,
}

struct Def {
    kind: Kind,
    fields: HashMap<String, Type<'static, String>>,
}

pub struct Schema {
    types: HashMap<String, Def>,
    query: String,
    mutation: String,
    subscription: String,
}

impl Schema {
    pub fn load() -> Result<Self> {
        let document = schema::parse_schema::<String>(SDL)
            .map_err(|e| anyhow!("schema: {e}"))?
            .into_static();
        let mut types = HashMap::new();
        let mut roots = (String::new(), String::new(), String::new());
        for definition in document.definitions {
            match definition {
                schema::Definition::SchemaDefinition(s) => {
                    roots = (
                        s.query.unwrap_or_default(),
                        s.mutation.unwrap_or_default(),
                        s.subscription.unwrap_or_default(),
                    );
                }
                schema::Definition::TypeDefinition(t) => {
                    let (name, kind, fields) = match t {
                        TypeDefinition::Object(o) => (
                            o.name,
                            Kind::Object { interfaces: o.implements_interfaces },
                            o.fields.into_iter().map(|f| (f.name, f.field_type)).collect(),
                        ),
                        TypeDefinition::Interface(i) => (
                            i.name,
                            Kind::Interface,
                            i.fields.into_iter().map(|f| (f.name, f.field_type)).collect(),
                        ),
                        TypeDefinition::Union(u) => (u.name, Kind::Union(u.types), HashMap::new()),
                        TypeDefinition::Enum(e) => {
                            let first = e.values.first().map(|v| v.name.clone()).unwrap_or_default();
                            (e.name, Kind::Enum(first), HashMap::new())
                        }
                        TypeDefinition::Scalar(s) => (s.name, Kind::Scalar, HashMap::new()),
                        TypeDefinition::InputObject(_) => continue,
                    };
                    types.insert(name, Def { kind, fields });
                }
                _ => {}
            }
        }
        Ok(Self { types, query: roots.0, mutation: roots.1, subscription: roots.2 })
    }

    fn implements(&self, concrete: &str, condition: &str) -> bool {
        concrete == condition
            || match self.types.get(concrete).map(|d| &d.kind) {
                Some(Kind::Object { interfaces }) if interfaces.iter().any(|i| i == condition) => true,
                _ => matches!(
                    self.types.get(condition).map(|d| &d.kind),
                    Some(Kind::Union(members)) if members.iter().any(|m| m == concrete)
                ),
            }
    }
}

/// Answers the fields that take arguments or are computed. `None` means "look the field up in the
/// parent object".
pub trait Resolve {
    fn field(&self, parent: &str, object: &Value, name: &str, args: &Value) -> Option<Result<Value>>;
}

pub struct Request<'a> {
    pub query: &'a str,
    pub operation: Option<&'a str>,
    pub variables: &'a Value,
}

struct Run<'a, R> {
    schema: &'a Schema,
    fragments: HashMap<&'a str, &'a FragmentDefinition<'a, String>>,
    variables: Map<String, Value>,
    resolve: &'a R,
}

/// Runs one operation and returns the GraphQL response body.
pub fn execute<R: Resolve>(schema: &Schema, request: Request<'_>, resolve: &R) -> Value {
    match run(schema, request, resolve) {
        Ok(data) => json!({ "data": data }),
        Err(e) => json!({ "data": null, "errors": [{ "message": e.to_string() }] }),
    }
}

/// Which kind of operation a document holds: `query`, `mutation` or `subscription`.
pub fn operation_name(query: &str, wanted: Option<&str>) -> Option<(String, &'static str)> {
    let document = graphql_parser::query::parse_query::<String>(query).ok()?;
    document.definitions.iter().find_map(|d| {
        let Definition::Operation(op) = d else { return None };
        let (name, kind) = match op {
            OperationDefinition::Query(q) => (q.name.clone(), "query"),
            OperationDefinition::Mutation(m) => (m.name.clone(), "mutation"),
            OperationDefinition::Subscription(s) => (s.name.clone(), "subscription"),
            OperationDefinition::SelectionSet(_) => (None, "query"),
        };
        let name = name.unwrap_or_default();
        (wanted.is_none_or(|w| w == name)).then_some((name, kind))
    })
}

fn run<R: Resolve>(schema: &Schema, request: Request<'_>, resolve: &R) -> Result<Value> {
    let document: Document<String> = graphql_parser::query::parse_query(request.query)?;
    let mut fragments = HashMap::new();
    let mut operation = None;
    for definition in &document.definitions {
        match definition {
            Definition::Fragment(f) => {
                fragments.insert(f.name.as_str(), f);
            }
            Definition::Operation(op) => {
                let (name, root, variables, set) = match op {
                    OperationDefinition::Query(q) => {
                        (q.name.as_deref(), &schema.query, &q.variable_definitions, &q.selection_set)
                    }
                    OperationDefinition::Mutation(m) => (
                        m.name.as_deref(),
                        &schema.mutation,
                        &m.variable_definitions,
                        &m.selection_set,
                    ),
                    OperationDefinition::Subscription(s) => (
                        s.name.as_deref(),
                        &schema.subscription,
                        &s.variable_definitions,
                        &s.selection_set,
                    ),
                    OperationDefinition::SelectionSet(s) => {
                        operation = Some((&schema.query, None, s));
                        continue;
                    }
                };
                if request.operation.is_none_or(|w| name == Some(w)) {
                    operation = Some((root, Some(variables), set));
                }
            }
        }
    }
    let (root, definitions, set) = operation.ok_or_else(|| anyhow!("no such operation"))?;
    let mut variables = request.variables.as_object().cloned().unwrap_or_default();
    for definition in definitions.into_iter().flatten() {
        if let Some(default) = &definition.default_value {
            variables.entry(definition.name.clone()).or_insert_with(|| literal(default, &Map::new()));
        }
    }
    let run = Run { schema, fragments, variables, resolve };
    let mut out = Map::new();
    run.object(root, &json!({}), set, &mut out)?;
    Ok(Value::Object(out))
}

fn literal(value: &Literal<'_, String>, variables: &Map<String, Value>) -> Value {
    match value {
        Literal::Variable(name) => variables.get(name).cloned().unwrap_or(Value::Null),
        Literal::Int(n) => json!(n.as_i64()),
        Literal::Float(f) => json!(f),
        Literal::String(s) => json!(s),
        Literal::Boolean(b) => json!(b),
        Literal::Null => Value::Null,
        Literal::Enum(e) => json!(e),
        Literal::List(l) => Value::Array(l.iter().map(|v| literal(v, variables)).collect()),
        Literal::Object(o) => Value::Object(
            o.iter().map(|(k, v)| (k.clone(), literal(v, variables))).collect(),
        ),
    }
}

impl<'a, R: Resolve> Run<'a, R> {
    fn object(
        &self,
        type_name: &str,
        value: &Value,
        set: &'a SelectionSet<'a, String>,
        out: &mut Map<String, Value>,
    ) -> Result<()> {
        for selection in &set.items {
            match selection {
                Selection::Field(field) => {
                    let key = field.alias.clone().unwrap_or_else(|| field.name.clone());
                    if field.name == "__typename" {
                        out.insert(key, json!(type_name));
                        continue;
                    }
                    let Some(field_type) =
                        self.schema.types.get(type_name).and_then(|d| d.fields.get(&field.name))
                    else {
                        continue;
                    };
                    let args = Value::Object(
                        field
                            .arguments
                            .iter()
                            .map(|(k, v)| (k.clone(), literal(v, &self.variables)))
                            .collect(),
                    );
                    let child = match self.resolve.field(type_name, value, &field.name, &args) {
                        Some(result) => result?,
                        None => value.get(&field.name).cloned().unwrap_or(Value::Null),
                    };
                    let answer = self.value(field_type, &child, &field.selection_set)?;
                    merge(out, key, answer);
                }
                Selection::InlineFragment(fragment) => {
                    let applies = match &fragment.type_condition {
                        None => true,
                        Some(TypeCondition::On(on)) => self.schema.implements(type_name, on),
                    };
                    if applies {
                        self.object(type_name, value, &fragment.selection_set, out)?;
                    }
                }
                Selection::FragmentSpread(spread) => {
                    let Some(fragment) = self.fragments.get(spread.fragment_name.as_str()) else {
                        return Err(anyhow!("unknown fragment {}", spread.fragment_name));
                    };
                    let TypeCondition::On(on) = &fragment.type_condition;
                    if self.schema.implements(type_name, on) {
                        self.object(type_name, value, &fragment.selection_set, out)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn value(
        &self,
        wanted: &Type<'static, String>,
        value: &Value,
        set: &'a SelectionSet<'a, String>,
    ) -> Result<Value> {
        Ok(match wanted {
            Type::NonNullType(inner) => {
                if value.is_null() {
                    self.empty(inner, set)?
                } else {
                    self.value(inner, value, set)?
                }
            }
            _ if value.is_null() => Value::Null,
            Type::ListType(inner) => match value {
                Value::Array(items) => Value::Array(
                    items.iter().map(|i| self.value(inner, i, set)).collect::<Result<_>>()?,
                ),
                _ => Value::Null,
            },
            Type::NamedType(name) => {
                if set.items.is_empty() {
                    value.clone()
                } else {
                    let concrete = value["__typename"].as_str().unwrap_or(name);
                    match self.schema.types.get(concrete).map(|d| &d.kind) {
                        Some(Kind::Object { .. }) => {
                            let mut out = Map::new();
                            self.object(concrete, value, set, &mut out)?;
                            Value::Object(out)
                        }
                        _ => Value::Null,
                    }
                }
            }
        })
    }

    /// The empty value of a type that may not be null.
    fn empty(&self, wanted: &Type<'static, String>, set: &'a SelectionSet<'a, String>) -> Result<Value> {
        Ok(match wanted {
            Type::NonNullType(inner) => self.empty(inner, set)?,
            Type::ListType(_) => json!([]),
            Type::NamedType(name) => match name.as_str() {
                "Int" | "Float" => json!(0),
                "Boolean" => json!(false),
                "String" | "ID" => json!(""),
                _ => match self.schema.types.get(name).map(|d| &d.kind) {
                    Some(Kind::Enum(first)) => json!(first),
                    Some(Kind::Object { .. }) => self.value(wanted, &json!({}), set)?,
                    Some(Kind::Scalar) => json!(""),
                    _ => Value::Null,
                },
            },
        })
    }
}

/// Two selections of one key add up (the same field asked for in two fragments).
fn merge(out: &mut Map<String, Value>, key: String, new: Value) {
    match (out.get_mut(&key), new) {
        (Some(Value::Object(old)), Value::Object(new)) => {
            for (k, v) in new {
                merge(old, k, v);
            }
        }
        (Some(Value::Array(old)), Value::Array(new)) if old.len() == new.len() => {
            for (old, new) in old.iter_mut().zip(new) {
                if let (Value::Object(old), Value::Object(new)) = (old, new) {
                    for (k, v) in new {
                        merge(old, k, v);
                    }
                }
            }
        }
        (_, new) => {
            out.insert(key, new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl Resolve for Fake {
        fn field(&self, _: &str, _: &Value, name: &str, args: &Value) -> Option<Result<Value>> {
            (name == "soup").then(|| {
                assert_eq!(args["input"]["initial"]["limit"], 3);
                Ok(json!({ "items": [{ "__typename": "GraphqlSoupProject", "id": "p", "name": "Folder" }] }))
            })
        }
    }

    #[test]
    fn fills_in_what_the_schema_demands() {
        let schema = Schema::load().unwrap();
        let answer = execute(
            &schema,
            Request {
                query: "query Q($input: SoupInput!) { user { id soup(input: $input) { items { __typename id \
                        ... on GraphqlSoupProject { name ownerId properties { id } } } stamps { entityId } nextCursor } } }",
                operation: Some("Q"),
                variables: &json!({ "input": { "initial": { "limit": 3 } } }),
            },
            &Fake,
        );
        assert_eq!(answer["data"]["user"]["id"], "");
        let item = &answer["data"]["user"]["soup"]["items"][0];
        assert_eq!(item["__typename"], "GraphqlSoupProject");
        assert_eq!(item["name"], "Folder");
        assert_eq!(item["ownerId"], "");
        assert_eq!(item["properties"], json!([]));
        assert_eq!(answer["data"]["user"]["soup"]["stamps"], json!([]));
        assert_eq!(answer["data"]["user"]["soup"]["nextCursor"], Value::Null);
    }
}
