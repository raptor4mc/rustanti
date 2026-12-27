//! ActiveObjectMgr (upstream: `src/activeobjectmgr.h` generic template and
//! `src/server/activeobjectmgr.{h}` server specialization).
//!
//! Upstream stores a `ModifySafeMap<u16, std::unique_ptr<T>>`; here objects
//! are shared via `Rc<RefCell<T>>` so callbacks (attachments, script hooks)
//! can reach other objects. The upstream k-d-tree spatial index
//! (`util/k_d_tree.h`) is replaced by a linear scan — identical results for
//! `getObjectsInsideRadius`/`getObjectsInArea`, different traversal order.

// Luanti
// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010-2018 nerzhul, Loic BLOT <loic.blot@unix-experience.fr>

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::irr_math::{Aabb3f, V3f};
use crate::activeobject::ActiveObject;

/// Callback type used by the server specialization's `forEach`-style loops
/// (upstream passes the same signature inline).
pub type SaoForEachCb<'a> =
    &'a mut dyn FnMut(u16, &Rc<RefCell<dyn crate::serveractiveobject::ServerActiveObject>>) -> bool;

/// Generic `ActiveObjectMgr<T>` (upstream: `src/activeobjectmgr.h`).
pub struct ActiveObjectMgr<T: ?Sized> {
    // Note that this is ordered to fix #10985 (upstream ModifySafeMap).
    m_active_objects: HashMap<u16, Rc<RefCell<T>>>,
    /// try to reuse id's as late as possible (upstream thread_local
    /// `last_used_id`; scoped per-manager here)
    last_used_id: u16,
}

impl<T: ?Sized> Default for ActiveObjectMgr<T> {
    fn default() -> Self {
        ActiveObjectMgr {
            m_active_objects: HashMap::new(),
            last_used_id: 0,
        }
    }
}

impl<T: ?Sized> ActiveObjectMgr<T> {
    /// `getActiveObject`
    /// Test-only: insert an object with a fixed id (mirrors upstream tests
    /// that poke `getActiveObjects()` directly).
    #[doc(hidden)]
    pub fn insert_object_for_unittest(&mut self, id: u16, obj: Rc<RefCell<T>>) {
        self.m_active_objects.insert(id, obj);
    }

    pub fn get_active_object_rc(&self, id: u16) -> Option<Rc<RefCell<T>>> {
        self.m_active_objects.get(&id).cloned()
    }

    /// `getActiveObject` — unique borrow via RefCell.
    pub fn with_active_object(&mut self, id: u16, f: &mut dyn FnMut(&mut T)) -> bool {
        match self.m_active_objects.get(&id) {
            Some(rc) => {
                let mut obj = rc.borrow_mut();
                f(&mut *obj);
                true
            }
            None => false,
        }
    }

    /// `getFreeId` — try to reuse id's as late as possible
    pub fn get_free_id(&mut self) -> u16 {
        let startid = self.last_used_id;
        loop {
            self.last_used_id = self.last_used_id.wrapping_add(1);
            if self.is_free_id(self.last_used_id) {
                return self.last_used_id;
            }
            if self.last_used_id == startid {
                return 0;
            }
        }
    }

    /// `isFreeId`
    pub fn is_free_id(&self, id: u16) -> bool {
        id != 0 && !self.m_active_objects.contains_key(&id)
    }

    /// Number of live objects.
    pub fn len(&self) -> usize {
        self.m_active_objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.m_active_objects.is_empty()
    }

    pub fn ids(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self.m_active_objects.keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// `removeObject` (plain removal; no callbacks)
    pub fn remove_object(&mut self, id: u16) {
        self.m_active_objects.remove(&id);
    }

    /// `clear` — on_destruct could add new objects so this has to be a loop.
    /// The caller supplies the removal routine (upstream: virtual
    /// `removeObject` of the derived class).
    pub fn clear_with(&mut self, mut remove_object: impl FnMut(&mut Self, u16)) {
        loop {
            let first = self.m_active_objects.keys().copied().min();
            match first {
                Some(id) => remove_object(self, id),
                None => break,
            }
        }
    }
}

impl<T: ActiveObject> ActiveObjectMgr<T> {
    /// `registerObject`
    pub fn register_object(&mut self, mut obj: T) -> bool {
        let mut id = obj.get_id();
        if id != 0 && self.m_active_objects.contains_key(&id) {
            return false;
        }

        if id == 0 {
            id = self.get_free_id();
            obj.set_id(id);
        }

        self.m_active_objects.insert(id, Rc::new(RefCell::new(obj)));
        true
    }

    /// `step`
    pub fn step(&mut self, f: &mut dyn FnMut(&mut T)) {
        for id in self.ids() {
            if let Some(rc) = self.m_active_objects.get(&id) {
                let mut obj = rc.borrow_mut();
                f(&mut *obj);
            }
        }
    }
}

impl ActiveObjectMgr<dyn crate::serveractiveobject::ServerActiveObject> {
    /// `server::ActiveObjectMgr::registerObject`
    pub fn register_sao(
        &mut self,
        obj: Rc<RefCell<dyn crate::serveractiveobject::ServerActiveObject>>,
    ) -> bool {
        let id = obj.borrow().get_id();
        let final_id = if id == 0 {
            let new_id = self.get_free_id();
            if new_id == 0 {
                // no free id available
                return false;
            }
            obj.borrow_mut().set_id(new_id);
            new_id
        } else if !self.is_free_id(id) {
            // id is not free
            return false;
        } else {
            id
        };
        self.m_active_objects.insert(final_id, obj);
        true
    }

