use super::UASSET_NOT_LISTED;

use shared_types::settings_schema::group_digits;

pub const DIFF_HINT_LINE_BREAK: &str = "\n";

pub fn diff_change_position(position: usize, total: usize) -> String {
    super::diff_change_of(position, total)
}

pub fn lfs_download_label(bytes: u64) -> String {
    super::lfs_download_size(image_bytes(bytes))
}

pub fn lfs_download_too_large_label(bytes: u64) -> String {
    super::lfs_download_too_large(image_bytes(bytes))
}

pub fn table_changed_columns(count: usize) -> String {
    super::table_changed_column_count(count)
}

pub fn table_moved_rows(count: usize) -> String {
    super::table_moved_row_count(count)
}

pub fn diff_context_count(count: u32) -> String {
    super::diff_unchanged_lines(count)
}

pub fn image_bytes(bytes: u64) -> String {
    format!("{} B", group_digits(bytes))
}

pub fn stat_lfs_header(bytes: u64, state: &str) -> String {
    super::stat_lfs_stored(image_bytes(bytes), state)
}

fn signed(value: i64) -> String {
    let sign = if value >= 0 { '+' } else { '\u{2212}' };
    format!("{sign}{}", group_digits(value.unsigned_abs()))
}

pub fn image_size_change(bytes: i64) -> String {
    super::image_size_delta(signed(bytes))
}

pub fn image_dimension_change(width: i64, height: i64) -> String {
    super::image_dimension_delta(signed(width), signed(height))
}

fn lfs_address_place(is_inside: bool) -> String {
    if is_inside { format!(" {}", super::LFS_ADDRESS_INSIDE) } else { String::new() }
}

pub fn lfs_workspace_changed_body(
    address: &str,
    remembered: &str,
    is_inside: bool,
    workspace: &str,
) -> String {
    let place = lfs_address_place(is_inside);
    super::lfs_workspace_changed(workspace, remembered, address, place)
}

pub fn lfs_workspace_consent_body(address: &str, is_inside: bool, workspace: &str) -> String {
    let place = lfs_address_place(is_inside);
    super::lfs_workspace_consent(workspace, address, place)
}

pub fn lfs_checkout_consent_body(host: &str, storage: bool, repository: &str) -> String {
    if storage {
        super::lfs_checkout_storage(repository, host)
    } else {
        super::lfs_checkout_named(repository, host)
    }
}

pub fn lfs_push_consent_body(host: &str, storage: bool) -> String {
    if storage { super::lfs_push_storage(host) } else { super::lfs_push_named(host) }
}

pub fn lfs_consent_body(host: &str, storage: bool) -> String {
    if storage { super::lfs_file_storage(host) } else { super::lfs_file_named(host) }
}
pub fn sound_side_notice(side: &str, notice: &str) -> String {
    format!("{side}: {notice}")
}
pub fn sound_facts(side: &str, seconds: f32, rate: u32, channels: usize) -> String {
    super::sound_facts_line(side, super::decimal(seconds, 2), rate, channels)
}
pub fn sound_position(position: f32, length: f32) -> String {
    format!("{} / {} s", super::decimal(position, 1), super::decimal(length, 1))
}
pub fn uasset_list_unknown(label: &str) -> String {
    format!("{label}: {UASSET_NOT_LISTED}")
}
pub fn uasset_added_line(name: &str) -> String {
    format!("+ {name}")
}
pub fn uasset_removed_line(name: &str) -> String {
    format!("- {name}")
}
