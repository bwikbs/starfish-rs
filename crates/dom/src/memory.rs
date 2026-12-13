//! E104-M2: what a [`Document`] holds, for `starfish bench --memory`.
//!
//! Estimates, not allocator truth: a `Vec` / `String` counts its capacity
//! times its element size, a hash table its capacity times (key + value + one
//! control byte). Left out: allocator rounding and headers, the hash tables'
//! group padding, and the canvas ops' own heaps (a path's points).

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use crate::{Document, MemoryReport, NodeKind};

/// Heap bytes of a vector's buffer (its elements' own heaps not included).
pub fn vec_bytes<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}

/// Heap bytes of a hash map's table (its keys' and values' own heaps not
/// included).
pub fn map_bytes<K, V, S>(m: &HashMap<K, V, S>) -> usize {
    m.capacity() * (size_of::<K>() + size_of::<V>() + 1)
}

/// Heap bytes of a hash set's table.
pub fn set_bytes<K, S>(s: &HashSet<K, S>) -> usize {
    s.capacity() * (size_of::<K>() + 1)
}

/// Heap bytes the process's allocator has handed out and not taken back,
/// where it can say: glibc's `mallinfo2` (its main arena — the render
/// thread's; worker threads allocate elsewhere). `None` on other targets.
/// Walks the arena's free lists: call it per measurement, not per frame.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn heap_in_use() -> Option<usize> {
    #[repr(C)]
    struct Mallinfo2 {
        arena: usize,
        ordblks: usize,
        smblks: usize,
        hblks: usize,
        hblkhd: usize,
        usmblks: usize,
        fsmblks: usize,
        uordblks: usize,
        fordblks: usize,
        keepcost: usize,
    }
    extern "C" {
        fn mallinfo2() -> Mallinfo2;
    }
    // SAFETY: glibc ≥ 2.33 (`mallinfo2`) is the target; the call only reads
    // the allocator's statistics. In use = small blocks plus mmapped ones.
    let info = unsafe { mallinfo2() };
    Some(info.uordblks + info.hblkhd)
}

/// See the Linux / glibc version.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn heap_in_use() -> Option<usize> {
    None
}

impl MemoryReport for Document {
    fn bytes(&self) -> Vec<(&'static str, usize)> {
        let (mut text, mut names) = (0, 0);
        for node in &self.nodes {
            match &node.kind {
                NodeKind::Text(s) | NodeKind::Comment(s) => text += s.capacity(),
                NodeKind::Element(el) => {
                    names += el.name.capacity() + vec_bytes(&el.attrs);
                    names += el
                        .attrs
                        .iter()
                        .map(|a| a.name.capacity() + a.value.capacity())
                        .sum::<usize>();
                }
                NodeKind::Doctype(d) => {
                    names += d.name.capacity() + d.public_id.capacity() + d.system_id.capacity()
                }
                _ => {}
            }
        }
        let canvas =
            map_bytes(&self.canvas_ops) + self.canvas_ops.values().map(vec_bytes).sum::<usize>();
        let side = map_bytes(&self.shadow_roots)
            + set_bytes(&self.popover_open)
            + map_bytes(&self.scroll_offsets)
            + map_bytes(&self.text_selections);
        vec![
            ("nodes", vec_bytes(&self.nodes)),
            ("names and attributes", names),
            ("text", text),
            ("canvas ops", canvas),
            ("side tables", side),
        ]
    }
}

#[cfg(test)]
mod e104_tests {
    use super::*;
    use crate::Node;

    fn total(r: &impl MemoryReport) -> usize {
        r.bytes().iter().map(|e| e.1).sum()
    }

    #[test]
    fn grows_with_the_tree() {
        let mut doc = Document::new();
        let empty = total(&doc);
        let root = doc.root();
        for _ in 0..100 {
            let el = doc.create_element("div");
            doc.set_attribute(el, "class", &"x".repeat(50));
            doc.append_child(root, el);
        }
        let named: HashMap<_, _> = doc.bytes().into_iter().collect();
        assert!(named["nodes"] >= 101 * size_of::<Node>());
        assert!(named["names and attributes"] >= 100 * (3 + 50));
        assert!(total(&doc) > empty);
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn heap_in_use_sees_an_allocation() {
        let before = heap_in_use().unwrap();
        let block = vec![1u8; 8 << 20];
        let after = heap_in_use().unwrap();
        assert!(after >= before + (8 << 20) - 4096, "{before} → {after}");
        drop(block);
    }
}
