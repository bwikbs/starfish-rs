//! E178-M2: image maps (HTML §4.8.14): the `<area>` at a point of an `<img usemap>`.

use crate::{Document, NodeId};

impl Document {
    /// The `<area>` of the image map of `img` at `at`, from the corner of its content box.
    pub fn area_at(&self, img: NodeId, at: (f32, f32)) -> Option<NodeId> {
        if self.tag_name(img) != Some("img") {
            return None;
        }
        // A hash-name reference: what is behind the first `#`.
        let name = self.get_attribute(img, "usemap")?.split_once('#')?.1;
        let named = |n: &NodeId, key| self.get_attribute(*n, key) == Some(name);
        let top = std::iter::successors(Some(img), |&n| self.parent(n)).last()?;
        let map = self.subtree(top).into_iter().filter(|&n| self.tag_name(n) == Some("map"));
        let map = map.filter(|_| !name.is_empty()).find(|n| named(n, "name") || named(n, "id"))?;
        self.subtree(map).into_iter().find(|&n| self.tag_name(n) == Some("area") && self.covers(n, at))
    }

    fn covers(&self, area: NodeId, (x, y): (f32, f32)) -> bool {
        let shape = self.get_attribute(area, "shape").unwrap_or("").to_ascii_lowercase();
        let c = coords(self.get_attribute(area, "coords").unwrap_or(""));
        match shape.as_str() {
            "default" => true,
            "circle" | "circ" => c.len() >= 3 && c[2] > 0.0 && (x - c[0]).hypot(y - c[1]) <= c[2],
            "poly" | "polygon" => {
                let points: Vec<(f32, f32)> = c.chunks_exact(2).map(|p| (p[0], p[1])).collect();
                let next = points.iter().cycle().skip(1);
                // Even-odd: how often a line from the point to the right crosses the edges.
                let crossed = points.iter().zip(next).filter(|(a, b)| {
                    (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0
                });
                points.len() >= 3 && crossed.count() % 2 == 1
            }
            _ => {
                let within = |v: f32, a: f32, b: f32| v >= a.min(b) && v < a.max(b);
                c.len() >= 4 && within(x, c[0], c[2]) && within(y, c[1], c[3])
            }
        }
    }
}

/// "Rules for parsing a list of floating-point numbers" (HTML §2.3.4.5).
fn coords(text: &str) -> Vec<f32> {
    let separator = |c: char| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' ' | ',' | ';');
    let numeric = |c: char| c.is_ascii_digit() || matches!(c, '.' | '-');
    let part = |p: &str| {
        // Garbage before the number is skipped, and what is behind it.
        let p = p.trim_start_matches(|c| !numeric(c));
        let ends = p.char_indices().map(|(i, c)| i + c.len_utf8()).rev();
        ends.filter_map(|end| p[..end].parse::<f32>().ok().filter(|v| v.is_finite())).next().unwrap_or(0.0)
    };
    text.split(separator).filter(|p| !p.is_empty()).map(part).collect()
}

#[cfg(test)]
mod tests {
    use super::coords;

    #[test]
    fn lists_of_numbers() {
        assert_eq!(coords(",,2;,;2,;,10 \t\r\n10;;"), [2.0, 2.0, 10.0, 10.0]);
        assert_eq!(coords("2a2b20c20,2%,.4,1e1,='-3"), [2.0, 2.0, 0.4, 10.0, -3.0]);
        assert_eq!(coords("“2,x,"), [2.0, 0.0]);
        assert_eq!(coords(""), []);
    }
}
