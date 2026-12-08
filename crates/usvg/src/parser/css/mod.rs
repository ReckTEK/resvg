// Copyright 2016 the SimpleCSS Authors
// Copyright 2025 the ReckTEK authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The CSS of an SVG document.
//!
//! This began as a copy of `simplecss` 0.2.2 and keeps its behaviour for every document it
//! handled: the rules are cut the same way and sorted by specificity the same way. On top of it:
//!
//! - `@media`, `@supports` and `@layer` blocks are evaluated while parsing (`Env` holds what the
//!   conditions look at), and `@font-face` rules are collected for the host.
//! - Custom properties (`--name`) are kept as declarations; `value.rs` substitutes `var()`.
//! - Selectors: `:root`, `:not()`, `:is()`, `:where()`, `:last-child`, `:only-child`, `:empty`,
//!   `:nth-child()` and its relatives, `:first-of-type` and its relatives, the `~` combinator and the
//!   `^=`, `$=` and `*=` attribute operators.
//! - A function in a value may hold nested brackets (`calc(var(--a) + 1px)`).

use std::fmt;

use log::warn;

pub(crate) mod color;
mod selector;
mod stream;
pub(crate) mod value;
pub(crate) mod xml;

pub(crate) use selector::*;
use stream::Stream;

/// What the conditions of `@media` look at, and the units a value can use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Env {
    /// `prefers-color-scheme: dark`.
    pub dark: bool,
    /// The width of the viewport in pixels.
    pub width: f32,
    /// The height of the viewport in pixels.
    pub height: f32,
    /// The width of the root `viewBox` (the viewport when there is none): what `%` means.
    pub vb_width: f32,
    /// The height of the root `viewBox`.
    pub vb_height: f32,
    /// Pixels per inch.
    pub dpi: f32,
    /// Whether the units `rem`, `vw`, `vh`, `vmin`, `vmax`, `ch`, `Q` and their relatives are read.
    pub modern_units: bool,
    /// The font size of the root, in pixels (`rem`).
    pub font_size: f32,
    /// How many font sizes the units `ex`, `ch` and `lh` (and `rlh`) are, with `modern_units`: from the root font's metrics when there is
    /// one, else the guesses of half, half and 1.2. Without `modern_units`, `ex` stays half.
    pub font_units: [f32; 3],
}

impl Default for Env {
    fn default() -> Self {
        Env {
            dark: false,
            width: 100.0,
            height: 100.0,
            vb_width: 100.0,
            vb_height: 100.0,
            dpi: 96.0,
            modern_units: false,
            font_size: 12.0,
            font_units: [0.5, 0.5, 1.2],
        }
    }
}

/// A list of possible errors.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Error {
    /// The steam ended earlier than we expected.
    UnexpectedEndOfStream,
    /// An invalid ident.
    InvalidIdent(TextPos),
    /// An unclosed comment.
    InvalidComment(TextPos),
    /// An invalid declaration value.
    InvalidValue(TextPos),
    /// An invalid byte.
    InvalidByte {
        expected: u8,
        actual: u8,
        pos: TextPos,
    },
    /// A missing selector.
    SelectorMissing,
    /// An unexpected selector.
    UnexpectedSelector,
    /// An unexpected combinator.
    UnexpectedCombinator,
    /// An invalid or unsupported attribute selector.
    InvalidAttributeSelector,
    /// An invalid language pseudo-class.
    InvalidLanguagePseudoClass,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::UnexpectedEndOfStream => write!(f, "unexpected end of stream"),
            Error::InvalidIdent(pos) => write!(f, "invalid ident at {}", pos),
            Error::InvalidComment(pos) => write!(f, "invalid comment at {}", pos),
            Error::InvalidValue(pos) => write!(f, "invalid value at {}", pos),
            Error::InvalidByte {
                expected,
                actual,
                pos,
            } => write!(
                f,
                "expected '{}' not '{}' at {}",
                expected as char, actual as char, pos
            ),
            Error::SelectorMissing => write!(f, "selector missing"),
            Error::UnexpectedSelector => write!(f, "unexpected selector"),
            Error::UnexpectedCombinator => write!(f, "unexpected combinator"),
            Error::InvalidAttributeSelector => {
                write!(f, "invalid or unsupported attribute selector")
            }
            Error::InvalidLanguagePseudoClass => write!(f, "invalid language pseudo-class"),
        }
    }
}

