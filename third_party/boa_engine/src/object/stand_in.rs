//! starfish: an object that stands for another one, which may change: what a page has of
//! the window of a frame, whose document is replaced by a navigation (HTML's `WindowProxy`).

use boa_gc::{Finalize, GcRefCell, Trace};

use super::internal_methods::{
    InternalMethodPropertyContext, InternalObjectMethods, ORDINARY_INTERNAL_METHODS,
};
use super::shape::slot::SlotAttributes;
use super::{JsData, JsObject, JsPrototype};
use crate::property::{PropertyDescriptor, PropertyKey};
use crate::{Context, JsResult, JsValue};

/// The object that a use of the stand-in goes to, for the realm that uses it.
type Pick = fn(&JsObject, &mut Context) -> JsResult<JsObject>;

#[derive(Trace, Finalize)]
struct StandIn {
    target: GcRefCell<Option<JsObject>>,
    #[unsafe_ignore_trace]
    pick: Pick,
}

impl JsObject {
    /// An object that stands for none yet. As the global `this` of a realm it is, to that
    /// realm, always its own global object; the others are sent where `pick` says.
    #[must_use]
    pub fn stand_in(pick: Pick) -> Self {
        let target = GcRefCell::new(None);
        Self::from_proto_and_data(None, StandIn { target, pick })
    }

    /// Is it one of [`JsObject::stand_in`]?
    #[must_use]
    pub fn is_stand_in(&self) -> bool {
        self.is::<StandIn>()
    }

    /// What it stands for now.
    #[must_use]
    pub fn stands_for(&self) -> Option<Self> {
        self.downcast_ref::<StandIn>()?.target.borrow().clone()
    }

    /// Let it stand for `target`.
    pub fn stand_for(&self, target: Self) {
        if let Some(s) = self.downcast_ref::<StandIn>() {
            *s.target.borrow_mut() = Some(target);
        }
    }
}

fn to(obj: &JsObject, context: &mut Context) -> JsResult<JsObject> {
    let realm = context.realm();
    if JsObject::equals(obj, realm.global_this()) {
        return Ok(realm.global_object().clone());
    }
    let pick = obj.downcast_ref::<StandIn>().map(|s| s.pick);
    pick.map_or_else(|| Ok(obj.clone()), |pick| pick(obj, context))
}

/// As [`to`], for a property: where it was found says nothing of this object's shape.
fn of(obj: &JsObject, context: &mut InternalMethodPropertyContext<'_>) -> JsResult<JsObject> {
    context.slot().attributes |= SlotAttributes::NOT_CACHEABLE;
    to(obj, context)
}

impl JsData for StandIn {
    fn internal_methods(&self) -> &'static InternalObjectMethods {
        static METHODS: InternalObjectMethods = InternalObjectMethods {
            __get_prototype_of__: get_prototype_of,
            __set_prototype_of__: set_prototype_of,
            __is_extensible__: is_extensible,
            __prevent_extensions__: prevent_extensions,
            __get_own_property__: get_own_property,
            __define_own_property__: define_own_property,
            __has_property__: has_property,
            __try_get__: try_get,
            __get__: get,
            __set__: set,
            __delete__: delete,
            __own_property_keys__: own_property_keys,
            ..ORDINARY_INTERNAL_METHODS
        };
        &METHODS
    }
}

fn get_prototype_of(obj: &JsObject, context: &mut Context) -> JsResult<JsPrototype> {
    to(obj, context)?.__get_prototype_of__(context)
}

fn set_prototype_of(obj: &JsObject, val: JsPrototype, context: &mut Context) -> JsResult<bool> {
    to(obj, context)?.__set_prototype_of__(val, context)
}

fn is_extensible(obj: &JsObject, context: &mut Context) -> JsResult<bool> {
    to(obj, context)?.__is_extensible__(context)
}

/// (Never: it could not hold for the next one.)
fn prevent_extensions(_: &JsObject, _: &mut Context) -> JsResult<bool> {
    Ok(false)
}

fn own_property_keys(obj: &JsObject, context: &mut Context) -> JsResult<Vec<PropertyKey>> {
    to(obj, context)?.__own_property_keys__(context)
}

// Each works with a slot of its own: the ordinary methods clear the mark `of` sets.

fn get_own_property(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<Option<PropertyDescriptor>> {
    let target = of(obj, context)?;
    target.__get_own_property__(key, &mut InternalMethodPropertyContext::new(context))
}

fn define_own_property(
    obj: &JsObject,
    key: &PropertyKey,
    desc: PropertyDescriptor,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    let target = of(obj, context)?;
    target.__define_own_property__(key, desc, &mut InternalMethodPropertyContext::new(context))
}

fn has_property(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    let target = of(obj, context)?;
    target.__has_property__(key, &mut InternalMethodPropertyContext::new(context))
}

fn try_get(
    obj: &JsObject,
    key: &PropertyKey,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<Option<JsValue>> {
    let target = of(obj, context)?;
    target.__try_get__(key, receiver, &mut InternalMethodPropertyContext::new(context))
}

fn get(
    obj: &JsObject,
    key: &PropertyKey,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<JsValue> {
    let target = of(obj, context)?;
    target.__get__(key, receiver, &mut InternalMethodPropertyContext::new(context))
}

fn set(
    obj: &JsObject,
    key: PropertyKey,
    value: JsValue,
    receiver: JsValue,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    let target = of(obj, context)?;
    target.__set__(key, value, receiver, &mut InternalMethodPropertyContext::new(context))
}

fn delete(
    obj: &JsObject,
    key: &PropertyKey,
    context: &mut InternalMethodPropertyContext<'_>,
) -> JsResult<bool> {
    let target = of(obj, context)?;
    target.__delete__(key, &mut InternalMethodPropertyContext::new(context))
}
