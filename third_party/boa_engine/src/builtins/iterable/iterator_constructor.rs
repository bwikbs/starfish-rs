//! Boa's implementation of the ECMAScript `Iterator` constructor.
//!
//! The `Iterator` constructor is designed to be subclassed. It may be used as the
//! value of an extends clause of a class definition.
//!
//! More information:
//!  - [ECMAScript reference][spec]
//!
//! [spec]: https://tc39.es/ecma262/#sec-iterator-constructor

use std::collections::VecDeque;

use crate::{
    Context, JsArgs, JsData, JsResult, JsString, JsValue,
    builtins::{
        BuiltInBuilder, BuiltInConstructor, BuiltInObject, IntrinsicObject,
        iterable::{
            IteratorHint, IteratorRecord, get_iterator_flattenable,
            iterator_helper::{self, IterableRecord, Zip, ZipMode, close_all},
        },
        options::get_options_object,
        object::OrdinaryObject,
    },
    context::intrinsics::{Intrinsics, StandardConstructor, StandardConstructors},
    error::JsNativeError,
    js_error, js_string,
    object::{JsFunction, JsObject, PROTOTYPE, internal_methods::get_prototype_from_constructor},
    property::{Attribute, PropertyKey},
    realm::Realm,
    string::StaticJsStrings,
    symbol::JsSymbol,
};
use boa_gc::{Finalize, Trace};

use super::{iterator_helper::IteratorHelper, wrap_for_valid_iterator::WrapForValidIterator};

/// The `Iterator` constructor.
///
/// More information:
///  - [ECMAScript reference][spec]
///
/// [spec]: https://tc39.es/ecma262/#sec-iterator-constructor
#[derive(Debug, Clone, Trace, Finalize, JsData)]
pub(crate) struct IteratorConstructor;

impl IntrinsicObject for IteratorConstructor {
    fn init(realm: &Realm) {
        let iterator_prototype = realm.intrinsics().constructors().iterator().prototype();
        BuiltInBuilder::from_standard_constructor::<Self>(realm)
            .inherits(Some(iterator_prototype.clone()))
            // Static methods
            .static_method(Self::from, js_string!("from"), 1)
            .static_method(Self::concat, js_string!("concat"), 0)
            .static_method(Self::zip, js_string!("zip"), 1) // starfish
            .static_method(Self::zip_keyed, js_string!("zipKeyed"), 1)
            .static_property(PROTOTYPE, iterator_prototype, Attribute::empty())
            .build_without_prototype();
    }

    fn get(intrinsics: &Intrinsics) -> JsObject {
        intrinsics.constructors().iterator().constructor()
    }
}

impl BuiltInObject for IteratorConstructor {
    const NAME: JsString = StaticJsStrings::ITERATOR;
}

impl BuiltInConstructor for IteratorConstructor {
    const PROTOTYPE_STORAGE_SLOTS: usize = 0;
    const CONSTRUCTOR_STORAGE_SLOTS: usize = 5;
    const CONSTRUCTOR_ARGUMENTS: usize = 0;
    const STANDARD_CONSTRUCTOR: fn(&StandardConstructors) -> &StandardConstructor =
        StandardConstructors::iterator;

    /// `Iterator ( )`
    ///
    /// More information:
    ///  - [ECMAScript reference][spec]
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-iterator
    fn constructor(
        new_target: &JsValue,
        _args: &[JsValue],
        context: &mut Context,
    ) -> JsResult<JsValue> {
        // 1. If NewTarget is undefined or the active function object, throw a TypeError exception.
        if new_target.is_undefined()
            || new_target
                == &context
                    .active_function_object()
                    .unwrap_or_else(|| context.intrinsics().constructors().iterator().constructor())
                    .into()
        {
            return Err(JsNativeError::typ()
                .with_message(if new_target.is_undefined() {
                    "Iterator constructor requires 'new'"
                } else {
                    "Abstract class Iterator not directly constructable"
                })
                .into());
        }

        // 2. Return ? OrdinaryCreateFromConstructor(NewTarget, "%Iterator.prototype%").
        let prototype =
            get_prototype_from_constructor(new_target, StandardConstructors::iterator, context)?;

        // Create an ordinary object (Iterator instances have no internal data slots).
        Ok(JsObject::from_proto_and_data_with_shared_shape(
            context.root_shape(),
            prototype,
            OrdinaryObject,
        )
        .upcast()
        .into())
    }
}

