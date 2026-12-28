//! starfish: `Iterator.zip` and `Iterator.zipKeyed`, which Boa does not have (E176).

use std::cell::Cell;

use boa_gc::{Finalize, Trace};

use crate::{
    Context, JsObject, JsResult, JsValue,
    builtins::{Array, iterable::IteratorRecord},
    js_error,
    native_function::{CoroutineBranch, CoroutineState, NativeCoroutine},
    property::PropertyKey,
    vm::CompletionRecord,
};

#[derive(Trace, Finalize, Clone, Copy, PartialEq, Eq)]
#[boa_gc(empty_trace)]
pub(crate) enum ZipMode {
    Shortest,
    Longest,
    Strict,
}

/// `IteratorZip ( iters, mode, padding, finishResults )`
///
/// More information:
///  - [ECMAScript reference][spec]
///
/// [spec]: https://tc39.es/ecma262/#sec-iteratorzip
#[derive(Trace, Finalize)]
pub(crate) struct Zip {
    /// `None` for one that has ended; the others are the `openIters`.
    pub(crate) iters: Vec<Option<IteratorRecord>>,
    pub(crate) mode: ZipMode,
    pub(crate) padding: Vec<JsValue>,
    /// The names of the results for `zipKeyed`.
    #[unsafe_ignore_trace] // no object is in them
    pub(crate) keys: Option<Vec<PropertyKey>>,
}

/// `IteratorCloseAll ( iters, completion )`: from the last to the first.
pub(crate) fn close_all(
    iters: &[Option<IteratorRecord>],
    completion: JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<JsValue> {
    let open = iters.iter().rev().flatten();
    open.fold(completion, |completion, iter| {
        iter.close(completion, context)
    })
}

impl Zip {
    pub(crate) fn into_coroutine(self) -> NativeCoroutine {
        NativeCoroutine::from_copy_closure_with_captures(
            |completion, state, context| {
                // It has ended if it is not put back.
                let Some(mut zip) = state.take() else {
                    return CoroutineState::Break(Ok(()));
                };
                let completion = match completion {
                    CompletionRecord::Normal(_) => None,
                    CompletionRecord::Return(value) => Some(Ok(value)),
                    CompletionRecord::Throw(err) => Some(Err(err)),
                };
                if let Some(completion) = completion {
                    close_all(&zip.iters, completion, context).branch()?;
                    return CoroutineState::Break(Ok(()));
                }
                match zip.next(context).branch()? {
                    Some(value) => {
                        state.set(Some(zip));
                        CoroutineState::Continue(value)
                    }
                    None => CoroutineState::Break(Ok(())),
                }
            },
            Cell::new(Some(self)),
        )
    }

    fn next(&mut self, context: &mut Context) -> JsResult<Option<JsValue>> {
        if self.iters.is_empty() {
            return Ok(None);
        }
        let mut results = Vec::with_capacity(self.iters.len());
        for i in 0..self.iters.len() {
            let value = match &mut self.iters[i] {
                None => None,
                Some(iter) => match iter.step_value(context) {
                    Ok(Some(value)) => Some(value),
                    end => {
                        self.iters[i] = None;
                        if let Err(err) = end {
                            close_all(&self.iters, Err(err), context)?;
                        }
                        match self.mode {
                            ZipMode::Shortest => {
                                close_all(&self.iters, Ok(JsValue::undefined()), context)?;
                                return Ok(None);
                            }
                            ZipMode::Strict => return self.all_end(i, context).map(|()| None),
                            ZipMode::Longest if self.iters.iter().all(Option::is_none) => {
                                return Ok(None);
                            }
                            ZipMode::Longest => None,
                        }
                    }
                },
            };
            results.push(value.unwrap_or_else(|| self.padding[i].clone()));
        }
        let Some(keys) = &self.keys else {
            return Ok(Some(Array::create_array_from_list(results, context).into()));
        };
        let object = JsObject::with_null_proto();
        for (key, value) in keys.iter().zip(results) {
            object.create_data_property_or_throw(key.clone(), value, context)?;
        }
        Ok(Some(object.into()))
    }

    /// In the mode "strict" the one at `i` has ended: so must all others, and `i` is the first.
    fn all_end(&mut self, i: usize, context: &mut Context) -> JsResult<()> {
        let mut uneven = i != 0;
        for k in 1..self.iters.len() {
            if uneven {
                break;
            }
            let Some(iter) = &mut self.iters[k] else {
                continue;
            };
            match iter.step(context) {
                Ok(false) => uneven = true,
                end => {
                    self.iters[k] = None;
                    if let Err(err) = end {
                        close_all(&self.iters, Err(err), context)?;
                    }
                }
            }
        }
        if uneven {
            let error =
                js_error!(TypeError: "Iterator.zip: the iterators are not of the same length");
            close_all(&self.iters, Err(error), context)?;
        }
        Ok(())
    }
}
