//! Port of upstream unittest/test_mapnode.cpp (1:1).
//!
//! SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::mapnode::{LightBank, MapNode, CONTENT_AIR};
use luanti_map::nodedef::NodeDefManager;

/// Upstream: TestMapNode::testNodeProperties(nodedef)
#[test]
fn test_node_properties() {
    let nodedef = NodeDefManager::new();

    let mut n = MapNode::from_content(CONTENT_AIR);

    let f = nodedef.get_node_lighting_flags(&n);
    assert_eq!(n.get_content(), CONTENT_AIR);
    assert_eq!(n.get_light(LightBank::Day, f), 0);
    assert_eq!(n.get_light(LightBank::Night, f), 0);

    // Transparency
    n.set_content(CONTENT_AIR);
    assert!(nodedef.get(n.get_content()).light_propagates);
}