impl IteratorConstructor {
    /// `Iterator.from ( O )`
    ///
    /// More information:
    ///  - [ECMAScript reference][spec]
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-iterator.from
    fn from(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let o = args.get_or_undefined(0);

        // 1. Let iteratorRecord be ? GetIteratorFlattenable(O, iterate-strings).
        let iterator_record = get_iterator_flattenable(o, true, context)?;

        // 2. Let hasInstance be ? OrdinaryHasInstance(%Iterator%, iteratorRecord.[[Iterator]]).
        let iterator_constructor = context.intrinsics().constructors().iterator().constructor();
        let has_instance = JsValue::ordinary_has_instance(
            &iterator_constructor.clone().into(),
            &iterator_record.iterator().clone().into(),
            context,
        )?;

        // 3. If hasInstance is true, then
        if has_instance {
            // a. Return iteratorRecord.[[Iterator]].
            return Ok(iterator_record.iterator().clone().into());
        }

        // 4. Let wrapper be OrdinaryObjectCreate(%WrapForValidIteratorPrototype%, « [[Iterated]] »).
        // 5. Set wrapper.[[Iterated]] to iteratorRecord.
        // 6. Return wrapper.
        let wrapper = JsObject::from_proto_and_data_with_shared_shape(
            context.root_shape(),
            context
                .intrinsics()
                .objects()
                .iterator_prototypes()
                .wrap_for_valid_iterator(),
            WrapForValidIterator {
                iterated: iterator_record,
            },
        );

        Ok(wrapper.into())
    }

    /// `Iterator.concat ( ...items )`
    ///
    /// More information:
    ///  - [ECMAScript reference][spec]
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-iterator.concat
    fn concat(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        // 1. Let iterables be a new empty List.
        let mut iterables = VecDeque::with_capacity(args.len());

        // 2. For each element item of items, do
        for item in args {
            // a. If item is not an Object, throw a TypeError exception.
            let Some(item) = item.as_object() else {
                return Err(js_error!(TypeError: "Iterator.concat requires iterable objects"));
            };

            // b. Let method be ? GetMethod(item, %Symbol.iterator%).
            // c. If method is undefined, throw a TypeError exception.
            let method = item.get_method(JsSymbol::iterator(), context)?.ok_or_else(
                || js_error!(TypeError: "Iterator.concat requires objects with @@iterator"),
            )?;

            // d. Append the Record { [[OpenMethod]]: method, [[Iterable]]: item } to iterables.
            iterables.push_back(IterableRecord {
                iterable: item,
                open_method: JsFunction::from_object_unchecked(method),
            });
        }

        // 3. Let closure be a new Abstract Closure with no parameters that captures iterables
        //    and performs the following steps when called:
        //    (implemented via IteratorHelperOp::Concat in execute_next)
        // 4-5. Let result be CreateIteratorFromClosure(closure, "Iterator Helper", ...)
        //      with [[UnderlyingIterators]] set to a new empty List.
        let helper = IteratorHelper::create(iterator_helper::Concat::new(iterables), context);

        // 6. Return result.
        Ok(helper.into())
    }

    /// starfish: `Iterator.zip ( iterables [ , options ] )`
    ///
    /// More information:
    ///  - [ECMAScript reference][spec]
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-iterator.zip
    fn zip(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let iterables = args.get_or_undefined(0);
        if !iterables.is_object() {
            return Err(js_error!(TypeError: "Iterator.zip requires an iterable object"));
        }
        let (mode, padding_option) = zip_options(args, context)?;

        let mut iters = Vec::new();
        let mut input = iterables.get_iterator(IteratorHint::Sync, context)?;
        loop {
            let next = match input.step_value(context) {
                Ok(Some(next)) => next,
                Ok(None) => break,
                Err(err) => return close_all(&iters, Err(err), context),
            };
            match get_iterator_flattenable(&next, false, context) {
                Ok(iter) => iters.push(Some(iter)),
                Err(err) => {
                    let result = close_all(&iters, Err(err), context);
                    return input.close(result, context);
                }
            }
        }

        let padding = match padding_option {
            None => vec![JsValue::undefined(); iters.len()],
            Some(option) => match zip_padding(&option.into(), iters.len(), context) {
                Ok(padding) => padding,
                Err(err) => return close_all(&iters, Err(err), context),
            },
        };
        let zip = Zip { iters, mode, padding, keys: None };
        Ok(IteratorHelper::create(zip.into_coroutine(), context).into())
    }

