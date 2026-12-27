//! Tests for modules that upstream ships without a dedicated unittest file
//! (nodetimer, metadata, nameidmapping, nodedef, pointabilities, sound_spec,
//! itemgroup, staticobject). These are behavior/round-trip tests written
//! against the ported code, not 1:1 ports of upstream tests (upstream has
//! none for these in this snapshot).
//!
// Tests may unwrap/expect; the workspace lint deny applies to lib code only.
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! SPDX-License-Identifier: LGPL-2.1-or-later

use luanti_map::irr_math::{V3f, V3s16};
use luanti_map::itemgroup::{itemgroup_get, ItemGroupList};
use luanti_map::mapnode::CONTENT_AIR;
use luanti_map::metadata::{
    metadata_eq, InventoryHandle, IMetadata, NodeMetadata, NodeMetadataList, SimpleMetadata,
};
use luanti_map::nameidmapping::NameIdMapping;
use luanti_map::nodedef::{ContentFeatures, NodeBox, NodeBoxType, NodeDefManager};
use luanti_map::nodetimer::{NodeTimer, NodeTimerList};
use luanti_map::pointabilities::{Pointabilities, PointabilityType};
use luanti_map::serialization::{Reader, SerializationError, Writer};
use luanti_map::sound_spec::SoundSpec;
use luanti_map::staticobject::{StaticObject, StaticObjectList};

// ---------------- nodetimer ----------------

#[test]
fn test_nodetimer_step_and_serialize() {
    let mut list = NodeTimerList::new();
    list.insert(NodeTimer::new(1.0, 0.0, V3s16::new(1, 2, 3)));
    list.insert(NodeTimer::new(2.0, 0.0, V3s16::new(4, 5, 6)));

    assert_eq!(list.get(V3s16::new(1, 2, 3)).timeout, 1.0);

    // nothing elapsed yet
    let elapsed = list.step(0.5);
    assert!(elapsed.is_empty());

    let elapsed = list.step(0.6); // t=1.1
    assert_eq!(elapsed.len(), 1);
    assert_eq!(elapsed[0].position, V3s16::new(1, 2, 3));

    let elapsed = list.step(1.0); // t=2.1
    assert_eq!(elapsed.len(), 1);
    assert_eq!(elapsed[0].position, V3s16::new(4, 5, 6));

    let elapsed = list.step(10.0);
    assert!(elapsed.is_empty());

    // serialize round trip (format >= 25)
    let mut os = Writer::new();
    list.serialize(&mut os, 29);
    let mut list2 = NodeTimerList::new();
    let mut is = Reader::new(&os.buf);
    list2.de_serialize(&mut is, 29).unwrap();
    assert_eq!(list2.len(), list.len());
}

#[test]
fn test_nodetimer_serde_single() {
    let t = NodeTimer::new(3.25, 1.5, V3s16::new(7, 8, 9));
    let mut os = Writer::new();
    t.serialize(&mut os);
    let mut is = Reader::new(&os.buf);
    let mut t2 = NodeTimer::default();
    t2.de_serialize(&mut is).unwrap();
    assert_eq!(t2.timeout, 3.25);
    assert_eq!(t2.elapsed, 1.5);
}

// ---------------- metadata ----------------

struct DummyInventory {
    empty: bool,
}

impl InventoryHandle for DummyInventory {
    fn clear(&mut self) {}
    fn is_empty(&self) -> bool {
        self.empty
    }
    fn serialize(&self, os: &mut Writer) {
        os.write_u8(0);
    }
    fn de_serialize(&mut self, _is: &mut Reader<'_>) -> Result<(), SerializationError> {
        Ok(())
    }
}

#[test]
fn test_simple_metadata() {
    let mut m = SimpleMetadata::new();
    assert!(m.set_string("foo", "bar"));
    assert!(!m.set_string("foo", "bar")); // unchanged
    assert_eq!(m.get_string("foo"), "bar");
    assert_eq!(m.get_string("missing"), "");
    assert!(m.contains("foo"));
    assert!(!m.contains("missing"));
    assert_eq!(m.size(), 1);

    // ${} resolution
    m.set_string("ref", "${foo}");
    assert_eq!(m.get_string("ref"), "bar");

    // remove via empty set
    assert!(m.remove_string("foo"));
    assert!(!m.contains("foo"));
    assert!(m.is_modified());

    // equality
    let mut a = SimpleMetadata::new();
    let mut b = SimpleMetadata::new();
    a.set_string("k", "v");
    b.set_string("k", "v");
    assert!(metadata_eq(&a, &b));
    b.set_string("k", "w");
    assert!(!metadata_eq(&a, &b));
}

