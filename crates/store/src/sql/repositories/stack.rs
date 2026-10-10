use std::collections::HashMap;

use diesel::prelude::*;
use shared_errors::{Error, Result, StackRejection};

use crate::sql::db_models::{
    DbNewStackEdge, DbNewStackNativeChainOverride, DbNewStackNode, DbNewStackProviderBinding,
    DbStack, DbStackEdge, DbStackImport, DbStackNativeChainOverride, DbStackNode,
    DbStackProviderBinding,
};
use crate::sql::error::{list_limit_exceeded, map_backend_error};
use crate::sql::limits::{LIST_OVERFLOW_PROBE_ROWS, STACK_LIST_LIMIT};
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportRecord, StackNativeChainOverrideRecord, StackNodeRecord,
    StackRecord,
};
use crate::sql::tables::{
    STACK_EDGE_TABLE, STACK_FROZEN_BRANCH_TABLE, STACK_IMPORT_TABLE,
    STACK_NATIVE_CHAIN_OVERRIDE_TABLE, STACK_NODE_TABLE, STACK_PROVIDER_BINDING_TABLE, STACK_TABLE,
};

const UPSERT_OPERATION: &str = "stack_upsert";
const REPLACE_NODES_OPERATION: &str = "stack_node_replace";
const REPLACE_FROZEN_BRANCHES_OPERATION: &str = "stack_frozen_branch_replace";
const REPLACE_EDGES_OPERATION: &str = "stack_edge_replace";
const REPLACE_BINDINGS_OPERATION: &str = "stack_provider_binding_replace";
const REPLACE_NATIVE_CHAIN_OVERRIDES_OPERATION: &str = "stack_native_chain_override_replace";
const FIND_OPERATION: &str = "stack_find";
const LIST_OPERATION: &str = "stack_list";
const DELETE_OPERATION: &str = "stack_delete";
const UPSERT_IMPORT_OPERATION: &str = "stack_import_upsert";
const FIND_IMPORT_OPERATION: &str = "stack_import_find";
const DELETE_IMPORT_OPERATION: &str = "stack_import_delete";
const CROSS_REPOSITORY_WRITE: &str = "stack id belongs to another repository identity";

pub(crate) struct StackRepository;