/// A position in text, starting from 1:1.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextPos {
    pub row: u32,
    pub col: u32,
}

impl TextPos {
    pub fn new(row: u32, col: u32) -> TextPos {
        TextPos { row, col }
    }
}

impl fmt::Display for TextPos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.row, self.col)
    }
}

/// A declaration.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Declaration<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub important: bool,
}

/// A rule.
#[derive(Clone, Debug)]
pub(crate) struct Rule<'a> {
    /// A rule selector.
    pub selector: Selector<'a>,
    /// A rule declarations.
    pub declarations: Vec<Declaration<'a>>,
}

/// One `src` entry of an `@font-face` rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFaceSource {
    /// The `url()` of the font, as written (usually a `data:` URL). `local()` entries are not listed.
    pub url: String,
    /// The `format()` hint, lower case (`woff2`, `woff`, `truetype`, `opentype`), if any.
    pub format: Option<String>,
}

/// An `@font-face` rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    /// The `font-family` name the rule defines.
    pub family: String,
    /// The `font-weight` range; a single weight has both ends equal. `400` when unset.
    pub weight: (u16, u16),
    /// The `font-style`: `normal`, `italic` or `oblique`, `normal` when unset.
    pub style: String,
    /// The `font-stretch` range in percent; `100` when unset.
    pub stretch: (f32, f32),
    /// The `src` entries in order.
    pub sources: Vec<FontFaceSource>,
}

/// A style sheet.
#[derive(Clone, Debug)]
pub(crate) struct StyleSheet<'a> {
    /// A list of rules.
    pub rules: Vec<Rule<'a>>,
    /// The `@font-face` rules met.
    pub font_faces: Vec<FontFace>,
    /// The conditions and units.
    pub env: Env,
    /// Custom properties per element, filled on demand by `value.rs`.
    pub(crate) vars: value::VarCache,
}

impl<'a> StyleSheet<'a> {
    /// Creates an empty style sheet.
    pub fn new(env: Env) -> Self {
        StyleSheet {
            rules: Vec::new(),
            font_faces: Vec::new(),
            env,
            vars: value::VarCache::default(),
        }
    }

    /// Parses a style sheet from a text to the current style sheet.
    pub fn parse_more(&mut self, text: &'a str) {
        let mut s = Stream::from(text);

        if s.skip_spaces_and_comments().is_err() {
            return;
        }

        let env = self.env;
        while !s.at_end() {
            if s.skip_spaces_and_comments().is_err() {
                break;
            }

            let before = s.pos();
            let _ = consume_statement(&mut s, &mut self.rules, &mut self.font_faces, &env, 0);
            if s.pos() == before && !s.at_end() {
                s.advance(1);
            }
        }

        if !s.at_end() {
            warn!("{} bytes were left.", s.slice_tail().len());
        }

        // Remove empty rules.
        self.rules.retain(|rule| !rule.declarations.is_empty());

        // Sort the rules by specificity.
        self.rules
            .sort_by_cached_key(|rule| rule.selector.specificity());
    }
}

/// Collects the `@font-face` rules of a style sheet text, wherever they sit (`@media` included).
pub(crate) fn font_faces_of(text: &str, env: &Env) -> Vec<FontFace> {
    let mut sheet = StyleSheet::new(*env);
    sheet.parse_more(text);
    sheet.font_faces
}

