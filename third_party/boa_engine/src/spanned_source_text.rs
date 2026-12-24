use std::rc::Rc;

use boa_ast::{LinearSpan, Position};
use boa_gc::{Finalize, Trace};

struct Inner {
    source_text: boa_ast::SourceText,
}
impl Inner {
    fn new(source_text: boa_ast::SourceText) -> Self {
        Self { source_text }
    }
}

#[derive(Default, Trace, Finalize, Clone)]
pub(crate) struct SourceText {
    #[unsafe_ignore_trace]
    source_text: Option<Rc<Inner>>,
}

impl SourceText {
    #[must_use]
    pub(crate) fn new(source_text: boa_ast::SourceText) -> Self {
        Self {
            source_text: Some(Rc::new(Inner::new(source_text))),
        }
    }

    fn new_empty() -> Self {
        Self { source_text: None }
    }

    #[inline]
    fn inner(&self) -> Option<&boa_ast::SourceText> {
        self.source_text.as_ref().map(|x| &x.source_text)
    }

    fn is_empty(&self) -> bool {
        self.source_text.is_none()
    }
}

/// Contains pointer to source code and span of the object.
#[derive(Default, Clone)]
pub struct SpannedSourceText {
    source_text: SourceText,
    span: Option<LinearSpan>,
}

impl SpannedSourceText {
    pub(crate) fn new(source_text: SourceText, span: Option<LinearSpan>) -> Self {
        Self { source_text, span }
    }

    pub(crate) fn new_source_only(source_text: SourceText) -> Self {
        Self {
            source_text,
            span: None,
        }
    }

    pub(crate) fn new_empty() -> Self {
        Self {
            source_text: SourceText::new_empty(),
            span: None,
        }
    }

    /// Creates new [`SpannedSourceText`] with the same [`SourceText`] but without its span.
    pub(crate) fn clone_only_source(&self) -> Self {
        Self {
            source_text: self.source_text.clone(),
            span: None,
        }
    }

    /// Returns the [`SourceText`].
    #[must_use]
    pub(crate) fn source_text(&self) -> SourceText {
        self.source_text.clone()
    }

    /// starfish: what is called at `at`, the place of a `(` or of a `new`: names and dots, as V8 shows it.
    // shortcut: what is before a `)` or `]` is not told, nor is a comment seen through.
    pub(crate) fn callee(&self, at: Position) -> Option<String> {
        let text = self.source_text.inner()?.code_points();
        let (mut line, mut start) = (1, 0);
        while line < at.line_number() {
            let end = |c: &u16| matches!(c, 0x0A | 0x0D | 0x2028 | 0x2029);
            start += text.get(start..)?.iter().position(end)? + 1;
            start += usize::from(text.get(start - 1..=start) == Some(&[0x0D, 0x0A]));
            line += 1;
        }
        // (A column is a code point.)
        let mut column = 1;
        while column < at.column_number() {
            start += if (0xD800..0xDC00).contains(text.get(start)?) { 2 } else { 1 };
            column += 1;
        }
        let space = |c: &u16| matches!(c, 9..=13 | 32);
        let rest = text.get(start..)?;
        let made = rest.starts_with(&[0x6E, 0x65, 0x77]) && rest.get(3).is_some_and(space);
        if !made && rest.first() != Some(&u16::from(b'(')) {
            return None;
        }
        let named = |c: &u16| *c > 127 || u8::try_from(*c).is_ok_and(|c| c.is_ascii_alphanumeric() || b"_$.#?".contains(&c));
        let name = if made {
            let rest = &rest[3 + rest[3..].iter().position(|c| !space(c))?..];
            &rest[..rest.iter().position(|c| !named(c)).unwrap_or(rest.len())]
        } else {
            let before = &text[..start];
            let before = &before[..before.iter().rposition(|c| !space(c))? + 1];
            &before[before.iter().rposition(|c| !named(c)).map_or(0, |i| i + 1)..]
        };
        let name = String::from_utf16_lossy(name).replace("?.", ".");
        let name = name.trim_end_matches('.');
        if name.len() > 200 {
            return None;
        }
        let whole = name.starts_with(|c: char| c != '.' && c != '?');
        Some(if whole { name.to_string() } else { format!("(intermediate value){}", name.trim_start_matches('?')) })
    }

    /// Test if the span is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let span_is_empty = if let Some(x) = self.span {
            x.is_empty()
        } else {
            true
        };
        span_is_empty || self.source_text.is_empty()
    }

    /// Gets inner code points.
    #[must_use]
    pub fn to_code_points(&self) -> Option<&[u16]> {
        if let (Some(source_text), Some(span)) = (self.source_text.inner(), self.span) {
            Some(source_text.get_code_points_from_span(span))
        } else {
            None
        }
    }
}

impl std::fmt::Debug for SpannedSourceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceTextSpanned").finish()
    }
}
impl std::fmt::Debug for SourceText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceTextInner").finish()
    }
}