impl StackRepository {
    pub(crate) fn insert_only(conn: &mut SqliteConnection, record: &StackRecord) -> Result<bool> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        record.validated()?;
        Self::ensure_branch_ownership(conn, record)?;
        let inserted = diesel::insert_into(stack_dsl::stack)
            .values(DbStack::from_record(record))
            .on_conflict(stack_dsl::id)
            .do_nothing()
            .execute(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_TABLE, error))?;
        if inserted == 0 {
            return Ok(false);
        }
        Self::replace_nodes(conn, &record.id, &record.nodes)?;
        Self::replace_frozen_branches(conn, &record.id, &record.frozen_branches)?;
        Self::replace_edges(conn, &record.id, &record.edges)?;
        Self::replace_bindings(conn, &record.id, &record.nodes)?;
        Self::replace_native_chain_overrides(conn, &record.id, &record.native_chain_overrides)?;
        Ok(true)
    }

    fn ensure_branch_ownership(conn: &mut SqliteConnection, record: &StackRecord) -> Result<()> {
        use crate::sql::schema::stack::dsl as stack_dsl;
        use crate::sql::schema::stack_node::dsl as node_dsl;

        for node in &record.nodes {
            let owner: Option<String> = node_dsl::stack_node
                .inner_join(stack_dsl::stack)
                .filter(stack_dsl::repository_identity.eq(&record.repository_identity))
                .filter(node_dsl::branch_name.eq(&node.branch_name))
                .filter(node_dsl::stack_id.ne(&record.id))
                .select(node_dsl::stack_id)
                .first(conn)
                .optional()
                .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_NODE_TABLE, error))?;
            if let Some(owner) = owner {
                return Err(Error::Stack {
                    reason: StackRejection::BranchInTwoStacks {
                        branch_name: node.branch_name.clone(),
                        stack_id: owner,
                        other_stack_id: record.id.clone(),
                    },
                });
            }
        }
        Ok(())
    }

    pub(crate) fn release_branch_membership(
        conn: &mut SqliteConnection,
        id: &str,
        repository_identity: &str,
    ) -> Result<()> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        let owned: bool = diesel::select(diesel::dsl::exists(
            stack_dsl::stack
                .find(id)
                .filter(stack_dsl::repository_identity.eq(repository_identity)),
        ))
        .get_result(conn)
        .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_TABLE, error))?;
        if owned {
            Self::replace_nodes(conn, id, &[])?;
        }
        Ok(())
    }

    pub(crate) fn upsert(conn: &mut SqliteConnection, record: &StackRecord) -> Result<()> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        record.validated()?;
        Self::ensure_branch_ownership(conn, record)?;
        let new_row = DbStack::from_record(record);
        let updated = diesel::update(
            stack_dsl::stack
                .find(&record.id)
                .filter(stack_dsl::repository_identity.eq(&new_row.repository_identity)),
        )
        .set((
            stack_dsl::trunk_branch.eq(&new_row.trunk_branch),
            stack_dsl::schema_version.eq(new_row.schema_version),
            stack_dsl::provenance.eq(new_row.provenance),
            stack_dsl::discovered_provider.eq(new_row.discovered_provider),
            stack_dsl::updated_at.eq(new_row.updated_at),
        ))
        .execute(conn)
        .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_TABLE, error))?;
        if updated == 0 {
            let owned_elsewhere: bool = diesel::select(diesel::dsl::exists(
                stack_dsl::stack.filter(stack_dsl::id.eq(&record.id)),
            ))
            .get_result(conn)
            .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_TABLE, error))?;
            if owned_elsewhere {
                return Err(Error::Validation {
                    reason: format!("{CROSS_REPOSITORY_WRITE}: {}", record.id),
                });
            }
            diesel::insert_into(stack_dsl::stack)
                .values(new_row)
                .execute(conn)
                .map_err(|error| map_backend_error(UPSERT_OPERATION, STACK_TABLE, error))?;
        }

        Self::replace_nodes(conn, &record.id, &record.nodes)?;
        Self::replace_frozen_branches(conn, &record.id, &record.frozen_branches)?;
        Self::replace_edges(conn, &record.id, &record.edges)?;
        Self::replace_bindings(conn, &record.id, &record.nodes)?;
        Self::replace_native_chain_overrides(conn, &record.id, &record.native_chain_overrides)?;
        Ok(())
    }

    fn replace_nodes(
        conn: &mut SqliteConnection,
        stack_id: &str,
        nodes: &[StackNodeRecord],
    ) -> Result<()> {
        use crate::sql::schema::stack_node::dsl as node_dsl;

        diesel::delete(node_dsl::stack_node.filter(node_dsl::stack_id.eq(stack_id)))
            .execute(conn)
            .map_err(|error| map_backend_error(REPLACE_NODES_OPERATION, STACK_NODE_TABLE, error))?;
        if nodes.is_empty() {
            return Ok(());
        }
        let rows: Vec<DbNewStackNode> =
            nodes.iter().map(|node| DbNewStackNode::from_record(stack_id, node)).collect();
        diesel::insert_into(node_dsl::stack_node)
            .values(rows)
            .execute(conn)
            .map_err(|error| map_backend_error(REPLACE_NODES_OPERATION, STACK_NODE_TABLE, error))?;
        Ok(())
    }

    fn replace_frozen_branches(
        conn: &mut SqliteConnection,
        stack_id: &str,
        frozen_branches: &[String],
    ) -> Result<()> {
        use crate::sql::schema::stack_frozen_branch::dsl as frozen_dsl;

        diesel::delete(frozen_dsl::stack_frozen_branch.filter(frozen_dsl::stack_id.eq(stack_id)))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    REPLACE_FROZEN_BRANCHES_OPERATION,
                    STACK_FROZEN_BRANCH_TABLE,
                    error,
                )
            })?;
        if frozen_branches.is_empty() {
            return Ok(());
        }
        let rows: Vec<(&str, &str)> =
            frozen_branches.iter().map(|branch_name| (stack_id, branch_name.as_str())).collect();
        diesel::insert_into(frozen_dsl::stack_frozen_branch)
            .values(
                rows.iter()
                    .map(|(id, name)| {
                        (frozen_dsl::stack_id.eq(*id), frozen_dsl::branch_name.eq(*name))
                    })
                    .collect::<Vec<_>>(),
            )
            .execute(conn)
            .map_err(|error| {
                map_backend_error(
                    REPLACE_FROZEN_BRANCHES_OPERATION,
                    STACK_FROZEN_BRANCH_TABLE,
                    error,
                )
            })?;
        Ok(())
    }

    fn frozen_branches_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<Vec<String>> {
        use crate::sql::schema::stack_frozen_branch::dsl as frozen_dsl;

        frozen_dsl::stack_frozen_branch
            .filter(frozen_dsl::stack_id.eq(stack_id))
            .select(frozen_dsl::branch_name)
            .order(frozen_dsl::branch_name.asc())
            .load(conn)
            .map_err(|error| map_backend_error(FIND_OPERATION, STACK_FROZEN_BRANCH_TABLE, error))
    }

    fn replace_edges(
        conn: &mut SqliteConnection,
        stack_id: &str,
        edges: &[StackEdgeRecord],
    ) -> Result<()> {
        use crate::sql::schema::stack_edge::dsl as edge_dsl;

        diesel::delete(edge_dsl::stack_edge.filter(edge_dsl::stack_id.eq(stack_id)))
            .execute(conn)
            .map_err(|error| map_backend_error(REPLACE_EDGES_OPERATION, STACK_EDGE_TABLE, error))?;
        if edges.is_empty() {
            return Ok(());
        }
        let rows: Vec<DbNewStackEdge> =
            edges.iter().map(|edge| DbNewStackEdge::from_record(stack_id, edge)).collect();
        diesel::insert_into(edge_dsl::stack_edge)
            .values(rows)
            .execute(conn)
            .map_err(|error| map_backend_error(REPLACE_EDGES_OPERATION, STACK_EDGE_TABLE, error))?;
        Ok(())
    }

    fn replace_bindings(
        conn: &mut SqliteConnection,
        stack_id: &str,
        nodes: &[StackNodeRecord],
    ) -> Result<()> {
        use crate::sql::schema::stack_provider_binding::dsl as binding_dsl;

        diesel::delete(
            binding_dsl::stack_provider_binding.filter(binding_dsl::stack_id.eq(stack_id)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(REPLACE_BINDINGS_OPERATION, STACK_PROVIDER_BINDING_TABLE, error)
        })?;
        let rows: Vec<DbNewStackProviderBinding> = nodes
            .iter()
            .filter_map(|node| {
                node.provider_binding.as_ref().map(|binding| {
                    DbNewStackProviderBinding::from_record(stack_id, &node.branch_name, binding)
                })
            })
            .collect();
        if rows.is_empty() {
            return Ok(());
        }
        diesel::insert_into(binding_dsl::stack_provider_binding)
            .values(rows)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(REPLACE_BINDINGS_OPERATION, STACK_PROVIDER_BINDING_TABLE, error)
            })?;
        Ok(())
    }

    fn replace_native_chain_overrides(
        conn: &mut SqliteConnection,
        stack_id: &str,
        overrides: &[StackNativeChainOverrideRecord],
    ) -> Result<()> {
        use crate::sql::schema::stack_native_chain_override::dsl as override_dsl;

        diesel::delete(
            override_dsl::stack_native_chain_override.filter(override_dsl::stack_id.eq(stack_id)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(
                REPLACE_NATIVE_CHAIN_OVERRIDES_OPERATION,
                STACK_NATIVE_CHAIN_OVERRIDE_TABLE,
                error,
            )
        })?;
        if overrides.is_empty() {
            return Ok(());
        }
        let rows: Vec<DbNewStackNativeChainOverride> = overrides
            .iter()
            .map(|override_record| {
                DbNewStackNativeChainOverride::from_record(stack_id, override_record)
            })
            .collect();
        diesel::insert_into(override_dsl::stack_native_chain_override)
            .values(rows)
            .execute(conn)
            .map_err(|error| {
            map_backend_error(
                REPLACE_NATIVE_CHAIN_OVERRIDES_OPERATION,
                STACK_NATIVE_CHAIN_OVERRIDE_TABLE,
                error,
            )
        })?;
        Ok(())
    }

    fn native_chain_overrides_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<Vec<StackNativeChainOverrideRecord>> {
        use crate::sql::schema::stack_native_chain_override::dsl as override_dsl;

        let rows: Vec<DbStackNativeChainOverride> = override_dsl::stack_native_chain_override
            .filter(override_dsl::stack_id.eq(stack_id))
            .select(DbStackNativeChainOverride::as_select())
            .order(override_dsl::fork_branch.asc())
            .load(conn)
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, STACK_NATIVE_CHAIN_OVERRIDE_TABLE, error)
            })?;
        Ok(rows.into_iter().map(DbStackNativeChainOverride::into_record).collect())
    }

    pub(crate) fn find_scoped(
        conn: &mut SqliteConnection,
        id: &str,
        repository_identity: &str,
    ) -> Result<Option<StackRecord>> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        let row: Option<DbStack> = stack_dsl::stack
            .find(id)
            .filter(stack_dsl::repository_identity.eq(repository_identity))
            .select(DbStack::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_OPERATION, STACK_TABLE, error))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let nodes = Self::nodes_for_stack(conn, id)?;
        let edges = Self::edges_for_stack(conn, id)?;
        let native_chain_overrides = Self::native_chain_overrides_for_stack(conn, id)?;
        let frozen_branches = Self::frozen_branches_for_stack(conn, id)?;
        Ok(Some(row.into_record(nodes, edges, native_chain_overrides, frozen_branches)?))
    }

    pub(crate) fn list_for_repository(
        conn: &mut SqliteConnection,
        repository_identity: &str,
    ) -> Result<Vec<StackRecord>> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        let rows: Vec<DbStack> = stack_dsl::stack
            .filter(stack_dsl::repository_identity.eq(repository_identity))
            .select(DbStack::as_select())
            .order(stack_dsl::updated_at.desc())
            .limit(STACK_LIST_LIMIT + LIST_OVERFLOW_PROBE_ROWS)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, STACK_TABLE, error))?;
        if rows.len() > STACK_LIST_LIMIT as usize {
            return Err(list_limit_exceeded(LIST_OPERATION, STACK_TABLE, STACK_LIST_LIMIT));
        }
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            let stack_id = row.id.clone();
            let nodes = Self::nodes_for_stack(conn, &stack_id)?;
            let edges = Self::edges_for_stack(conn, &stack_id)?;
            let native_chain_overrides = Self::native_chain_overrides_for_stack(conn, &stack_id)?;
            let frozen_branches = Self::frozen_branches_for_stack(conn, &stack_id)?;
            records.push(row.into_record(nodes, edges, native_chain_overrides, frozen_branches)?);
        }
        Ok(records)
    }

    fn nodes_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<Vec<StackNodeRecord>> {
        use crate::sql::schema::stack_node::dsl as node_dsl;

        let node_rows: Vec<DbStackNode> = node_dsl::stack_node
            .filter(node_dsl::stack_id.eq(stack_id))
            .select(DbStackNode::as_select())
            .order(node_dsl::branch_name.asc())
            .load(conn)
            .map_err(|error| map_backend_error(FIND_OPERATION, STACK_NODE_TABLE, error))?;
        let mut bindings = Self::bindings_for_stack(conn, stack_id)?;
        Ok(node_rows
            .into_iter()
            .map(|row| {
                let binding = bindings.remove(&row.branch_name);
                row.into_record(binding)
            })
            .collect())
    }

    fn bindings_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<HashMap<String, crate::sql::stack_records::StackProviderBindingDetails>> {
        use crate::sql::schema::stack_provider_binding::dsl as binding_dsl;

        let rows: Vec<(String, DbStackProviderBinding)> = binding_dsl::stack_provider_binding
            .filter(binding_dsl::stack_id.eq(stack_id))
            .select((binding_dsl::branch_name, DbStackProviderBinding::as_select()))
            .load(conn)
            .map_err(|error| {
                map_backend_error(FIND_OPERATION, STACK_PROVIDER_BINDING_TABLE, error)
            })?;
        Ok(rows.into_iter().map(|(branch, row)| (branch, row.into_record())).collect())
    }

    fn edges_for_stack(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<Vec<StackEdgeRecord>> {
        use crate::sql::schema::stack_edge::dsl as edge_dsl;

        let rows: Vec<DbStackEdge> = edge_dsl::stack_edge
            .filter(edge_dsl::stack_id.eq(stack_id))
            .select(DbStackEdge::as_select())
            .order((edge_dsl::child_branch.asc(), edge_dsl::parent_branch.asc()))
            .load(conn)
            .map_err(|error| map_backend_error(FIND_OPERATION, STACK_EDGE_TABLE, error))?;
        Ok(rows.into_iter().map(DbStackEdge::into_record).collect())
    }

    pub(crate) fn delete_scoped(
        conn: &mut SqliteConnection,
        id: &str,
        repository_identity: &str,
    ) -> Result<bool> {
        use crate::sql::schema::stack::dsl as stack_dsl;

        let deleted = diesel::delete(
            stack_dsl::stack
                .filter(stack_dsl::id.eq(id))
                .filter(stack_dsl::repository_identity.eq(repository_identity)),
        )
        .execute(conn)
        .map_err(|error| map_backend_error(DELETE_OPERATION, STACK_TABLE, error))?;
        Ok(deleted > 0)
    }

    pub(crate) fn upsert_import(
        conn: &mut SqliteConnection,
        stack_id: &str,
        record: &StackImportRecord,
    ) -> Result<()> {
        use crate::sql::schema::stack_import::dsl as import_dsl;

        record.validated()?;
        let updated = diesel::update(import_dsl::stack_import.find(stack_id))
            .set((
                import_dsl::tool.eq(record.tool),
                import_dsl::location.eq(&record.location),
                import_dsl::detected_format.eq(&record.detected_format),
                import_dsl::detected_version.eq(&record.detected_version),
                import_dsl::imported_snapshot_digest.eq(&record.digest),
                import_dsl::imported_at.eq(record.imported_at_unix_ms),
            ))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(UPSERT_IMPORT_OPERATION, STACK_IMPORT_TABLE, error)
            })?;
        if updated == 0 {
            diesel::insert_into(import_dsl::stack_import)
                .values(DbStackImport::from_record(stack_id, record))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(UPSERT_IMPORT_OPERATION, STACK_IMPORT_TABLE, error)
                })?;
        }
        Ok(())
    }

    pub(crate) fn delete_import(conn: &mut SqliteConnection, stack_id: &str) -> Result<()> {
        use crate::sql::schema::stack_import::dsl as import_dsl;

        diesel::delete(import_dsl::stack_import.filter(import_dsl::stack_id.eq(stack_id)))
            .execute(conn)
            .map_err(|error| {
                map_backend_error(DELETE_IMPORT_OPERATION, STACK_IMPORT_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn find_import(
        conn: &mut SqliteConnection,
        stack_id: &str,
    ) -> Result<Option<StackImportRecord>> {
        use crate::sql::schema::stack_import::dsl as import_dsl;

        let row: Option<DbStackImport> = import_dsl::stack_import
            .find(stack_id)
            .select(DbStackImport::as_select())
            .first(conn)
            .optional()
            .map_err(|error| map_backend_error(FIND_IMPORT_OPERATION, STACK_IMPORT_TABLE, error))?;
        Ok(row.map(DbStackImport::into_record))
    }
}