    /// `server::ActiveObjectMgr::clearIf` — if cb returns true, the obj will
    /// be deleted. Note: unlike upstream, the callback receives the object
    /// id so it can look the object up again via `get_active_object_rc`.
    #[allow(clippy::type_complexity)] // mirrors the upstream inline signature
    pub fn clear_if(
        &mut self,
        cb: SaoForEachCb,
    ) {
        for id in self.ids() {
            let Some(rc) = self.m_active_objects.get(&id).cloned() else {
                continue;
            };
            if cb(id, &rc) {
                self.m_active_objects.remove(&id);
            }
        }
    }

    /// `server::ActiveObjectMgr::step`
    pub fn step_sao(&mut self, f: &mut dyn FnMut(&mut dyn crate::serveractiveobject::ServerActiveObject)) {
        for id in self.ids() {
            if let Some(rc) = self.m_active_objects.get(&id).cloned() {
                let mut obj = rc.borrow_mut();
                f(&mut *obj);
            }
        }
    }

    /// `server::ActiveObjectMgr::invalidateActiveObjectObserverCaches`
    pub fn invalidate_active_object_observer_caches(&mut self) {
        for id in self.ids() {
            if let Some(rc) = self.m_active_objects.get(&id) {
                rc.borrow_mut().invalidate_effective_observers();
            }
        }
    }

    /// `server::ActiveObjectMgr::updateObjectPos` — upstream only updates
    /// the spatial index here (the SAO already stored the new position);
    /// with a linear index there is nothing to do.
    pub fn update_object_pos(&mut self, _id: u16, _pos: V3f) {}

    /// `server::ActiveObjectMgr::getObjectsInsideRadius`
    #[allow(clippy::type_complexity)] // mirrors the upstream inline signature
    pub fn get_objects_inside_radius(
        &mut self,
        pos: V3f,
        radius: f32,
        result: &mut Vec<Rc<RefCell<dyn crate::serveractiveobject::ServerActiveObject>>>,
        include_obj_cb: &mut dyn FnMut(&mut dyn crate::serveractiveobject::ServerActiveObject) -> bool,
    ) {
        for id in self.ids() {
            let Some(rc) = self.m_active_objects.get(&id).cloned() else {
                continue;
            };
            let mut obj = rc.borrow_mut();
            let d = obj.get_base_position().get_distance_from(&pos);
            if d <= radius && include_obj_cb(&mut *obj) {
                result.push(rc.clone());
            }
        }
    }

    /// `server::ActiveObjectMgr::getObjectsInArea`
    pub fn get_objects_in_area(
        &mut self,
        box_: &Aabb3f,
        result: &mut Vec<Rc<RefCell<dyn crate::serveractiveobject::ServerActiveObject>>>,
        include_obj_cb: &mut dyn FnMut(&mut dyn crate::serveractiveobject::ServerActiveObject) -> bool,
    ) {
        for id in self.ids() {
            let Some(rc) = self.m_active_objects.get(&id).cloned() else {
                continue;
            };
            let mut obj = rc.borrow_mut();
            let pos = obj.get_base_position();
            if pos.x >= box_.min_edge.x
                && pos.x <= box_.max_edge.x
                && pos.y >= box_.min_edge.y
                && pos.y <= box_.max_edge.y
                && pos.z >= box_.min_edge.z
                && pos.z <= box_.max_edge.z
                && include_obj_cb(&mut *obj)
            {
                result.push(rc.clone());
            }
        }
    }

    /// `server::ActiveObjectMgr::getAddedActiveObjectsAroundPos`
    #[allow(clippy::type_complexity)] // mirrors the upstream inline signature
    #[allow(clippy::too_many_arguments)] // upstream parameter list
    pub fn get_added_active_objects_around_pos(
        &mut self,
        player_pos: V3f,
        player_name: &str,
        radius: f32,
        player_radius: f32,
        current_objects: &std::collections::HashSet<u16>,
        added_objects: &mut Vec<u16>,
        env: &mut dyn crate::serveractiveobject::SaoEnvApi,
    ) {
        /*
            Go through the object list,
            - discard removed/deactivated objects,
            - discard objects that are too far away,
            - discard objects that are found in current_objects,
            - discard objects that are not observed by the player.
            - add remaining objects to added_objects
        */
        for id in self.ids() {
            let Some(rc) = self.m_active_objects.get(&id).cloned() else {
                continue;
            };
            let mut obj = rc.borrow_mut();

            if obj.common().is_gone() {
                continue;
            }

            let distance_f = obj.get_base_position().get_distance_from(&player_pos);
            if obj.get_type() == crate::activeobject::ActiveObjectType::Player {
                // Discard if too far
                if distance_f > player_radius && player_radius != 0.0 {
                    continue;
                }
            } else if distance_f > radius {
                continue;
            }

            if !obj.is_effectively_observed_by(player_name, env) {
                continue;
            }

            // Discard if already on current_objects
            if current_objects.contains(&id) {
                continue;
            }
            // Add to added_objects
            added_objects.push(id);
        }
    }
}
