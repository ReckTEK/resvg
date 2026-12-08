// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `Tree::release_fonts` drops the font table of a parsed document without touching the drawing.

#![cfg(feature = "system-fonts")]

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><text x="2" y="30" font-family="Amiri" font-size="24">Hi</text></svg>"#;

#[test]
fn releasing_fonts_empties_the_table_and_keeps_the_paths() {
    let mut fontdb = usvg::fontdb::Database::new();
    fontdb.load_font_data(include_bytes!("../../resvg/tests/fonts/Amiri-Regular.ttf").to_vec());
    let font_resolver = usvg::FontdbResolver::new(move || fontdb);
    let resolvers = usvg::Resolvers {
        font: &font_resolver,
        ..usvg::Resolvers::default()
    };
    let mut tree = usvg::Tree::from_str(SVG, &usvg::Options::default(), &resolvers).unwrap();
    let usvg::Node::Text(text) = &tree.root().children()[0] else {
        panic!("expected text node");
    };
    let font_key = text.layouted()[0].positioned_glyphs[0].font;
    assert!(
        tree.font(font_key).is_some(),
        "the document keeps its fonts until they are released"
    );
    let before = tree.to_string(&usvg::WriteOptions::default());
    tree.release_fonts();
    assert!(tree.font(font_key).is_none());
    assert_eq!(tree.to_string(&usvg::WriteOptions::default()), before);
}
