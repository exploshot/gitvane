use std::collections::{BTreeMap, BTreeSet};

use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{Integer, Text};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, GenericArgument, Ident, Item, ItemMacro, PathArguments, Token, Type, braced,
    parenthesized,
};

use crate::sql_support::{open_in, scratch, user_table_names};

const SCHEMA_SOURCE: &str = include_str!("../src/sql/schema.rs");
const SCHEMA_PATH: &str = "crates/store/src/sql/schema.rs";
const TABLE_MACRO: &str = "table";
const JOINABLE_MACRO: &str = "joinable";
const SAME_QUERY_MACRO: &str = "allow_tables_to_appear_in_same_query";
const NULLABLE_WRAPPER: &str = "Nullable";

const COLUMN_INFO_QUERY: &str = "select name as column_name, \"type\" as declared_type, \
     \"notnull\" as not_null, pk as key_position from pragma_table_info(?) order by cid";
const FOREIGN_KEY_QUERY: &str = "select \"id\" as key_id, \"table\" as parent_table, \
     \"from\" as child_column from pragma_foreign_key_list(?)";
const TABLE_LIST_QUERY: &str = "select wr as without_rowid from pragma_table_list(?)";
const IMPLICIT_ROWID_TABLES: [&str; 1] = ["conflict_agent_drafts"];
const ROWID_COLUMN: &str = "rowid";

const INTEGER_STORAGE: &str = "INTEGER";
const TEXT_STORAGE: &str = "TEXT";
const REAL_STORAGE: &str = "REAL";
const BLOB_STORAGE: &str = "BLOB";
const ANY_STORAGE: &str = "ANY";

const STRICT_STORAGE_CLASSES: [(&str, &str); 6] = [
    ("INT", INTEGER_STORAGE),
    ("INTEGER", INTEGER_STORAGE),
    ("TEXT", TEXT_STORAGE),
    ("REAL", REAL_STORAGE),
    ("BLOB", BLOB_STORAGE),
    ("ANY", ANY_STORAGE),
];

const SQL_TYPE_STORAGE: [(&str, &str); 8] = [
    ("Text", TEXT_STORAGE),
    ("Binary", BLOB_STORAGE),
    ("Bool", INTEGER_STORAGE),
    ("SmallInt", INTEGER_STORAGE),
    ("Integer", INTEGER_STORAGE),
    ("BigInt", INTEGER_STORAGE),
    ("Float", REAL_STORAGE),
    ("Double", REAL_STORAGE),
];

const NOT_NULL_FLAG: i32 = 1;
const NO_KEY_POSITION: i32 = 0;
const SINGLE_COLUMN_FOREIGN_KEY: usize = 1;
const NON_JOINABLE_FOREIGN_KEYS: [NonJoinableForeignKey; 5] = [
    NonJoinableForeignKey::SecondGrantPrincipal,
    NonJoinableForeignKey::ParentMessageSelfReference,
    NonJoinableForeignKey::MessageIdIsNotPrimaryKey,
    NonJoinableForeignKey::ProgrammeDependencyFrom,
    NonJoinableForeignKey::ProgrammeDependencyTo,
];

#[derive(Clone, Copy)]
enum NonJoinableForeignKey {
    SecondGrantPrincipal,
    ParentMessageSelfReference,
    MessageIdIsNotPrimaryKey,
    ProgrammeDependencyFrom,
    ProgrammeDependencyTo,
}

impl NonJoinableForeignKey {
    fn shape(self) -> JoinShape {
        let (child_table, parent_table, child_column) = match self {
            Self::SecondGrantPrincipal => ("bus_grants", "bus_principals", "recipient_id"),
            Self::ParentMessageSelfReference => {
                ("bus_messages", "bus_messages", "parent_message_id")
            }
            Self::MessageIdIsNotPrimaryKey => ("bus_deliveries", "bus_messages", "message_id"),
            Self::ProgrammeDependencyFrom => ("programme_dependency", "programme_pr", "from_pr_id"),
            Self::ProgrammeDependencyTo => ("programme_dependency", "programme_pr", "to_pr_id"),
        };
        JoinShape {
            child_table: child_table.to_owned(),
            parent_table: parent_table.to_owned(),
            child_column: child_column.to_owned(),
        }
    }
}

const UNSUPPORTED_COLUMN_ATTRIBUTE: &str =
    "column attributes such as #[sql_name] rename the SQL column; teach this parser first";
const UNSUPPORTED_COLUMN_TYPE: &str = "column type is not a diesel sql type path";
const UNMAPPED_SQL_TYPE: &str = "diesel sql type has no strict storage class mapping";
const NESTED_NULLABLE: &str = "Nullable may not wrap Nullable";