fn consume_statement<'a>(
    s: &mut Stream<'a>,
    rules: &mut Vec<Rule<'a>>,
    faces: &mut Vec<FontFace>,
    env: &Env,
    depth: u32,
) -> Result<(), Error> {
    if s.curr_byte() == Ok(b'@') {
        s.advance(1);
        consume_at_rule(s, rules, faces, env, depth)
    } else {
        consume_rule_set(s, rules)
    }
}

fn consume_at_rule<'a>(
    s: &mut Stream<'a>,
    rules: &mut Vec<Rule<'a>>,
    faces: &mut Vec<FontFace>,
    env: &Env,
    depth: u32,
) -> Result<(), Error> {
    let ident = s.consume_ident()?;
    let name = ident.to_ascii_lowercase();

    // The prelude: up to `;` or `{`, brackets and strings respected.
    let prelude = consume_prelude(s);

    match s.curr_byte() {
        Ok(b';') => {
            s.advance(1);
            return Ok(());
        }
        Ok(b'{') => {}
        _ => return Ok(()),
    }

    // How deep blocks may nest: a hostile document must not recurse without end.
    let nested = depth < 8;
    let take = match name.as_str() {
        // Left off (`modern_units` false), the blocks are skipped as upstream skips them.
        "media" => env.modern_units && nested && media_matches(prelude, env),
        "supports" => env.modern_units && nested && !prelude.trim_start().starts_with("not"),
        "layer" => env.modern_units && nested,
        "font-face" => {
            s.advance(1);
            let declarations = consume_declarations(s)?;
            s.try_consume_byte(b'}');
            if let Some(face) = font_face_of(&declarations) {
                faces.push(face);
            }
            return Ok(());
        }
        _ => false,
    };

    if !take {
        warn!("The @{} rule is not supported. Skipped.", ident);
        consume_block(s);
        return Ok(());
    }

    // Nested statements.
    s.advance(1);
    loop {
        if s.skip_spaces_and_comments().is_err() || s.at_end() {
            break;
        }
        if s.curr_byte() == Ok(b'}') {
            s.advance(1);
            break;
        }
        let before = s.pos();
        let _ = consume_statement(s, rules, faces, env, depth + 1);
        if s.pos() == before {
            // No progress: skip a byte so a malformed block cannot loop forever.
            s.advance(1);
        }
    }
    Ok(())
}

/// Reads up to the `;` or `{` that ends an at-rule's prelude.
fn consume_prelude<'a>(s: &mut Stream<'a>) -> &'a str {
    let start = s.pos();
    let mut depth = 0u32;
    while !s.at_end() {
        match s.curr_byte_unchecked() {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b';' | b'{' if depth == 0 => break,
            b'"' | b'\'' => {
                if s.consume_string().is_err() {
                    s.jump_to_end();
                }
                continue;
            }
            _ => {}
        }
        s.advance(1);
    }
    s.slice_back(start)
}

fn consume_rule_set<'a>(s: &mut Stream<'a>, rules: &mut Vec<Rule<'a>>) -> Result<(), Error> {
    let start_rule_idx = rules.len();

    while s.curr_byte()? == b',' || start_rule_idx == rules.len() {
        if s.curr_byte()? == b',' {
            s.advance(1);
        }

        let (selector, offset) = selector::parse(s.slice_tail());
        s.advance(offset);
        s.skip_spaces();

        if let Some(selector) = selector {
            rules.push(Rule {
                selector,
                declarations: Vec::new(),
            });
        }

        match s.curr_byte()? {
            b'{' => break,
            b',' => {}
            _ => {
                s.skip_bytes(|c| c != b'{');
                break;
            }
        }
    }

    s.try_consume_byte(b'{');

    let declarations = consume_declarations(s)?;
    for rule in rules.iter_mut().skip(start_rule_idx) {
        rule.declarations = declarations.clone();
    }

    s.try_consume_byte(b'}');

    Ok(())
}

fn consume_block(s: &mut Stream<'_>) {
    s.try_consume_byte(b'{');
    consume_until_block_end(s);
}

