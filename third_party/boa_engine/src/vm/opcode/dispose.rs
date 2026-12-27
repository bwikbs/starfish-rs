//! starfish: what `using` and `await using` compile to.

use super::{IndexOperand, RegisterOperand};
use crate::{
    Context, JsExpect, JsObject, JsResult, JsValue,
    builtins::disposable::{DisposeCapability, suppress},
    vm::opcode::Operation,
};

fn capability(stack: RegisterOperand, context: &Context) -> JsResult<JsObject> {
    let stack = context.vm.get_register(stack.into()).as_object();
    Ok(stack.js_expect("must be a dispose capability")?)
}

fn get_error(
    has_error: RegisterOperand,
    error: RegisterOperand,
    context: &Context,
) -> Option<JsValue> {
    let has_error = context.vm.get_register(has_error.into()).to_boolean();
    has_error.then(|| context.vm.get_register(error.into()).clone())
}

fn set_error(
    has_error: RegisterOperand,
    error: RegisterOperand,
    value: Option<JsValue>,
    context: &mut Context,
) {
    if let Some(value) = value {
        context.vm.set_register(has_error.into(), true.into());
        context.vm.set_register(error.into(), value);
    }
}

/// `CreateDisposeCapability` implements the Opcode Operation for `Opcode::CreateDisposeCapability`
#[derive(Debug, Clone, Copy)]
pub(crate) struct CreateDisposeCapability;

impl CreateDisposeCapability {
    #[inline(always)]
    pub(super) fn operation(dst: RegisterOperand, context: &mut Context) {
        let stack = DisposeCapability::create();
        context.vm.set_register(dst.into(), stack.into());
    }
}

impl Operation for CreateDisposeCapability {
    const NAME: &'static str = "CreateDisposeCapability";
    const INSTRUCTION: &'static str = "INST - CreateDisposeCapability";
    const COST: u8 = 4;
}

/// `AddDisposableResource` implements the Opcode Operation for `Opcode::AddDisposableResource`
#[derive(Debug, Clone, Copy)]
pub(crate) struct AddDisposableResource;

impl AddDisposableResource {
    #[inline(always)]
    pub(super) fn operation(
        (stack, value, is_async): (RegisterOperand, RegisterOperand, IndexOperand),
        context: &mut Context,
    ) -> JsResult<()> {
        let stack = capability(stack, context)?;
        let value = context.vm.get_register(value.into()).clone();
        DisposeCapability::add(&stack, &value, u32::from(is_async) != 0, context)
    }
}

impl Operation for AddDisposableResource {
    const NAME: &'static str = "AddDisposableResource";
    const INSTRUCTION: &'static str = "INST - AddDisposableResource";
    const COST: u8 = 4;
}

/// `DisposeResources` implements the Opcode Operation for `Opcode::DisposeResources`
#[derive(Debug, Clone, Copy)]
pub(crate) struct DisposeResources;

impl DisposeResources {
    #[inline(always)]
    pub(super) fn operation(
        (stack, has_error, error, value, pending): (
            RegisterOperand,
            RegisterOperand,
            RegisterOperand,
            RegisterOperand,
            RegisterOperand,
        ),
        context: &mut Context,
    ) -> JsResult<()> {
        let stack = capability(stack, context)?;
        let mut thrown = get_error(has_error, error, context);
        let next = DisposeCapability::dispose(&stack, &mut thrown, context)?;
        set_error(has_error, error, thrown, context);
        context
            .vm
            .set_register(pending.into(), next.is_some().into());
        context
            .vm
            .set_register(value.into(), next.unwrap_or_default());
        Ok(())
    }
}

impl Operation for DisposeResources {
    const NAME: &'static str = "DisposeResources";
    const INSTRUCTION: &'static str = "INST - DisposeResources";
    const COST: u8 = 6;
}

/// `SuppressError` implements the Opcode Operation for `Opcode::SuppressError`
#[derive(Debug, Clone, Copy)]
pub(crate) struct SuppressError;

impl SuppressError {
    #[inline(always)]
    pub(super) fn operation(
        (has_error, error, value): (RegisterOperand, RegisterOperand, RegisterOperand),
        context: &mut Context,
    ) {
        let mut thrown = get_error(has_error, error, context);
        let value = context.vm.get_register(value.into()).clone();
        suppress(&mut thrown, value, context);
        set_error(has_error, error, thrown, context);
    }
}

impl Operation for SuppressError {
    const NAME: &'static str = "SuppressError";
    const INSTRUCTION: &'static str = "INST - SuppressError";
    const COST: u8 = 4;
}