#[test]
fn test_node_metadata_private_vars() {
    let mut m = NodeMetadata::new(Box::new(DummyInventory { empty: true }));
    m.set_string("secret", "s3cret");
    m.set_string("public", "visible");
    assert!(!m.is_private("secret"));
    assert!(m.mark_private("secret", true));
    assert!(m.is_private("secret"));
    assert!(!m.mark_private("secret", true)); // already set
    assert!(m.mark_private("secret", false));
    assert!(!m.is_private("secret"));

    // serialize without disk skips private entries
    m.set_string("secret", "s3cret");
    m.mark_private("secret", true);
    let mut os = Writer::new();
    m.serialize(&mut os, 2, false);
    let mut m2 = NodeMetadata::new(Box::new(DummyInventory { empty: true }));
    let mut is = Reader::new(&os.buf);
    m2.de_serialize(&mut is, 2).unwrap();
    assert_eq!(m2.get_string("public"), "visible");
    assert_eq!(m2.get_string("secret"), ""); // not transmitted
}

#[test]
fn test_node_metadata_list() {
    let mut list = NodeMetadataList::new(true);
    assert_eq!(list.size(), 0);
    list.serialize(&mut Writer::new(), 29, true, false, false);

    let p = V3s16::new(1, 2, 3);
    let mut meta = NodeMetadata::new(Box::new(DummyInventory { empty: true }));
    meta.set_string("text", "hello");
    list.set(p, meta);
    assert!(list.get(p).is_some());
    assert!(list.get(V3s16::new(9, 9, 9)).is_none());
    assert_eq!(list.get_all_keys(), vec![p]);

    // round trip through serialization
    let mut os = Writer::new();
    list.serialize(&mut os, 29, true, false, false);
    let mut list2 = NodeMetadataList::new(true);
    let mut is = Reader::new(&os.buf);
    list2
        .de_serialize(&mut is, &|| Box::new(DummyInventory { empty: true }), false)
        .unwrap();
    assert_eq!(list2.size(), 1);
    assert_eq!(
        list2.get(p).map(|m| m.get_string("text")),
        Some("hello".to_string())
    );

    let removed = list.remove(p);
    assert!(removed.is_some());
    assert!(list.get(p).is_none());
}

// ---------------- nameidmapping ----------------

#[test]
fn test_nameidmapping() {
    let mut m = NameIdMapping::new();
    m.set(1, "default:stone");
    m.set(2, "air");
    assert_eq!(m.get_name(1), Some("default:stone".to_string()));
    assert_eq!(m.get_id("air"), Some(2));
    assert_eq!(m.size(), 2);

    m.remove_id(1);
    assert_eq!(m.get_name(1), None);
    assert_eq!(m.get_id("default:stone"), None);
    m.erase_name("air");
    assert_eq!(m.get_id("air"), None);
    assert_eq!(m.size(), 0);

    // serialize round trip
    m.set(1, "default:stone");
    m.set(CONTENT_AIR, "air");
    let mut os = Writer::new();
    m.serialize(&mut os);
    let mut m2 = NameIdMapping::new();
    let mut is = Reader::new(&os.buf);
    m2.de_serialize(&mut is).unwrap();
    assert_eq!(m2.get_name(CONTENT_AIR), Some("air".to_string()));

    // unsupported version
    let mut bad = Writer::new();
    bad.write_u8(7);
    let mut is = Reader::new(&bad.buf);
    assert!(m2.de_serialize(&mut is).is_err());
}

// ---------------- nodedef ----------------

#[test]
fn test_nodedef_builtin_ids() {
    let mgr = NodeDefManager::new();

    // mapgen_stone quirk: id 0 is NOT registered by the manager
    assert!(mgr.get_id("mapgen_stone").is_none());
    assert_eq!(mgr.get(0).name, "unknown");

    // builtin nodes
    assert_eq!(mgr.get(CONTENT_AIR).name, "air");
    assert!(mgr.get(CONTENT_AIR).light_propagates);
    assert_eq!(
        mgr.get_id("ignore"),
        Some(luanti_map::mapnode::CONTENT_IGNORE)
    );
    assert_eq!(mgr.get_name("air").name, "air");
    assert_eq!(mgr.get_name("nonexistent:node").name, "unknown");
}