fn consume_until_block_end(s: &mut Stream<'_>) {
    // Block can have nested blocks, so we have to check for matching braces.
    // We simply counting the number of opening braces, which is incorrect,
    // since `{` can be inside a string, but it's fine for majority of the cases.

    let mut braces = 0;
    while !s.at_end() {
        match s.curr_byte_unchecked() {
            b'{' => {
                braces += 1;
            }
            b'}' => {
                if braces == 0 {
                    break;
                } else {
                    braces -= 1;
                }
            }
            _ => {}
        }

        s.advance(1);
    }

    s.try_consume_byte(b'}');
}

fn consume_declarations<'a>(s: &mut Stream<'a>) -> Result<Vec<Declaration<'a>>, Error> {
    let mut declarations = Vec::new();

    while !s.at_end() && s.curr_byte() != Ok(b'}') {
        match consume_declaration(s) {
            Ok(declaration) => declarations.push(declaration),
            Err(_) => {
                consume_until_block_end(s);
                break;
            }
        }
    }

    Ok(declarations)
}

/// A declaration tokenizer.
///
/// Tokenizer will stop at the first invalid token.
pub(crate) struct DeclarationTokenizer<'a> {
    stream: Stream<'a>,
}

impl<'a> From<&'a str> for DeclarationTokenizer<'a> {
    fn from(text: &'a str) -> Self {
        DeclarationTokenizer {
            stream: Stream::from(text),
        }
    }
}

impl<'a> Iterator for DeclarationTokenizer<'a> {
    type Item = Declaration<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let _ = self.stream.skip_spaces_and_comments();

        if self.stream.at_end() {
            return None;
        }

        match consume_declaration(&mut self.stream) {
            Ok(v) => Some(v),
            Err(_) => {
                self.stream.jump_to_end();
                None
            }
        }
    }
}

fn consume_declaration<'a>(s: &mut Stream<'a>) -> Result<Declaration<'a>, Error> {
    s.skip_spaces_and_comments()?;

    // Parse name.

    // https://snook.ca/archives/html_and_css/targetting_ie7
    if s.curr_byte() == Ok(b'*') {
        s.advance(1);
    }

    let name = s.consume_ident()?;

    s.skip_spaces_and_comments()?;
    s.consume_byte(b':')?;
    s.skip_spaces_and_comments()?;

    // Parse value.
    let start = s.pos();
    let mut end = s.pos();
    while consume_term(s).is_ok() {
        end = s.pos();
        s.skip_spaces_and_comments()?;
    }

    // What the terms could not read (`12px/1.5`, `{...}`): take it up to the `;` or `}` that ends
    // the declaration, brackets and strings respected.
    if !matches!(s.curr_byte(), Err(_) | Ok(b';') | Ok(b'}') | Ok(b'!')) {
        let mut depth = 0u32;
        while !s.at_end() {
            match s.curr_byte_unchecked() {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b';' | b'}' | b'!' if depth == 0 => break,
                b'"' | b'\'' => {
                    if s.consume_string().is_err() {
                        s.jump_to_end();
                    }
                    continue;
                }
                _ => {}
            }
            s.advance(1);
        }
        end = s.pos();
    }
    let value = s.slice_range(start, end).trim();

    s.skip_spaces_and_comments()?;

    // Check for `important`.
    let mut important = false;
    if s.curr_byte() == Ok(b'!') {
        s.advance(1);
        s.skip_spaces_and_comments()?;
        if s.slice_tail().starts_with("important") {
            s.advance(9);
            important = true;
        }
    }

    s.skip_spaces_and_comments()?;

    while s.curr_byte() == Ok(b';') {
        s.advance(1);
        s.skip_spaces_and_comments()?;
    }

    s.skip_spaces_and_comments()?;

    if value.is_empty() {
        return Err(Error::InvalidValue(s.gen_text_pos_from(start)));
    }

    Ok(Declaration {
        name,
        value,
        important,
    })
}

