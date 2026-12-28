//! starfish: `using` and `await using`: the rest of the block is in a `try`, with a `finally`
//! that disposes of the resources.

use boa_ast::{Declaration, StatementListItem, declaration::LexicalDeclaration};

use super::{ByteCompiler, Register, jump_control::JumpControlInfoFlags};

/// What [`ByteCompiler::pop_disposal`] has to know of [`ByteCompiler::push_disposal`].
pub(crate) struct Disposal {
    is_async: bool,
    /// The [`ByteCompiler::dispose_stack`] around this one.
    outer: Option<u32>,
    stack: Register,
    has_error: Register,
    error: Register,
    finally_re_throw: Register,
    finally_jump_index: Register,
    handler: u32,
}

/// Is there a `using` right in these? `Some(true)`: and an `await using`.
#[allow(single_use_lifetimes)] // to leave it out is unstable
pub(crate) fn usings<'a>(items: impl IntoIterator<Item = &'a StatementListItem>) -> Option<bool> {
    let mut found = None;
    for item in items {
        if let StatementListItem::Declaration(declaration) = item
            && let Declaration::Lexical(declaration) = declaration.as_ref()
            && let Some(is_async) = using(declaration)
        {
            found = Some(is_async || found == Some(true));
        }
    }
    found
}

/// Is this a `using` declaration? `Some(true)`: an `await using`.
pub(crate) fn using(declaration: &LexicalDeclaration) -> Option<bool> {
    match declaration {
        LexicalDeclaration::Using(_) => Some(false),
        LexicalDeclaration::AwaitUsing(_) => Some(true),
        LexicalDeclaration::Const(_) | LexicalDeclaration::Let(_) => None,
    }
}

impl ByteCompiler<'_> {
    pub(crate) fn push_disposal(&mut self, is_async: bool, use_expr: bool) -> Disposal {
        let [
            stack,
            has_error,
            error,
            finally_re_throw,
            finally_jump_index,
        ] = std::array::from_fn(|_| self.register_allocator.alloc());

        self.bytecode
            .emit_create_dispose_capability(stack.variable());
        self.bytecode.emit_store_false(has_error.variable());
        self.bytecode.emit_store_true(finally_re_throw.variable());
        self.bytecode.emit_store_zero(finally_jump_index.variable());
        self.push_try_with_finally_control_info(&finally_re_throw, &finally_jump_index, use_expr);

        Disposal {
            is_async,
            outer: self.dispose_stack.replace(stack.index()),
            stack,
            has_error,
            error,
            finally_re_throw,
            finally_jump_index,
            handler: self.push_handler(),
        }
    }

    /// Adds the value of a declaration to the resources of the innermost [`Disposal`].
    pub(crate) fn add_disposable(&mut self, value: &Register, is_async: bool) {
        let stack = self
            .dispose_stack
            .expect("`using` must be in a list that has a disposal");
        self.bytecode.emit_add_disposable_resource(
            stack.into(),
            value.variable(),
            u32::from(is_async).into(),
        );
    }

    pub(crate) fn pop_disposal(&mut self, disposal: Disposal) {
        let Disposal {
            is_async,
            outer,
            stack,
            has_error,
            error,
            finally_re_throw,
            finally_jump_index,
            handler,
        } = disposal;
        self.dispose_stack = outer;

        self.bytecode.emit_store_false(finally_re_throw.variable());
        let finally = self.jump();
        self.patch_handler(handler);
        // No exception: `return()` of a generator, which goes on with `ReThrow`.
        self.bytecode
            .emit_maybe_exception(has_error.variable(), error.variable());
        self.patch_jump(finally);

        let finally_start = self.next_opcode_location();
        self.jump_info
            .last_mut()
            .expect("there should be a try block")
            .flags |= JumpControlInfoFlags::IN_FINALLY;

        let completion = self.register_allocator.alloc();
        self.bytecode
            .emit_set_register_from_accumulator(completion.variable());
        let value = self.register_allocator.alloc();
        let pending = self.register_allocator.alloc();

        let next = self.next_opcode_location();
        self.bytecode.emit_dispose_resources(
            stack.variable(),
            has_error.variable(),
            error.variable(),
            value.variable(),
            pending.variable(),
        );
        if is_async {
            let done = self.jump_if_false(&pending);
            let handler = self.push_handler();
            self.bytecode.emit_await(value.variable());
            let resume_kind = &pending;
            self.pop_into_register(resume_kind);
            self.pop_into_register(&value);
            self.generator_next(&value, resume_kind);
            self.bytecode.emit_jump(next);
            self.patch_handler(handler);
            self.bytecode.emit_exception(value.variable());
            self.bytecode.emit_suppress_error(
                has_error.variable(),
                error.variable(),
                value.variable(),
            );
            self.bytecode.emit_jump(next);
            self.patch_jump(done);
        }
        self.register_allocator.dealloc(pending);
        self.register_allocator.dealloc(value);
        self.bytecode.emit_set_accumulator(completion.variable());
        self.register_allocator.dealloc(completion);

        let no_error = self.jump_if_false(&has_error);
        self.bytecode.emit_throw(error.variable());
        self.patch_jump(no_error);
        let no_re_throw = self.jump_if_false(&finally_re_throw);
        self.bytecode.emit_re_throw();
        self.patch_jump(no_re_throw);
        self.pop_try_with_finally_control_info(finally_start);

        for register in [
            stack,
            has_error,
            error,
            finally_re_throw,
            finally_jump_index,
        ] {
            self.register_allocator.dealloc(register);
        }
    }
}
