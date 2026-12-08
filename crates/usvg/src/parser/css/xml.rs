// Copyright 2025 the ReckTEK authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An XML element as the selectors see it.

use super::{AttributeOperator, Element, PseudoClass};

/// A `roxmltree` element for selector matching.
pub(crate) struct XmlNode<'a, 'input: 'a>(pub roxmltree::Node<'a, 'input>);

impl XmlNode<'_, '_> {
    fn language(&self) -> Option<&str> {
        let mut n = Some(self.0);
        while let Some(node) = n {
            if node.is_element() {
                if let Some(l) = node
                    .attribute(("http://www.w3.org/XML/1998/namespace", "lang"))
                    .or_else(|| node.attribute("lang"))
                {
                    return Some(l);
                }
            }
            n = node.parent();
        }
        None
    }
}

impl Element for XmlNode<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(XmlNode)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(XmlNode)
    }

    fn has_local_name(&self, local_name: &str) -> bool {
        self.0.tag_name().name() == local_name
    }

    fn attribute_matches(&self, local_name: &str, operator: AttributeOperator) -> bool {
        match self.0.attribute(local_name) {
            Some(value) => operator.matches(value),
            None => false,
        }
    }

    fn pseudo_class_matches(&self, class: PseudoClass) -> bool {
        match class {
            PseudoClass::FirstChild => self.prev_sibling_element().is_none(),
            PseudoClass::LastChild => self.0.next_sibling_element().is_none(),
            PseudoClass::OnlyChild => {
                self.0.prev_sibling_element().is_none() && self.0.next_sibling_element().is_none()
            }
            PseudoClass::Root => self.0.parent_element().is_none(),
            PseudoClass::Empty => !self.0.children().any(|c| {
                c.is_element() || (c.is_text() && !c.text().unwrap_or("").trim().is_empty())
            }),
            PseudoClass::FirstOfType => self.sibling_position(true).0 == 1,
            PseudoClass::LastOfType => self.sibling_position(true).1 == 1,
            PseudoClass::OnlyOfType => {
                let (a, b) = self.sibling_position(true);
                a == 1 && b == 1
            }
            PseudoClass::Lang(lang) => match self.language() {
                Some(l) => {
                    let (l, lang) = (l.to_ascii_lowercase(), lang.to_ascii_lowercase());
                    l == lang || (l.starts_with(&lang) && l[lang.len()..].starts_with('-'))
                }
                None => false,
            },
            // Since we are querying a static SVG we can ignore other pseudo-classes.
            _ => false,
        }
    }

    fn sibling_position(&self, of_type: bool) -> (i64, i64) {
        let name = self.0.tag_name().name();
        let same = |n: &roxmltree::Node| n.is_element() && (!of_type || n.tag_name().name() == name);
        let before = self.0.prev_siblings().skip(1).filter(|n| same(n)).count() as i64;
        let after = self.0.next_siblings().skip(1).filter(|n| same(n)).count() as i64;
        (before + 1, after + 1)
    }
}