fn consume_term(s: &mut Stream<'_>) -> Result<(), Error> {
    fn consume_digits(s: &mut Stream<'_>) {
        while let Ok(b'0'..=b'9') = s.curr_byte() {
            s.advance(1);
        }
    }

    match s.curr_byte()? {
        b'#' => {
            s.advance(1);
            match s.consume_ident() {
                Ok(_) => {}
                Err(_) => {
                    // Try consume as a hex color.
                    while let Ok(c) = s.curr_byte() {
                        match c {
                            b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F' => s.advance(1),
                            _ => break,
                        }
                    }
                }
            }
        }
        b'+' | b'-' | b'0'..=b'9' | b'.' => {
            // Consume number.

            s.advance(1);
            consume_digits(s);
            if s.curr_byte() == Ok(b'.') {
                s.advance(1);
                consume_digits(s);
            }

            if s.curr_byte() == Ok(b'%') {
                s.advance(1);
            } else {
                // Consume suffix if any.
                let _ = s.consume_ident();
            }
        }
        b'\'' | b'"' => {
            s.consume_string()?;
        }
        b',' => {
            s.advance(1);
        }
        _ => {
            let _ = s.consume_ident()?;

            // Consume function: up to the closing bracket that matches, so `calc(var(--a) + 1px)` is whole.
            if s.curr_byte() == Ok(b'(') {
                let mut depth = 0u32;
                while !s.at_end() {
                    match s.curr_byte_unchecked() {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        b'"' | b'\'' => {
                            if s.consume_string().is_err() {
                                s.jump_to_end();
                            }
                            continue;
                        }
                        _ => {}
                    }
                    s.advance(1);
                }
                s.consume_byte(b')')?;
            }
        }
    }

    Ok(())
}

// ----------------------------------------------------------------------------------------------
// Media conditions.

/// Whether an `@media` prelude holds for a static image of the document's size.
pub(crate) fn media_matches(prelude: &str, env: &Env) -> bool {
    let prelude = prelude.trim();
    if prelude.is_empty() {
        return true;
    }
    // A condition this long is not one: it would only nest brackets to exhaust the stack.
    if prelude.len() > 2048 {
        return false;
    }

    split_top(prelude, ',')
        .iter()
        .any(|query| media_query_matches(query.trim(), env))
}

fn media_query_matches(query: &str, env: &Env) -> bool {
    let mut q = query.trim();
    let mut negate = false;

    let lower = q.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("not ") {
        negate = true;
        q = &q[q.len() - rest.len()..];
    } else if let Some(rest) = lower.strip_prefix("only ") {
        q = &q[q.len() - rest.len()..];
    }

    let mut result = true;
    for part in split_keyword(q, "and") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let ok = if part.starts_with('(') {
            media_condition_matches(part, env)
        } else {
            matches!(part.to_ascii_lowercase().as_str(), "all" | "screen")
        };
        if !ok {
            result = false;
            break;
        }
    }

    result != negate
}

/// `(a) and (b)`, `(a) or (b)`, `not (a)` and `((a))` in its parts.
fn media_condition_matches(text: &str, env: &Env) -> bool {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("not ") {
        return !media_condition_matches(&text[text.len() - rest.len()..], env);
    }

    let ors = split_keyword(text, "or");
    if ors.len() > 1 {
        return ors.iter().any(|p| media_condition_matches(p, env));
    }
    let ands = split_keyword(text, "and");
    if ands.len() > 1 {
        return ands.iter().all(|p| media_condition_matches(p, env));
    }

    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        let inner = inner.trim();
        if inner.starts_with('(') || inner.to_ascii_lowercase().starts_with("not ") {
            return media_condition_matches(inner, env);
        }
        return media_feature_matches(inner, env);
    }

    false
}