#[derive(Debug, PartialEq, Eq)]
struct ColumnShape {
    name: String,
    storage: String,
    nullable: bool,
    key_position: Option<usize>,
}

struct ColumnDeclaration {
    name: String,
    storage: String,
    nullable: bool,
}

struct TableDeclaration {
    name: String,
    columns: Vec<ColumnShape>,
}

struct SameQueryAllowance {
    tables: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct JoinShape {
    child_table: String,
    parent_table: String,
    child_column: String,
}

#[derive(QueryableByName)]
struct IntrospectedColumn {
    #[diesel(sql_type = Text)]
    column_name: String,
    #[diesel(sql_type = Text)]
    declared_type: String,
    #[diesel(sql_type = Integer)]
    not_null: i32,
    #[diesel(sql_type = Integer)]
    key_position: i32,
}

#[derive(QueryableByName)]
struct IntrospectedForeignKey {
    #[diesel(sql_type = Integer)]
    key_id: i32,
    #[diesel(sql_type = Text)]
    parent_table: String,
    #[diesel(sql_type = Text)]
    child_column: String,
}

#[derive(QueryableByName)]
struct IntrospectedTable {
    #[diesel(sql_type = Integer)]
    without_rowid: i32,
}

fn strict_storage_class(declared: &str) -> String {
    let normalized = declared.to_ascii_uppercase();
    let Some((_, storage)) =
        STRICT_STORAGE_CLASSES.iter().find(|(spelling, _)| normalized == *spelling)
    else {
        panic!("{declared} is not a strict storage class");
    };
    (*storage).to_string()
}

fn sql_type_storage(sql_type: &Ident) -> Option<String> {
    let name = sql_type.to_string();
    SQL_TYPE_STORAGE
        .iter()
        .find(|(candidate, _)| name == *candidate)
        .map(|(_, storage)| (*storage).to_string())
}

fn declared_storage(declared: &Type) -> syn::Result<(String, bool)> {
    let Type::Path(path) = declared else {
        return Err(syn::Error::new_spanned(declared, UNSUPPORTED_COLUMN_TYPE));
    };
    let Some(segment) = path.path.segments.last() else {
        return Err(syn::Error::new_spanned(declared, UNSUPPORTED_COLUMN_TYPE));
    };

    if segment.ident == NULLABLE_WRAPPER {
        let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            return Err(syn::Error::new_spanned(declared, UNSUPPORTED_COLUMN_TYPE));
        };
        let Some(GenericArgument::Type(inner)) = arguments.args.first() else {
            return Err(syn::Error::new_spanned(declared, UNSUPPORTED_COLUMN_TYPE));
        };
        let (storage, already_nullable) = declared_storage(inner)?;
        if already_nullable {
            return Err(syn::Error::new_spanned(declared, NESTED_NULLABLE));
        }
        return Ok((storage, true));
    }

    let Some(storage) = sql_type_storage(&segment.ident) else {
        return Err(syn::Error::new_spanned(declared, UNMAPPED_SQL_TYPE));
    };
    Ok((storage, false))
}

impl Parse for ColumnDeclaration {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let attributes = input.call(Attribute::parse_outer)?;
        let name: Ident = input.parse()?;
        if !attributes.is_empty() {
            return Err(syn::Error::new_spanned(name, UNSUPPORTED_COLUMN_ATTRIBUTE));
        }
        input.parse::<Token![->]>()?;
        let declared: Type = input.parse()?;
        let (storage, nullable) = declared_storage(&declared)?;
        Ok(Self { name: name.to_string(), storage, nullable })
    }
}

impl Parse for TableDeclaration {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name: Ident = input.parse()?;

        let keys;
        parenthesized!(keys in input);
        let primary_key: Punctuated<Ident, Token![,]> = Punctuated::parse_terminated(&keys)?;
        let key_names: Vec<String> = primary_key.iter().map(Ident::to_string).collect();

        let body;
        braced!(body in input);
        let declarations: Punctuated<ColumnDeclaration, Token![,]> =
            Punctuated::parse_terminated(&body)?;

        let columns = declarations
            .into_iter()
            .map(|declaration| {
                let key_position = key_names
                    .iter()
                    .position(|key| key == &declaration.name)
                    .map(|index| index + 1);
                ColumnShape {
                    name: declaration.name,
                    storage: declaration.storage,
                    nullable: declaration.nullable,
                    key_position,
                }
            })
            .collect();

        Ok(Self { name: name.to_string(), columns })
    }
}

impl Parse for SameQueryAllowance {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let listed: Punctuated<Ident, Token![,]> = Punctuated::parse_terminated(input)?;
        Ok(Self { tables: listed.iter().map(Ident::to_string).collect() })
    }
}