#[test]
fn test_nodedef_register_and_lookup() {
    let mut mgr = NodeDefManager::new();
    let mut f = ContentFeatures::new();
    f.name = "default:stone".to_string();
    f.groups.insert("cracky".to_string(), 3);
    let id = mgr.set("default:stone", f);
    assert_ne!(id, luanti_map::mapnode::CONTENT_IGNORE);
    assert_eq!(mgr.get_id("default:stone"), Some(id));
    assert_eq!(mgr.get(id).get_group("cracky"), 3);

    // group lookup
    let mut ids = Vec::new();
    assert!(mgr.get_ids("group:cracky", &mut ids));
    assert_eq!(ids, vec![id]);

    // dummy allocation
    let dummy = mgr.allocate_dummy("default:dummy");
    assert_eq!(mgr.get_id("default:dummy"), Some(dummy));

    // remove: upstream only unlinks the name; the features entry keeps its
    // name until overwritten
    mgr.remove_node("default:dummy");
    assert_eq!(mgr.get_id("default:dummy"), None);
    assert_eq!(mgr.get(dummy).name, "default:dummy");
}

#[test]
fn test_nodedef_contentfeatures_roundtrip() {
    let mut f = ContentFeatures::new();
    f.name = "test:node".to_string();
    f.param_type = luanti_map::nodedef::CPT_LIGHT;
    f.param_type_2 = luanti_map::nodedef::CPT2_FACEDIR;
    f.light_propagates = true;
    f.liquid_type = luanti_map::nodedef::LIQUID_SOURCE;
    f.liquid_alternative_flowing = "test:node_flowing".to_string();
    f.liquid_alternative_source = "test:node".to_string();
    f.groups.insert("oddly_breakable_by_hand".to_string(), 2);
    f.node_box.type_ = NodeBoxType::Fixed;
    f.node_box.fixed.push(luanti_map::irr_math::Aabb3f::from_coords(
        -0.5, -0.5, -0.5, 0.5, 0.5, 0.5,
    ));

    let mut os = Writer::new();
    f.serialize(&mut os, 39);
    let mut f2 = ContentFeatures::new();
    let mut is = Reader::new(&os.buf);
    f2.de_serialize(&mut is, 39).unwrap();
    assert_eq!(f2.name, "test:node");
    assert_eq!(f2.param_type_2, luanti_map::nodedef::CPT2_FACEDIR);
    assert_eq!(f2.liquid_type, luanti_map::nodedef::LIQUID_SOURCE);
    assert_eq!(f2.node_box.type_, NodeBoxType::Fixed);
    assert_eq!(f2.node_box.fixed.len(), 1);
}

#[test]
fn test_nodebox_roundtrip() {
    let mut nb = NodeBox::new();
    nb.type_ = NodeBoxType::Connected;
    let (expected_top, _expected_sides) = {
        let c = nb.get_connected();
        c.connect_top
            .push(luanti_map::irr_math::Aabb3f::from_coords(0.0, 0.0, 0.0, 1.0, 1.0, 1.0));
        c.disconnected_sides.push(luanti_map::irr_math::Aabb3f::from_coords(
            -1.0, -1.0, -1.0, 0.0, 0.0, 0.0,
        ));
        (c.connect_top[0], c.disconnected_sides[0])
    };

    let mut os = Writer::new();
    nb.serialize(&mut os, 39);
    let mut nb2 = NodeBox::new();
    let mut is = Reader::new(&os.buf);
    nb2.de_serialize(&mut is).unwrap();
    assert_eq!(nb2.type_, NodeBoxType::Connected);
    let c2 = nb2.connected.as_ref().unwrap();
    assert_eq!(c2.connect_top.len(), 1);
    assert_eq!(c2.disconnected_sides.len(), 1);
    assert_eq!(c2.connect_top[0], expected_top);
}

// ---------------- pointabilities ----------------