fn media_feature_matches(feature: &str, env: &Env) -> bool {
    let feature = feature.trim().to_ascii_lowercase();

    // Range syntax: `width >= 600px`, `400px <= width <= 700px`.
    if feature.contains('<') || feature.contains('>') {
        return media_range_matches(&feature, env);
    }

    let (name, value) = match feature.split_once(':') {
        Some((n, v)) => (n.trim(), Some(v.trim())),
        None => (feature.trim(), None),
    };

    let length = |v: &str| -> Option<f32> { value::absolute_length_px(v, env) };
    let (width, height) = (env.width, env.height);

    match (name, value) {
        ("prefers-color-scheme", Some(v)) => v == if env.dark { "dark" } else { "light" },
        ("prefers-color-scheme", None) => true,
        ("prefers-reduced-motion", Some(v)) => v == "no-preference",
        ("prefers-contrast", Some(v)) => v == "no-preference",
        ("prefers-reduced-transparency", Some(v)) => v == "no-preference",
        ("prefers-reduced-data", Some(v)) => v == "no-preference",
        ("forced-colors", Some(v)) => v == "none",
        ("inverted-colors", Some(v)) => v == "none",
        ("scripting", Some(v)) => v == "none",
        ("update", Some(v)) => v == "none",
        ("hover", Some(v)) | ("any-hover", Some(v)) => v == "none",
        ("pointer", Some(v)) | ("any-pointer", Some(v)) => v == "none",
        ("color", None) => true,
        ("color", Some(v)) => v.parse::<f32>().map(|n| n <= 8.0).unwrap_or(false),
        ("min-color", Some(v)) => v.parse::<f32>().map(|n| n <= 8.0).unwrap_or(false),
        ("max-color", Some(v)) => v.parse::<f32>().map(|n| n >= 8.0).unwrap_or(false),
        ("monochrome", Some(v)) => v == "0",
        ("color-gamut", Some(v)) => v == "srgb",
        ("dynamic-range", Some(v)) => v == "standard",
        ("orientation", Some(v)) => v == if width >= height { "landscape" } else { "portrait" },
        ("width", Some(v)) => length(v).map(|n| (width - n).abs() < 0.01).unwrap_or(false),
        ("min-width", Some(v)) => length(v).map(|n| width >= n).unwrap_or(false),
        ("max-width", Some(v)) => length(v).map(|n| width <= n).unwrap_or(false),
        ("height", Some(v)) => length(v).map(|n| (height - n).abs() < 0.01).unwrap_or(false),
        ("min-height", Some(v)) => length(v).map(|n| height >= n).unwrap_or(false),
        ("max-height", Some(v)) => length(v).map(|n| height <= n).unwrap_or(false),
        ("aspect-ratio", Some(v)) => ratio(v)
            .map(|r| (width / height - r).abs() < 0.001)
            .unwrap_or(false),
        ("min-aspect-ratio", Some(v)) => ratio(v).map(|r| width / height >= r).unwrap_or(false),
        ("max-aspect-ratio", Some(v)) => ratio(v).map(|r| width / height <= r).unwrap_or(false),
        ("resolution", Some(v)) => resolution(v, env)
            .map(|r| (r - 1.0).abs() < 0.001)
            .unwrap_or(false),
        ("min-resolution", Some(v)) => resolution(v, env).map(|r| 1.0 >= r - 0.0001).unwrap_or(false),
        ("max-resolution", Some(v)) => resolution(v, env).map(|r| 1.0 <= r + 0.0001).unwrap_or(false),
        ("grid", Some(v)) => v == "0",
        ("-webkit-min-device-pixel-ratio", Some(v)) => {
            v.parse::<f32>().map(|r| 1.0 >= r).unwrap_or(false)
        }
        ("-webkit-max-device-pixel-ratio", Some(v)) => {
            v.parse::<f32>().map(|r| 1.0 <= r).unwrap_or(false)
        }
        // A feature we do not know, or one that needs a value: false, as the standard says.
        _ => false,
    }
}

fn ratio(v: &str) -> Option<f32> {
    match v.split_once('/') {
        Some((a, b)) => Some(a.trim().parse::<f32>().ok()? / b.trim().parse::<f32>().ok()?),
        None => v.trim().parse().ok(),
    }
}

