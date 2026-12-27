//! Legacy node definitions (upstream: src/content_mapnode.{h,cpp}).

use crate::mapnode::{MapNode, ContentT, CONTENT_AIR, CONTENT_IGNORE};
use crate::nameidmapping::NameIdMapping;

/*
    Legacy node content type IDs
    Ranges:
    0x000...0x07f (0...127): param2 is fully usable
    126 and 127 are reserved (CONTENT_AIR and CONTENT_IGNORE).
    0x800...0xfff (2048...4095): higher 4 bits of param2 are not usable
*/
pub const CONTENT_STONE: ContentT = 0;
pub const CONTENT_WATER: ContentT = 2;
pub const CONTENT_TORCH: ContentT = 3;
pub const CONTENT_WATERSOURCE: ContentT = 9;
pub const CONTENT_SIGN_WALL: ContentT = 14;
pub const CONTENT_CHEST: ContentT = 15;
pub const CONTENT_FURNACE: ContentT = 16;
pub const CONTENT_LOCKABLE_CHEST: ContentT = 17;
pub const CONTENT_FENCE: ContentT = 21;
pub const CONTENT_RAIL: ContentT = 30;
pub const CONTENT_LADDER: ContentT = 31;
pub const CONTENT_LAVA: ContentT = 32;
pub const CONTENT_LAVASOURCE: ContentT = 33;
pub const CONTENT_GRASS: ContentT = 0x800; //1
pub const CONTENT_TREE: ContentT = 0x801; //4
pub const CONTENT_LEAVES: ContentT = 0x802; //5
pub const CONTENT_GRASS_FOOTSTEPS: ContentT = 0x803; //6
pub const CONTENT_MESE: ContentT = 0x804; //7
pub const CONTENT_MUD: ContentT = 0x805; //8
pub const CONTENT_CLOUD: ContentT = 0x806; //10
pub const CONTENT_COALSTONE: ContentT = 0x807; //11
pub const CONTENT_WOOD: ContentT = 0x808; //12
pub const CONTENT_SAND: ContentT = 0x809; //13
pub const CONTENT_COBBLE: ContentT = 0x80a; //18
pub const CONTENT_STEEL: ContentT = 0x80b; //19
pub const CONTENT_GLASS: ContentT = 0x80c; //20
pub const CONTENT_MOSSYCOBBLE: ContentT = 0x80d; //22
pub const CONTENT_GRAVEL: ContentT = 0x80e; //23
pub const CONTENT_SANDSTONE: ContentT = 0x80f; //24
pub const CONTENT_CACTUS: ContentT = 0x810; //25
pub const CONTENT_BRICK: ContentT = 0x811; //26
pub const CONTENT_CLAY: ContentT = 0x812; //27
pub const CONTENT_PAPYRUS: ContentT = 0x813; //28
pub const CONTENT_BOOKSHELF: ContentT = 0x814; //29
pub const CONTENT_JUNGLETREE: ContentT = 0x815;
pub const CONTENT_JUNGLEGRASS: ContentT = 0x816;
pub const CONTENT_NC: ContentT = 0x817;
pub const CONTENT_NC_RB: ContentT = 0x818;
pub const CONTENT_APPLE: ContentT = 0x819;
pub const CONTENT_SAPLING: ContentT = 0x820;

/*
    A conversion table for backwards compatibility.
    Maps <=v19 content types to current ones.
    Should never be touched.
*/
pub const TRANS_TABLE_19: [(ContentT, ContentT); 21] = [
    (CONTENT_GRASS, 1),
    (CONTENT_TREE, 4),
    (CONTENT_LEAVES, 5),
    (CONTENT_GRASS_FOOTSTEPS, 6),
    (CONTENT_MESE, 7),
    (CONTENT_MUD, 8),
    (CONTENT_CLOUD, 10),
    (CONTENT_COALSTONE, 11),
    (CONTENT_WOOD, 12),
    (CONTENT_SAND, 13),
    (CONTENT_COBBLE, 18),
    (CONTENT_STEEL, 19),
    (CONTENT_GLASS, 20),
    (CONTENT_MOSSYCOBBLE, 22),
    (CONTENT_GRAVEL, 23),
    (CONTENT_SANDSTONE, 24),
    (CONTENT_CACTUS, 25),
    (CONTENT_BRICK, 26),
    (CONTENT_CLAY, 27),
    (CONTENT_PAPYRUS, 28),
    (CONTENT_BOOKSHELF, 29),
];

pub fn mapnode_translate_to_internal(n_from: MapNode, version: u8) -> MapNode {
    let mut result = n_from;
    if version <= 19 {
        let c_from = n_from.get_content();
        for (legacy, current) in TRANS_TABLE_19 {
            if current == c_from {
                result.set_content(legacy);
                break;
            }
        }
    }
    result
}

pub fn content_mapnode_get_name_id_mapping(nimap: &mut NameIdMapping) {
    nimap.set(0, "default:stone");
    nimap.set(2, "default:water_flowing");
    nimap.set(3, "default:torch");
    nimap.set(9, "default:water_source");
    nimap.set(14, "default:sign_wall");
    nimap.set(15, "default:chest");
    nimap.set(16, "default:furnace");
    nimap.set(17, "default:chest_locked");
    nimap.set(21, "default:fence_wood");
    nimap.set(30, "default:rail");
    nimap.set(31, "default:ladder");
    nimap.set(32, "default:lava_flowing");
    nimap.set(33, "default:lava_source");
    nimap.set(0x800, "default:dirt_with_grass");
    nimap.set(0x801, "default:tree");
    nimap.set(0x802, "default:leaves");
    nimap.set(0x803, "default:dirt_with_grass_footsteps");
    nimap.set(0x804, "default:mese");
    nimap.set(0x805, "default:dirt");
    nimap.set(0x806, "default:cloud");
    nimap.set(0x807, "default:coalstone");
    nimap.set(0x808, "default:wood");
    nimap.set(0x809, "default:sand");
    nimap.set(0x80a, "default:cobble");
    nimap.set(0x80b, "default:steelblock");
    nimap.set(0x80c, "default:glass");
    nimap.set(0x80d, "default:mossycobble");
    nimap.set(0x80e, "default:gravel");
    nimap.set(0x80f, "default:sandstone");
    nimap.set(0x810, "default:cactus");
    nimap.set(0x811, "default:brick");
    nimap.set(0x812, "default:clay");
    nimap.set(0x813, "default:papyrus");
    nimap.set(0x814, "default:bookshelf");
    nimap.set(0x815, "default:jungletree");
    nimap.set(0x816, "default:junglegrass");
    nimap.set(0x817, "default:nyancat");
    nimap.set(0x818, "default:nyancat_rainbow");
    nimap.set(0x819, "default:apple");
    nimap.set(0x820, "default:sapling");
    // Static types
    nimap.set(CONTENT_IGNORE, "ignore");
    nimap.set(CONTENT_AIR, "air");
}
