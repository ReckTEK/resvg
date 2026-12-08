// Copyright 2026 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

fn nested_use(levels: usize) -> String {
    // Each level uses the one before twice: 2^levels copies of the circle.
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><defs><circle id="l0" r="1"/>"##,
    );
    for i in 1..=levels {
        svg.push_str(&format!(
            r##"<g id="l{i}"><use xlink:href="#l{p}"/><use xlink:href="#l{p}"/></g>"##,
            p = i - 1
        ));
    }
    svg.push_str(&format!(r##"</defs><use xlink:href="#l{levels}"/></svg>"##));
    svg
}

#[test]
fn use_bomb_stops_at_max_nodes() {
    let options = usvg::Options {
        max_nodes: Some(10_000),
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers::default();
    assert!(usvg::Tree::from_str(&nested_use(40), &options, &resolvers).is_err());
    assert!(usvg::Tree::from_str(&nested_use(4), &options, &resolvers).is_ok());
}

#[test]
fn deep_nesting_stops_at_max_depth() {
    let mut svg =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">"#);
    for _ in 0..50 {
        svg.push_str("<g>");
    }
    svg.push_str(r#"<rect width="5" height="5"/>"#);
    for _ in 0..50 {
        svg.push_str("</g>");
    }
    svg.push_str("</svg>");

    let options = usvg::Options {
        max_depth: 20,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers::default();
    assert!(usvg::Tree::from_str(&svg, &options, &resolvers).is_err());
    assert!(usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).is_ok());
}