fn resolution(v: &str, env: &Env) -> Option<f32> {
    let v = v.trim();
    if let Some(n) = v.strip_suffix("dppx").or_else(|| v.strip_suffix('x')) {
        n.trim().parse().ok()
    } else if let Some(n) = v.strip_suffix("dpi") {
        Some(n.trim().parse::<f32>().ok()? / env.dpi)
    } else if let Some(n) = v.strip_suffix("dpcm") {
        Some(n.trim().parse::<f32>().ok()? * 2.54 / env.dpi)
    } else {
        None
    }
}

fn media_range_matches(feature: &str, env: &Env) -> bool {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = feature.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' || c == '>' || c == '=' {
            if !cur.trim().is_empty() {
                tokens.push(cur.trim().to_string());
            }
            cur.clear();
            let mut op = c.to_string();
            if c != '=' && chars.peek() == Some(&'=') {
                op.push('=');
                chars.next();
            }
            tokens.push(op);
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        tokens.push(cur.trim().to_string());
    }

    let number = |t: &str| -> Option<f32> {
        match t {
            "width" => Some(env.width),
            "height" => Some(env.height),
            "aspect-ratio" => Some(env.width / env.height),
            "resolution" => Some(1.0),
            _ => {
                if t.contains('/') || t.parse::<f32>().is_ok() {
                    ratio(t)
                } else {
                    resolution(t, env).or_else(|| value::absolute_length_px(t, env))
                }
            }
        }
    };
    let cmp = |a: f32, op: &str, b: f32| match op {
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        ">=" => a >= b,
        "=" => (a - b).abs() < 0.01,
        _ => false,
    };

    if tokens.len() == 3 {
        match (number(&tokens[0]), number(&tokens[2])) {
            (Some(a), Some(b)) => cmp(a, &tokens[1], b),
            _ => false,
        }
    } else if tokens.len() == 5 {
        match (number(&tokens[0]), number(&tokens[2]), number(&tokens[4])) {
            (Some(a), Some(b), Some(c)) => cmp(a, &tokens[1], b) && cmp(b, &tokens[3], c),
            _ => false,
        }
    } else {
        false
    }
}

