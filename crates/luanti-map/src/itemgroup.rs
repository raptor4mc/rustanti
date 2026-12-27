//! Item groups (upstream: src/itemgroup.h).

use std::collections::HashMap;

/// `ItemGroupList`
pub type ItemGroupList = HashMap<String, i32>;

/// `itemgroup_get`
pub fn itemgroup_get(groups: &ItemGroupList, name: &str) -> i32 {
    groups.get(name).copied().unwrap_or(0)
}
