//! XML / XHTML document parsing (E107). E107-M1 lands the entry point;
//! E107-M3 implements it.

use starfish_dom::Document;

/// Parse an XML document (XHTML served as `application/xhtml+xml`, `.xht`,
/// `.xml`).
// E107-M1: stub — the HTML parser until E107-M3.
pub fn parse_xml(text: &str) -> Document {
    crate::parse(text)
}