#[test]
fn test_pointabilities() {
    let mut p = Pointabilities::default();
    p.nodes.insert("default:glass".to_string(), PointabilityType::PointableBlocking);
    p.node_groups
        .insert("tree".to_string(), PointabilityType::PointableNot);
    p.object_groups.insert("flesh".to_string(), PointabilityType::Pointable);

    let mut groups = ItemGroupList::new();
    groups.insert("tree".to_string(), 1);

    assert_eq!(
        p.match_node("default:glass", &groups),
        Some(PointabilityType::PointableBlocking)
    );
    assert_eq!(
        p.match_node("default:leaves", &groups),
        Some(PointabilityType::PointableNot)
    );
    assert_eq!(
        p.match_node("default:stone", &ItemGroupList::new()),
        None
    );
    assert_eq!(
        p.match_player(&groups),
        None // "flesh" not in groups
    );
    let mut flesh = ItemGroupList::new();
    flesh.insert("flesh".to_string(), 1);
    assert_eq!(p.match_player(&flesh), Some(PointabilityType::Pointable));

    // serialize round trip
    let mut os = Writer::new();
    p.serialize(&mut os);
    let mut p2 = Pointabilities::default();
    let mut is = Reader::new(&os.buf);
    p2.de_serialize(&mut is).unwrap();
    assert_eq!(p, p2);
}

#[test]
fn test_pointability_type_strings() {
    let mut os = Writer::new();
    Pointabilities::serialize_pointability_type(&mut os, PointabilityType::PointableBlocking);
    assert_eq!(os.buf[0], 2);
    // unknown types fall back to POINTABLE
    let mut bad = Writer::new();
    bad.write_u8(200);
    let mut is = Reader::new(&bad.buf);
    assert_eq!(
        Pointabilities::de_serialize_pointability_type(&mut is).unwrap(),
        PointabilityType::Pointable
    );
    assert_eq!(
        Pointabilities::to_string_pointability_type(PointabilityType::PointableNot),
        "false"
    );
}

// ---------------- sound_spec ----------------

#[test]
fn test_sound_spec() {
    let mut s = SoundSpec::new("default_dig_crumbly");
    s.gain = 0.5;
    s.pitch = 1.2;
    s.fade = 0.1;
    assert!(s.exists());
    assert!(!SoundSpec::default().exists());

    let mut os = Writer::new();
    s.serialize_simple(&mut os, 39);
    let mut s2 = SoundSpec::default();
    let mut is = Reader::new(&os.buf);
    s2.de_serialize_simple(&mut is, 39).unwrap();
    assert_eq!(s2.name, s.name);
    assert_eq!(s2.gain, s.gain);
    assert_eq!(s2.pitch, s.pitch);
    assert_eq!(s2.fade, s.fade);
}

// ---------------- itemgroup ----------------

#[test]
fn test_itemgroup() {
    let mut groups = ItemGroupList::new();
    assert_eq!(itemgroup_get(&groups, "cracky"), 0);
    groups.insert("cracky".to_string(), 3);
    assert_eq!(itemgroup_get(&groups, "cracky"), 3);
    groups.insert("crumbly".to_string(), -1);
    assert_eq!(itemgroup_get(&groups, "crumbly"), -1);
}

// ---------------- staticobject ----------------

#[test]
fn test_staticobject() {
    let obj = StaticObject::new(7, V3f::new(1.25, 2.5, -3.75), "payload".to_string());
    let mut os = Writer::new();
    obj.serialize(&mut os);
    let mut obj2 = StaticObject::default();
    let mut is = Reader::new(&os.buf);
    obj2.de_serialize(&mut is, 0).unwrap();
    assert_eq!(obj2.r#type, 7);
    assert_eq!(obj2.data, "payload");
    assert_eq!(obj2.pos, obj.pos);
}

#[test]
fn test_staticobject_list() {
    let mut list = StaticObjectList::default();
    list.insert(
        0,
        StaticObject::new(1, V3f::new(0.0, 0.0, 0.0), "stored".to_string()),
    );
    list.insert(
        5,
        StaticObject::new(2, V3f::new(10.0, 0.0, 0.0), "active".to_string()),
    );
    assert_eq!(list.size(), 2);
    assert_eq!(list.get_active_size(), 1);
    assert_eq!(list.get_stored_size(), 1);

    // serialize round trip
    let mut os = Writer::new();
    list.serialize(&mut os);
    let mut list2 = StaticObjectList::default();
    let mut is = Reader::new(&os.buf);
    list2.de_serialize(&mut is).unwrap();
    assert_eq!(list2.size(), 2);
    assert_eq!(list2.get_all_stored()[0].data, "stored");
    assert_eq!(list2.get_all_stored()[1].data, "active");

    // store active object
    assert!(list.store_active_object(5));
    assert_eq!(list.get_active_size(), 0);
    assert_eq!(list.get_stored_size(), 2);
    assert!(!list.store_active_object(5));

    list.remove(999); // not found, no-op
    list.clear();
    assert_eq!(list.size(), 0);
}
