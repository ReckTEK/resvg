// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `Tree::release_fonts` drops the font table of a parsed document without touching the drawing.

#![cfg(feature = "text")]

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><text x="2" y="30" font-family="Amiri" font-size="24">Hi</text></svg>"#;

#[test]
fn releasing_fonts_empties_the_table_and_keeps_the_paths() {
    let mut options = usvg::Options::default();
    options
        .fontdb_mut()
        .load_font_data(include_bytes!("../../resvg/tests/fonts/Amiri-Regular.ttf").to_vec());
    let mut tree = usvg::Tree::from_str(SVG, &options).unwrap();
    assert!(tree.fontdb().len() > 0, "the document keeps its fonts until they are released");
    let before = tree.to_string(&usvg::WriteOptions::default());
    tree.release_fonts();
    assert_eq!(tree.fontdb().len(), 0);
    assert_eq!(tree.to_string(&usvg::WriteOptions::default()), before);
}