/// Splits at `sep` outside brackets and strings.
pub(crate) fn split_top(text: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            c if c == sep && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// Splits at the word `kw` standing alone, outside brackets.
fn split_keyword<'a>(text: &'a str, kw: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b' ' if depth == 0 => {
                let rest = &text[i + 1..];
                if rest.len() > kw.len()
                    && rest.is_char_boundary(kw.len())
                    && rest[..kw.len()].eq_ignore_ascii_case(kw)
                    && rest.as_bytes()[kw.len()] == b' '
                {
                    parts.push(&text[start..i]);
                    start = i + 1 + kw.len() + 1;
                    i = start;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&text[start..]);
    parts
}

// ----------------------------------------------------------------------------------------------
// @font-face.

fn font_face_of(declarations: &[Declaration<'_>]) -> Option<FontFace> {
    let mut family = None;
    let mut weight = (400u16, 400u16);
    let mut style = String::from("normal");
    let mut stretch = (100.0f32, 100.0f32);
    let mut sources = Vec::new();

    for d in declarations {
        match d.name.to_ascii_lowercase().as_str() {
            "font-family" => {
                family = Some(unquote(d.value.trim()).to_string());
            }
            "font-weight" => {
                let parts: Vec<&str> = d.value.split_whitespace().collect();
                let w = |t: &str| match t {
                    "normal" => Some(400u16),
                    "bold" => Some(700),
                    _ => t.parse::<f32>().ok().map(|n| n.clamp(1.0, 1000.0) as u16),
                };
                match parts.as_slice() {
                    [a] => {
                        if let Some(a) = w(a) {
                            weight = (a, a);
                        }
                    }
                    [a, b] => {
                        if let (Some(a), Some(b)) = (w(a), w(b)) {
                            weight = (a.min(b), a.max(b));
                        }
                    }
                    _ => {}
                }
            }
            "font-style" => {
                let first = d.value.split_whitespace().next().unwrap_or("normal");
                style = first.to_ascii_lowercase();
            }
            "font-stretch" => {
                let s = |t: &str| -> Option<f32> {
                    match t {
                        "ultra-condensed" => Some(50.0),
                        "extra-condensed" => Some(62.5),
                        "condensed" => Some(75.0),
                        "semi-condensed" => Some(87.5),
                        "normal" => Some(100.0),
                        "semi-expanded" => Some(112.5),
                        "expanded" => Some(125.0),
                        "extra-expanded" => Some(150.0),
                        "ultra-expanded" => Some(200.0),
                        _ => t.strip_suffix('%').and_then(|n| n.parse().ok()),
                    }
                };
                let parts: Vec<&str> = d.value.split_whitespace().collect();
                match parts.as_slice() {
                    [a] => {
                        if let Some(a) = s(a) {
                            stretch = (a, a);
                        }
                    }
                    [a, b] => {
                        if let (Some(a), Some(b)) = (s(a), s(b)) {
                            stretch = (a.min(b), a.max(b));
                        }
                    }
                    _ => {}
                }
            }
            "src" => {
                for entry in split_top(d.value, ',') {
                    let entry = entry.trim();
                    if !entry.to_ascii_lowercase().starts_with("url(") {
                        continue;
                    }
                    let close = match function_end(entry) {
                        Some(c) => c,
                        None => continue,
                    };
                    let url = unquote(entry[4..close].trim()).to_string();
                    let rest = entry[close + 1..].trim();
                    let format = if rest.to_ascii_lowercase().starts_with("format(") {
                        function_end(rest).map(|e| unquote(rest[7..e].trim()).to_ascii_lowercase())
                    } else {
                        None
                    };
                    sources.push(FontFaceSource { url, format });
                }
            }
            _ => {}
        }
    }

    let family = family?;
    if sources.is_empty() {
        return None;
    }
    Some(FontFace {
        family,
        weight,
        style,
        stretch,
        sources,
    })
}

/// The index of the `)` that closes the first `(` of `text`.
pub(crate) fn function_end(text: &str) -> Option<usize> {
    let open = text.find('(')?;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for (i, c) in text.char_indices().skip_while(|(i, _)| *i < open) {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn unquote(text: &str) -> &str {
    let t = text.trim();
    if t.len() >= 2 {
        let b = t.as_bytes();
        if (b[0] == b'"' && b[t.len() - 1] == b'"') || (b[0] == b'\'' && b[t.len() - 1] == b'\'') {
            return &t[1..t.len() - 1];
        }
    }
    t
}

/// Reads the size of the root `svg` into `env` (its `width`, `height`, `viewBox` and `font-size`).
pub(crate) fn fill_viewport(xml: &roxmltree::Document, env: &mut Env) {
    let root = xml.root_element();
    if root.tag_name().name() != "svg" {
        return;
    }

    if let Some(fs) = root.attribute("font-size").and_then(value::absolute_length_px_plain) {
        env.font_size = fs;
    }
    let probe = *env;
    let length = |name: &str| -> Option<f32> {
        let v = root.attribute(name)?;
        if v.trim().ends_with('%') {
            return None;
        }
        value::absolute_length_px(v, &probe).filter(|n| n.is_finite() && *n > 0.0)
    };

    let view_box = root.attribute("viewBox").and_then(|v| {
        let n: Vec<f32> = v
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        if n.len() == 4 && n[2] > 0.0 && n[3] > 0.0 {
            Some((n[2], n[3]))
        } else {
            None
        }
    });

    let width = length("width").or(view_box.map(|v| v.0)).unwrap_or(100.0);
    let height = length("height").or(view_box.map(|v| v.1)).unwrap_or(100.0);
    env.width = width;
    env.height = height;
    let (vw, vh) = view_box.unwrap_or((width, height));
    env.vb_width = vw;
    env.vb_height = vh;
}