    /// starfish: `Iterator.zipKeyed ( iterables [ , options ] )`
    ///
    /// More information:
    ///  - [ECMAScript reference][spec]
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-iterator.zipkeyed
    fn zip_keyed(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
        let Some(iterables) = args.get_or_undefined(0).as_object() else {
            return Err(js_error!(TypeError: "Iterator.zipKeyed requires an object"));
        };
        let (mode, padding_option) = zip_options(args, context)?;

        let mut iters = Vec::new();
        let mut keys = Vec::new();
        for key in iterables.__own_property_keys__(context)? {
            let iter = keyed_iterator(&iterables, &key, context);
            match iter {
                Ok(None) => {}
                Ok(iter) => {
                    iters.push(iter);
                    keys.push(key);
                }
                Err(err) => return close_all(&iters, Err(err), context),
            }
        }

        let mut padding = vec![JsValue::undefined(); keys.len()];
        if let Some(option) = padding_option {
            for (key, value) in keys.iter().zip(&mut padding) {
                match option.get(key.clone(), context) {
                    Ok(v) => *value = v,
                    Err(err) => return close_all(&iters, Err(err), context),
                }
            }
        }
        let zip = Zip { iters, mode, padding, keys: Some(keys) };
        Ok(IteratorHelper::create(zip.into_coroutine(), context).into())
    }
}

/// The options `mode` and, for "longest", `padding` of `Iterator.zip` and `zipKeyed`.
fn zip_options(args: &[JsValue], context: &mut Context) -> JsResult<(ZipMode, Option<JsObject>)> {
    let options = get_options_object(args.get_or_undefined(1))?;
    let mode = options.get(js_string!("mode"), context)?;
    let is = |name: &str| mode.as_string().is_some_and(|mode| mode == name);
    let mode = if mode.is_undefined() || is("shortest") {
        ZipMode::Shortest
    } else if is("longest") {
        ZipMode::Longest
    } else if is("strict") {
        ZipMode::Strict
    } else {
        return Err(js_error!(TypeError: "the mode must be \"shortest\", \"longest\" or \"strict\""));
    };
    if mode != ZipMode::Longest {
        return Ok((mode, None));
    }
    let padding = options.get(js_string!("padding"), context)?;
    if !padding.is_undefined() && !padding.is_object() {
        return Err(js_error!(TypeError: "the padding must be an object"));
    }
    Ok((mode, padding.as_object()))
}

/// The first `count` values of `option`, and `undefined` where it has no more.
fn zip_padding(option: &JsValue, count: usize, context: &mut Context) -> JsResult<Vec<JsValue>> {
    let mut iter = option.get_iterator(IteratorHint::Sync, context)?;
    let mut padding = Vec::with_capacity(count);
    while padding.len() < count {
        let Some(value) = iter.step_value(context)? else {
            padding.resize(count, JsValue::undefined());
            return Ok(padding);
        };
        padding.push(value);
    }
    iter.close(Ok(JsValue::undefined()), context)?;
    Ok(padding)
}

/// The iterator of the value of `key`, if that is enumerable and not `undefined`.
fn keyed_iterator(
    iterables: &JsObject,
    key: &PropertyKey,
    context: &mut Context,
) -> JsResult<Option<IteratorRecord>> {
    let desc = iterables.__get_own_property__(key, &mut context.into())?;
    if !desc.is_some_and(|desc| desc.expect_enumerable()) {
        return Ok(None);
    }
    let value = iterables.get(key.clone(), context)?;
    if value.is_undefined() {
        return Ok(None);
    }
    get_iterator_flattenable(&value, false, context).map(Some)
}