impl Parse for JoinShape {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let child: Ident = input.parse()?;
        input.parse::<Token![->]>()?;
        let parent: Ident = input.parse()?;
        let column;
        parenthesized!(column in input);
        let child_column: Ident = column.parse()?;
        Ok(Self {
            child_table: child.to_string(),
            parent_table: parent.to_string(),
            child_column: child_column.to_string(),
        })
    }
}

fn invocations_of(name: &str) -> Vec<ItemMacro> {
    let parsed = syn::parse_file(SCHEMA_SOURCE).expect("schema source parses as rust");
    parsed
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Macro(invocation)
                if invocation
                    .mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == name) =>
            {
                Some(invocation)
            }
            _ => None,
        })
        .collect()
}

fn declared_tables() -> BTreeMap<String, Vec<ColumnShape>> {
    let invocations = invocations_of(TABLE_MACRO);
    let invoked = invocations.len();
    assert!(invoked > 0, "no diesel::table! blocks parsed out of {SCHEMA_PATH}");

    let mut tables = BTreeMap::new();
    for invocation in invocations {
        let declaration: TableDeclaration =
            syn::parse2(invocation.mac.tokens).expect("diesel::table! block parses");
        assert!(!declaration.columns.is_empty(), "{} declares no column", declaration.name);
        let duplicate = tables.insert(declaration.name.clone(), declaration.columns);
        assert!(duplicate.is_none(), "{SCHEMA_PATH} declares a table twice");
    }
    assert_eq!(tables.len(), invoked);
    tables
}

fn declared_joins() -> BTreeSet<JoinShape> {
    let invocations = invocations_of(JOINABLE_MACRO);
    let invoked = invocations.len();
    assert!(invoked > 0, "no diesel::joinable! blocks parsed out of {SCHEMA_PATH}");

    let mut joins = BTreeSet::new();
    for invocation in invocations {
        let join: JoinShape =
            syn::parse2(invocation.mac.tokens).expect("diesel::joinable! block parses");
        assert!(joins.insert(join), "{SCHEMA_PATH} declares a join twice");
    }
    assert_eq!(joins.len(), invoked);
    joins
}

fn declared_same_query_tables() -> BTreeSet<String> {
    let mut invocations = invocations_of(SAME_QUERY_MACRO);
    assert_eq!(invocations.len(), 1, "{SCHEMA_PATH} needs exactly one same-query allowance");

    let invocation = invocations.remove(0);
    let allowance: SameQueryAllowance =
        syn::parse2(invocation.mac.tokens).expect("same-query allowance parses");
    let names: BTreeSet<String> = allowance.tables.iter().cloned().collect();
    assert_eq!(names.len(), allowance.tables.len(), "{SCHEMA_PATH} lists a table twice");
    names
}

fn introspected_columns(connection: &mut SqliteConnection, table: &str) -> Vec<ColumnShape> {
    sql_query(COLUMN_INFO_QUERY)
        .bind::<Text, _>(table)
        .load::<IntrospectedColumn>(connection)
        .expect("table_info introspection")
        .into_iter()
        .map(|column| {
            let key_position = if column.key_position == NO_KEY_POSITION {
                None
            } else {
                Some(usize::try_from(column.key_position).expect("primary key position"))
            };
            ColumnShape {
                name: column.column_name,
                storage: strict_storage_class(&column.declared_type),
                nullable: column.not_null != NOT_NULL_FLAG,
                key_position,
            }
        })
        .collect()
}

fn introspected_joins(connection: &mut SqliteConnection, table: &str) -> Vec<JoinShape> {
    let keys: Vec<IntrospectedForeignKey> = sql_query(FOREIGN_KEY_QUERY)
        .bind::<Text, _>(table)
        .load(connection)
        .expect("foreign_key_list introspection");

    let mut by_key: BTreeMap<i32, Vec<IntrospectedForeignKey>> = BTreeMap::new();
    for key in keys {
        by_key.entry(key.key_id).or_default().push(key);
    }

    by_key
        .into_values()
        .filter(|columns| columns.len() == SINGLE_COLUMN_FOREIGN_KEY)
        .filter_map(|columns| columns.into_iter().next())
        .map(|key| JoinShape {
            child_table: table.to_string(),
            parent_table: key.parent_table,
            child_column: key.child_column,
        })
        .collect()
}

fn migrated_table_names(connection: &mut SqliteConnection) -> Vec<String> {
    let mut catalogued = user_table_names(connection);
    catalogued.sort();
    assert!(!catalogued.is_empty(), "the applied migrations created no table");
    catalogued
}

