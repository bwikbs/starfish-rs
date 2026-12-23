//! E149-M6: the pixels of a canvas at one time, and what is left of its ops then.

use std::sync::Arc;

use crate::{CanvasOp, Document, NodeId};

/// What a canvas looked like: premultiplied RGBA, row by row.
pub struct CanvasPixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl PartialEq for CanvasPixels {
    /// They never change: the same ones or not.
    fn eq(&self, other: &CanvasPixels) -> bool {
        std::ptr::eq(self, other)
    }
}

impl std::fmt::Debug for CanvasPixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CanvasPixels({}x{})", self.width, self.height)
    }
}

/// How much a canvas keeps before its ops become pixels.
const MOST: usize = 32 << 20;

impl Document {
    /// Whether the ops since the last `canvas_settle` hold so much that it is time for
    /// another one.
    pub fn canvas_is_full(&self, id: NodeId) -> bool {
        self.canvas_weight.get(&id).is_some_and(|w| *w > MOST)
    }

    /// Replace the ops of canvas `id` by the `pixels` they made and by its state.
    pub fn canvas_settle(&mut self, id: NodeId, pixels: Arc<CanvasPixels>) {
        self.canvas_weight.remove(&id);
        if let Some(ops) = self.canvas_ops.get_mut(&id) {
            *ops = state_ops(ops);
            ops.push(CanvasOp::Bitmap(pixels));
        }
    }

    /// Take the pixels `canvas_settle` gave canvas `id` from it: it is blank, in the
    /// state it was in.
    pub fn canvas_clear(&mut self, id: NodeId) {
        if let Some(ops) = self.canvas_ops.get_mut(&id) {
            *ops = state_ops(ops);
        }
    }
}

pub(crate) fn weight(op: &CanvasOp) -> usize {
    let held = match op {
        CanvasOp::DrawImage { source: crate::CanvasImageSrc::Pixels(p), .. } => p.data.len(),
        CanvasOp::PutImageData { data, .. } => data.len(),
        _ => 0,
    };
    std::mem::size_of::<CanvasOp>() + held
}

/// Ops with the same number set the same part of the state.
fn slot(op: &CanvasOp) -> Option<u8> {
    use CanvasOp::*;
    Some(match op {
        SetFillStyle(_) | SetFillStyleGradient(_) | SetFillStylePattern(_) => 0,
        SetStrokeStyle(_) | SetStrokeStyleGradient(_) | SetStrokeStylePattern(_) => 1,
        SetLineWidth(_) => 2,
        SetGlobalAlpha(_) => 3,
        SetLineCap(_) => 4,
        SetLineJoin(_) => 5,
        SetLineDash(_) => 6,
        SetLineDashOffset(_) => 7,
        SetMiterLimit(_) => 8,
        SetFont { .. } => 9,
        SetTextAlign(_) => 10,
        SetTextBaseline(_) => 11,
        SetComposite(_) => 12,
        SetImageSmoothing(_) => 13,
        SetShadow { .. } => 14,
        SetFilter(_) => 15,
        SetFontStretch(_) => 16,
        _ => return None,
    })
}

type Matrix = [f32; 6];

fn set([a, b, c, d, e, f]: Matrix) -> CanvasOp {
    CanvasOp::SetTransform(a, b, c, d, e, f)
}

/// The least ops that lead to the state `ops` do: its `save()` stack, its clips and
/// its path too, without anything that draws.
fn state_ops(ops: &[CanvasOp]) -> Vec<CanvasOp> {
    use CanvasOp::*;
    // What was set since each `save()`, and the transform now.
    let mut levels: Vec<(Vec<CanvasOp>, Matrix)> = vec![(Vec::new(), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])];
    // A step of the path is of the transform it was made in.
    let mut path: Vec<(Matrix, CanvasOp)> = Vec::new();
    let steps = |path: &[(Matrix, CanvasOp)]| {
        let each = path.iter().flat_map(|(m, op)| [set(*m), op.clone()]);
        std::iter::once(BeginPath).chain(each).collect::<Vec<_>>()
    };
    for op in ops {
        let depth = levels.len();
        let (kept, m) = levels.last_mut().expect("the first level stays");
        match op {
            Transform(a, b, c, d, e, f) => {
                *m = [
                    m[0] * a + m[2] * b,
                    m[1] * a + m[3] * b,
                    m[0] * c + m[2] * d,
                    m[1] * c + m[3] * d,
                    m[0] * e + m[2] * f + m[4],
                    m[1] * e + m[3] * f + m[5],
                ];
            }
            SetTransform(a, b, c, d, e, f) => *m = [*a, *b, *c, *d, *e, *f],
            Save => {
                let m = *m;
                levels.push((Vec::new(), m));
            }
            Restore if depth > 1 => {
                levels.pop();
            }
            BeginPath => path.clear(),
            MoveTo(..) | LineTo(..) | QuadTo(..) | BezierTo(..) | ClosePath | Rect(..) | Arc(..) => {
                path.push((*m, op.clone()));
            }
            Clip | ClipEvenOdd => {
                kept.extend(steps(&path));
                kept.push(op.clone());
            }
            DrawPath { op: way, .. } if matches!(**way, Clip | ClipEvenOdd) => {
                kept.extend([set(*m), op.clone()]);
            }
            _ => {
                if let Some(n) = slot(op) {
                    kept.retain(|o| slot(o) != Some(n));
                    kept.push(op.clone());
                }
            }
        }
    }
    let last = levels.len() - 1;
    let mut out = Vec::new();
    for (i, (kept, m)) in levels.into_iter().enumerate() {
        out.extend(kept);
        if i == last {
            out.extend(steps(&path));
        }
        out.push(set(m));
        out.extend((i < last).then_some(Save));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use CanvasOp::*;

    #[test]
    fn the_state_without_the_drawing() {
        let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let ops = [
            SetLineWidth(1.0),
            Save,
            SetGlobalAlpha(0.5),
            Restore,
            FillRect(0.0, 0.0, 1.0, 1.0),
            SetLineWidth(2.0),
            Transform(2.0, 0.0, 0.0, 2.0, 0.0, 0.0),
            Rect(0.0, 0.0, 9.0, 9.0),
            Clip,
            Save,
            Transform(1.0, 0.0, 0.0, 1.0, 5.0, 0.0),
            BeginPath,
            MoveTo(1.0, 1.0),
            Fill,
            Restore,
            Restore,
            Save,
            SetLineWidth(3.0),
        ];
        let two = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        let there = [2.0, 0.0, 0.0, 2.0, 10.0, 0.0];
        let left = state_ops(&ops);
        assert_eq!(
            left,
            [
                SetLineWidth(2.0),
                BeginPath,
                set(two),
                Rect(0.0, 0.0, 9.0, 9.0),
                Clip,
                set(two),
                Save,
                SetLineWidth(3.0),
                BeginPath,
                set(there),
                MoveTo(1.0, 1.0),
                set(two),
            ]
        );
        assert_eq!(state_ops(&left), left);
        assert_eq!(state_ops(&[]), [BeginPath, set(one)]);
    }
}