#[test]
fn the_hand_maintained_schema_matches_every_migrated_column() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let catalogued = migrated_table_names(&mut connection);
    let declared = declared_tables();
    let implicit_rowid_tables: BTreeSet<&str> = IMPLICIT_ROWID_TABLES.into_iter().collect();
    assert_eq!(implicit_rowid_tables.len(), IMPLICIT_ROWID_TABLES.len());
    let declared_names: Vec<String> = declared.keys().cloned().collect();
    assert_eq!(
        declared_names, catalogued,
        "{SCHEMA_PATH} and the migrated database disagree on the table set"
    );

    let mut introspected_total = 0usize;
    let mut keyed_tables = 0usize;
    let mut verified_implicit_rowid_tables = BTreeSet::new();
    for table in &catalogued {
        let migrated = introspected_columns(&mut connection, table);
        assert!(!migrated.is_empty(), "migrated table {table} reports no column");
        introspected_total += migrated.len();
        if migrated.iter().any(|column| column.key_position.is_some()) {
            keyed_tables += 1;
        }

        let hand_maintained = declared.get(table).expect("declared table");
        if implicit_rowid_tables.contains(table.as_str()) {
            let rowid_columns: Vec<&ColumnShape> =
                hand_maintained.iter().filter(|column| column.name == ROWID_COLUMN).collect();
            assert_eq!(
                rowid_columns,
                vec![&ColumnShape {
                    name: ROWID_COLUMN.to_owned(),
                    storage: INTEGER_STORAGE.to_owned(),
                    nullable: false,
                    key_position: None,
                }],
                "{SCHEMA_PATH} must type the implicit rowid of {table} exactly"
            );
            assert!(
                migrated.iter().all(|column| column.name != ROWID_COLUMN),
                "migrated {table} declares rowid explicitly"
            );
            let table_info: Vec<IntrospectedTable> = sql_query(TABLE_LIST_QUERY)
                .bind::<Text, _>(table)
                .load(&mut connection)
                .expect("table_list introspection");
            assert_eq!(table_info.len(), 1, "migrated {table} has no unique table_list entry");
            assert_eq!(table_info[0].without_rowid, 0, "migrated {table} is WITHOUT ROWID");
            assert!(verified_implicit_rowid_tables.insert(table.as_str()));
        }
        let hand_maintained: Vec<&ColumnShape> = hand_maintained
            .iter()
            .filter(|column| {
                !implicit_rowid_tables.contains(table.as_str()) || column.name != ROWID_COLUMN
            })
            .collect();
        let migrated_columns: Vec<&ColumnShape> = migrated.iter().collect();
        assert_eq!(
            hand_maintained, migrated_columns,
            "{SCHEMA_PATH} disagrees with the migrated {table} on column set, order, \
             nullability, primary key or storage class"
        );
    }

    let declared_total: usize = declared.values().map(Vec::len).sum();
    assert_eq!(verified_implicit_rowid_tables, implicit_rowid_tables);
    assert_eq!(declared_total, introspected_total + implicit_rowid_tables.len());
    assert!(
        introspected_total > catalogued.len(),
        "{introspected_total} columns across {} tables is too few to be a real schema",
        catalogued.len()
    );
    assert_eq!(keyed_tables, catalogued.len(), "every migrated table declares a primary key");
}

#[test]
fn every_declared_join_and_migrated_foreign_key_agree() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let catalogued = migrated_table_names(&mut connection);
    let migrated: BTreeSet<JoinShape> =
        catalogued.iter().flat_map(|table| introspected_joins(&mut connection, table)).collect();
    assert!(!migrated.is_empty(), "the applied migrations created no foreign key");

    let non_joinable: BTreeSet<JoinShape> =
        NON_JOINABLE_FOREIGN_KEYS.into_iter().map(NonJoinableForeignKey::shape).collect();
    assert_eq!(non_joinable.len(), NON_JOINABLE_FOREIGN_KEYS.len());
    assert!(migrated.len() > non_joinable.len());
    for key in &non_joinable {
        assert!(migrated.contains(key), "required non-joinable foreign key is absent: {key:?}");
    }

    let declared = declared_joins();
    let unbacked: Vec<&JoinShape> = declared.difference(&migrated).collect();
    assert!(unbacked.is_empty(), "{SCHEMA_PATH} joins without a foreign key: {unbacked:?}");
    let unjoined: Vec<&JoinShape> =
        migrated.difference(&declared).filter(|key| !non_joinable.contains(*key)).collect();
    assert!(
        unjoined.is_empty(),
        "migrated foreign keys without a {SCHEMA_PATH} join: {unjoined:?}"
    );
}

#[test]
fn the_same_query_allowance_lists_every_migrated_table() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let catalogued: BTreeSet<String> = migrated_table_names(&mut connection).into_iter().collect();
    let allowed = declared_same_query_tables();
    assert!(!allowed.is_empty(), "{SCHEMA_PATH} allows no table in a shared query");
    assert_eq!(
        allowed, catalogued,
        "{SCHEMA_PATH} same-query allowance and the migrated database disagree"
    );
}
