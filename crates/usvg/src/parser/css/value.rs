// Copyright 2025 the ReckTEK authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Property values: `var()`, `calc()` and its relatives, the units `svgtypes` does not know, and
//! colour functions are worked out here, so the rest of the parser sees the plain SVG 1.1 forms.
//!
//! A value that holds none of these is left alone (`needs_pass` says so with one scan), so a
//! document written in the old forms gives the tree it always gave.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::{color, split_top, DeclarationTokenizer, Env, StyleSheet};

/// Custom properties of each element that was asked about, by its node number.
pub(crate) type VarCache = RefCell<HashMap<u32, Rc<HashMap<String, String>>>>;

const MAX_DEPTH: u32 = 16;

/// The longest value `var()` may make.
const MAX_VALUE_BYTES: usize = 1 << 16;

/// Whether `value` may hold something this module rewrites.
pub(crate) fn needs_pass(v: &str, units: bool) -> bool {
    if !v.contains(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    if v.contains("var(") || v.contains("calc(") || v.contains("min(") || v.contains("max(") || v.contains("clamp(") {
        return true;
    }
    if v.contains('(') {
        let l = v.to_ascii_lowercase();
        for f in [
            "hwb(", "lab(", "lch(", "oklab(", "oklch(", "color(", "color-mix(", "light-dark(",
        ] {
            if l.contains(f) {
                return true;
            }
        }
        if (l.contains("rgb(") || l.contains("rgba(") || l.contains("hsl(") || l.contains("hsla("))
            && (l.contains('/') || !l.contains(',') || l.contains("deg") || l.contains("turn") || l.contains("rad") || l.contains("none"))
        {
            return true;
        }
        // The comma form with a percentage for the alpha: `rgba(0, 127, 0, 50%)`.
        if l.contains("rgb") || l.contains("hsl") {
            let mut rest = l.as_str();
            while let Some(open) = rest.find('(') {
                let tail = &rest[open + 1..];
                let close = tail.find(')').unwrap_or(tail.len());
                if color::percent_alpha(&tail[..close]) {
                    return true;
                }
                rest = &tail[close..];
            }
        }
    }
    if v.contains("urrentcolor") || v.contains("URRENTCOLOR") {
        return true;
    }
    units && has_new_unit(v)
}

const NEW_UNITS: [&str; 22] = [
    "rem", "vw", "vh", "vmin", "vmax", "vi", "vb", "svw", "svh", "lvw", "lvh", "dvw", "dvh", "ch", "Q", "lh", "rlh", "cap",
    "ic", "cqw", "cqh", "q",
];

fn has_new_unit(v: &str) -> bool {
    let b = v.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() || (b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            // A number must not be the tail of a word (`#1ch`, `a1ch`).
            let prev_ok = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'#' || b[i - 1] == b'_' || b[i - 1] == b'-' && i > 1 && b[i - 2].is_ascii_alphabetic());
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            // exponent
            if j < b.len() && (b[j] == b'e' || b[j] == b'E') && j + 1 < b.len() && (b[j + 1].is_ascii_digit() || b[j + 1] == b'-' || b[j + 1] == b'+') {
                let mut k = j + 1;
                if b[k] == b'-' || b[k] == b'+' {
                    k += 1;
                }
                if k < b.len() && b[k].is_ascii_digit() {
                    while k < b.len() && b[k].is_ascii_digit() {
                        k += 1;
                    }
                    j = k;
                }
            }
            let mut k = j;
            while k < b.len() && b[k].is_ascii_alphabetic() {
                k += 1;
            }
            if prev_ok && k > j && NEW_UNITS.contains(&&v[j..k]) {
                return true;
            }
            i = k.max(i + 1);
        } else {
            i += 1;
        }
    }
    false
}

/// The value of the property for this element, or `None` when it stays as written.
pub(crate) fn process(
    name: &str,
    value: &str,
    node: roxmltree::Node<'_, '_>,
    sheet: &StyleSheet<'_>,
) -> Option<String> {
    // Left off, values stay as written, as upstream reads them.
    if !sheet.env.modern_units {
        return None;
    }
    // Long values that are never CSS: path data and the like.
    if matches!(name, "d" | "points" | "id" | "class" | "href" | "xlink:href" | "viewBox" | "data") {
        return None;
    }
    let is_transform = matches!(name, "transform" | "gradientTransform" | "patternTransform");
    if !needs_pass(value, sheet.env.modern_units) && !(is_transform && transform_needs_rewrite(value)) {
        return None;
    }

    let mut current: std::borrow::Cow<'_, str> = std::borrow::Cow::Borrowed(value);
    let mut changed = false;

    if current.contains("var(") {
        let props = custom_props(node, sheet);
        if let Some(v) = substitute_vars(&current, &props, 0) {
            current = v.into();
            changed = true;
        }
    }

    let ctx = Ctx {
        env: sheet.env,
        node,
        name,
    };

    if let Some(v) = rewrite_math(&current, &ctx) {
        current = v.into();
        changed = true;
    }
    if sheet.env.modern_units {
        if let Some(v) = rewrite_units(&current, &ctx) {
            current = v.into();
            changed = true;
        }
    }
    if let Some(v) = color::rewrite(&current, sheet.env.dark) {
        current = v.into();
        changed = true;
    }
    if is_transform && transform_needs_rewrite(&current) {
        if let Some(v) = rewrite_transform(&current, &ctx) {
            current = v.into();
            changed = true;
        }
    }
    if is_color_property(name) && (current.contains("urrentcolor") || current.contains("URRENTCOLOR")) {
        let fixed = replace_ci(&current, "currentcolor", "currentColor");
        if fixed != *current {
            current = fixed.into();
            changed = true;
        }
    }

    if changed {
        Some(current.into_owned())
    } else {
        None
    }
}

fn is_color_property(name: &str) -> bool {
    matches!(name, "fill" | "stroke" | "stop-color" | "flood-color" | "lighting-color" | "color")
}

fn replace_ci(text: &str, from: &str, to: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let mut last = 0;
    let mut from_idx = 0;
    while let Some(p) = lower[from_idx..].find(from) {
        let at = from_idx + p;
        out.push_str(&text[last..at]);
        out.push_str(to);
        last = at + from.len();
        from_idx = last;
    }
    out.push_str(&text[last..]);
    out
}

// ----------------------------------------------------------------------------------------------
// Custom properties.

fn custom_props(node: roxmltree::Node<'_, '_>, sheet: &StyleSheet<'_>) -> Rc<HashMap<String, String>> {
    let id = node.id().get();
    if let Some(found) = sheet.vars.borrow().get(&id) {
        return found.clone();
    }

    let mut props: HashMap<String, String> = match node.parent_element() {
        Some(parent) => (*custom_props(parent, sheet)).clone(),
        None => HashMap::new(),
    };

    let mut important: Vec<String> = Vec::new();
    let mut set = |name: &str, value: &str, imp: bool, props: &mut HashMap<String, String>| {
        if !imp && important.iter().any(|n| n == name) {
            return;
        }
        if imp {
            important.push(name.to_string());
        }
        props.insert(name.to_string(), value.trim().to_string());
    };

    let element = super::xml::XmlNode(node);
    for rule in &sheet.rules {
        if rule.declarations.iter().any(|d| d.name.starts_with("--")) && rule.selector.matches(&element) {
            for d in &rule.declarations {
                if d.name.starts_with("--") {
                    set(d.name, d.value, d.important, &mut props);
                }
            }
        }
    }
    if let Some(style) = node.attribute("style") {
        for d in DeclarationTokenizer::from(style) {
            if d.name.starts_with("--") {
                set(d.name, d.value, d.important, &mut props);
            }
        }
    }

    let props = Rc::new(props);
    sheet.vars.borrow_mut().insert(id, props.clone());
    props
}

/// Replaces every `var()`. `None` when nothing was replaced or one could not be.
fn substitute_vars(text: &str, props: &HashMap<String, String>, depth: u32) -> Option<String> {
    if depth > MAX_DEPTH {
        return None;
    }

    let mut out = String::new();
    let mut last = 0;
    let mut search = 0;
    let mut any = false;

    while let Some(p) = text[search..].find("var(") {
        let start = search + p;
        // `var(` must not be the tail of a longer name.
        if start > 0 && (text.as_bytes()[start - 1].is_ascii_alphanumeric() || text.as_bytes()[start - 1] == b'-') {
            search = start + 4;
            continue;
        }
        let end = super::function_end(&text[start..])? + start;
        let inner = &text[start + 4..end];
        let args = split_first_comma(inner);
        let name = args.0.trim();

        let replacement = match props.get(name) {
            Some(v) if !v.is_empty() || args.1.is_none() => {
                // The property's own value may hold `var()`.
                if v.contains("var(") {
                    substitute_vars(v, props, depth + 1)?
                } else {
                    v.clone()
                }
            }
            _ => match args.1 {
                Some(fallback) => {
                    let fb = fallback.trim();
                    if fb.contains("var(") {
                        substitute_vars(fb, props, depth + 1)?
                    } else {
                        fb.to_string()
                    }
                }
                None => return None,
            },
        };

        // Properties that name each other twice over grow without end: stop them.
        if replacement.len() > MAX_VALUE_BYTES || out.len() > MAX_VALUE_BYTES {
            return None;
        }
        out.push_str(&text[last..start]);
        out.push_str(&replacement);
        last = end + 1;
        search = last;
        any = true;
    }

    if !any {
        return None;
    }
    out.push_str(&text[last..]);
    Some(out)
}

fn split_first_comma(text: &str) -> (&str, Option<&str>) {
    let parts = split_top(text, ',');
    if parts.len() == 1 {
        return (parts[0], None);
    }
    let first_len = parts[0].len();
    (parts[0], Some(&text[first_len + 1..]))
}

// ----------------------------------------------------------------------------------------------
// Math: calc(), min(), max(), clamp().

struct Ctx<'a, 'b, 'c> {
    env: Env,
    node: roxmltree::Node<'a, 'b>,
    name: &'c str,
}

impl Ctx<'_, '_, '_> {
    /// What 100% means for the property.
    fn percent_base(&self) -> f64 {
        let (w, h) = (self.env.vb_width as f64, self.env.vb_height as f64);
        match self.name {
            "x" | "cx" | "dx" | "fx" | "width" | "rx" | "x1" | "x2" | "refX" | "markerWidth" => w,
            "y" | "cy" | "dy" | "fy" | "height" | "ry" | "y1" | "y2" | "refY" | "markerHeight" => h,
            _ => ((w * w + h * h) / 2.0).sqrt(),
        }
    }

    /// The font size of the element in pixels, as far as attributes and `style` say.
    fn font_size(&self) -> f64 {
        let mut chain: Vec<roxmltree::Node> = Vec::new();
        let mut n = Some(self.node);
        while let Some(x) = n {
            if x.is_element() {
                chain.push(x);
            }
            n = x.parent();
        }
        let mut size = self.env.font_size as f64;
        for el in chain.iter().rev() {
            let mut text: Option<String> = el.attribute("font-size").map(|s| s.to_string());
            if let Some(style) = el.attribute("style") {
                for d in DeclarationTokenizer::from(style) {
                    if d.name == "font-size" {
                        text = Some(d.value.to_string());
                    }
                }
            }
            if let Some(t) = text {
                if let Some(px) = font_size_value(&t, size, &self.env) {
                    size = px;
                }
            }
        }
        size
    }
}

fn font_size_value(text: &str, parent: f64, env: &Env) -> Option<f64> {
    let t = text.trim();
    if let Some(n) = t.strip_suffix('%') {
        return Some(n.trim().parse::<f64>().ok()? * parent / 100.0);
    }
    let (num, unit) = split_number(t)?;
    Some(match unit {
        "" | "px" => num,
        "em" => num * parent,
        "rem" => num * env.font_size as f64,
        "ex" => num * parent * env.font_units[0] as f64,
        "ch" => num * parent * env.font_units[1] as f64,
        other => num * absolute_unit(other, env)?,
    })
}

/// Pixels in one `unit`, for the units that do not depend on the element.
fn absolute_unit(unit: &str, env: &Env) -> Option<f64> {
    // The units of CSS Values 3 and 4 beyond SVG 1.1 are for hosts that ask for them.
    if !env.modern_units
        && matches!(
            unit,
            "Q" | "q" | "rem" | "vw" | "svw" | "lvw" | "dvw" | "vi" | "cqw" | "vh" | "svh" | "lvh" | "dvh" | "vb" | "cqh" | "vmin" | "vmax"
        )
    {
        return None;
    }
    let dpi = env.dpi as f64;
    let (w, h) = (env.width as f64, env.height as f64);
    Some(match unit {
        "px" | "" => 1.0,
        "in" => dpi,
        "cm" => dpi / 2.54,
        "mm" => dpi / 25.4,
        "Q" | "q" => dpi / 101.6,
        "pt" => dpi / 72.0,
        "pc" => dpi / 6.0,
        "rem" => env.font_size as f64,
        "vw" | "svw" | "lvw" | "dvw" | "vi" | "cqw" => w / 100.0,
        "vh" | "svh" | "lvh" | "dvh" | "vb" | "cqh" => h / 100.0,
        "vmin" => w.min(h) / 100.0,
        "vmax" => w.max(h) / 100.0,
        _ => return None,
    })
}

/// A length for a media query: absolute units only.
pub(crate) fn absolute_length_px(text: &str, env: &Env) -> Option<f32> {
    let (num, unit) = split_number(text.trim())?;
    if unit == "em" {
        return Some((num * env.font_size as f64) as f32);
    }
    Some((num * absolute_unit(unit, env)?) as f32)
}

fn split_number(t: &str) -> Option<(f64, &str)> {
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
        i += 1;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        if k < b.len() && b[k].is_ascii_digit() {
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            i = k;
        }
    }
    let num: f64 = t[..i].parse().ok()?;
    Some((num, &t[i..]))
}

/// A value of a math expression: `num` plus lengths in pixels, in font sizes and in percent, plus an angle.
#[derive(Clone, Copy, Debug, Default)]
struct Val {
    num: f64,
    px: f64,
    em: f64,
    pct: f64,
    deg: f64,
}

impl Val {
    fn is_number(&self) -> bool {
        self.px == 0.0 && self.em == 0.0 && self.pct == 0.0 && self.deg == 0.0
    }

    fn scale(self, k: f64) -> Val {
        Val {
            num: self.num * k,
            px: self.px * k,
            em: self.em * k,
            pct: self.pct * k,
            deg: self.deg * k,
        }
    }

    fn add(self, o: Val) -> Val {
        Val {
            num: self.num + o.num,
            px: self.px + o.px,
            em: self.em + o.em,
            pct: self.pct + o.pct,
            deg: self.deg + o.deg,
        }
    }

    /// A single number to compare by.
    fn key(&self, ctx: &Ctx) -> f64 {
        self.num + self.px + self.em * ctx.font_size() + self.pct * ctx.percent_base() / 100.0 + self.deg
    }

    /// This kind of value with `key` as its size.
    fn like(self, key: f64, ctx: &Ctx) -> Val {
        let own = self.key(ctx);
        if own != 0.0 {
            self.scale(key / own)
        } else {
            Val { px: key, ..Val::default() }
        }
    }
}

struct Calc<'a, 'b, 'c, 'd> {
    s: &'d [u8],
    text: &'d str,
    pos: usize,
    ctx: &'d Ctx<'a, 'b, 'c>,
    depth: u32,
}

impl Calc<'_, '_, '_, '_> {
    fn ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn expr(&mut self) -> Option<Val> {
        let mut v = self.term()?;
        loop {
            self.ws();
            if self.pos >= self.s.len() {
                break;
            }
            match self.s[self.pos] {
                b'+' => {
                    self.pos += 1;
                    let r = self.term()?;
                    v = v.add(r);
                }
                b'-' => {
                    self.pos += 1;
                    let r = self.term()?;
                    v = v.add(r.scale(-1.0));
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn term(&mut self) -> Option<Val> {
        let mut v = self.factor()?;
        loop {
            self.ws();
            if self.pos >= self.s.len() {
                break;
            }
            match self.s[self.pos] {
                b'*' => {
                    self.pos += 1;
                    let r = self.factor()?;
                    v = if v.is_number() {
                        r.scale(v.num)
                    } else if r.is_number() {
                        v.scale(r.num)
                    } else {
                        return None;
                    };
                }
                b'/' => {
                    self.pos += 1;
                    let r = self.factor()?;
                    if !r.is_number() || r.num == 0.0 {
                        return None;
                    }
                    v = v.scale(1.0 / r.num);
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn factor(&mut self) -> Option<Val> {
        self.ws();
        if self.pos >= self.s.len() {
            return None;
        }
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let r = self.factor_inner();
        self.depth -= 1;
        r
    }

    fn factor_inner(&mut self) -> Option<Val> {
        let c = self.s[self.pos];
        match c {
            b'(' => {
                self.pos += 1;
                let v = self.expr()?;
                self.ws();
                if self.s.get(self.pos) != Some(&b')') {
                    return None;
                }
                self.pos += 1;
                Some(v)
            }
            b'+' => {
                self.pos += 1;
                self.factor()
            }
            b'-' if !self.s.get(self.pos + 1).map(|c| c.is_ascii_digit() || *c == b'.').unwrap_or(false) => {
                self.pos += 1;
                Some(self.factor()?.scale(-1.0))
            }
            b'0'..=b'9' | b'.' | b'-' => self.number(),
            c if c.is_ascii_alphabetic() => {
                let start = self.pos;
                while self.pos < self.s.len() && (self.s[self.pos].is_ascii_alphanumeric() || self.s[self.pos] == b'-') {
                    self.pos += 1;
                }
                let name = self.text[start..self.pos].to_ascii_lowercase();
                if self.s.get(self.pos) == Some(&b'(') {
                    self.pos += 1;
                    self.function(&name)
                } else {
                    match name.as_str() {
                        "pi" => Some(Val { num: std::f64::consts::PI, ..Val::default() }),
                        "e" => Some(Val { num: std::f64::consts::E, ..Val::default() }),
                        "infinity" => Some(Val { num: f64::INFINITY, ..Val::default() }),
                        _ => None,
                    }
                }
            }
            _ => None,
        }
    }

    fn number(&mut self) -> Option<Val> {
        let rest = &self.text[self.pos..];
        let (num, unit) = split_number(rest)?;
        let consumed_number = rest.len() - unit.len();
        let unit_len = if unit.starts_with('%') {
            1
        } else {
            unit.bytes().take_while(|c| c.is_ascii_alphabetic()).count()
        };
        let unit = &unit[..unit_len];
        self.pos += consumed_number + unit_len;

        let env = &self.ctx.env;
        let mut v = Val::default();
        match unit {
            "" => v.num = num,
            "%" => v.pct = num,
            "em" => v.em = num,
            "ex" => v.em = num * env.font_units[0] as f64,
            "ch" if env.modern_units => v.em = num * env.font_units[1] as f64,
            "lh" | "rlh" if env.modern_units => v.em = num * env.font_units[2] as f64,
            "cap" if env.modern_units => v.em = num * 0.7,
            "ic" if env.modern_units => v.em = num,
            "deg" => v.deg = num,
            "grad" => v.deg = num * 0.9,
            "rad" => v.deg = num.to_degrees(),
            "turn" => v.deg = num * 360.0,
            other => v.px = num * absolute_unit(other, env)?,
        }
        Some(v)
    }

    fn args(&mut self) -> Option<Vec<Val>> {
        let mut out = Vec::new();
        loop {
            let v = self.expr()?;
            out.push(v);
            self.ws();
            match self.s.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b')') => {
                    self.pos += 1;
                    return Some(out);
                }
                _ => return None,
            }
        }
    }

    fn function(&mut self, name: &str) -> Option<Val> {
        let ctx = self.ctx;
        let args = self.args()?;
        let num = |v: f64| Val { num: v, ..Val::default() };
        let angle = |v: &Val| -> f64 {
            if v.is_number() {
                v.num
            } else {
                v.deg.to_radians()
            }
        };
        let one = |args: &Vec<Val>| -> Option<Val> { if args.len() == 1 { Some(args[0]) } else { None } };
        let r = match name {
            "calc" => one(&args)?,
            "min" | "max" => {
                let mut best = *args.first()?;
                for a in &args[1..] {
                    let (ka, kb) = (a.key(ctx), best.key(ctx));
                    if (name == "min" && ka < kb) || (name == "max" && ka > kb) {
                        best = *a;
                    }
                }
                best
            }
            "clamp" => {
                if args.len() != 3 {
                    return None;
                }
                let (lo, mid, hi) = (args[0], args[1], args[2]);
                let k = mid.key(ctx);
                if k < lo.key(ctx) {
                    lo
                } else if k > hi.key(ctx) {
                    // Max wins over min when they cross.
                    hi
                } else {
                    mid
                }
            }
            "abs" => {
                let v = one(&args)?;
                if v.key(ctx) < 0.0 { v.scale(-1.0) } else { v }
            }
            "sign" => num(one(&args)?.key(ctx).signum()),
            "sqrt" => num(one(&args)?.num.sqrt()),
            "pow" => {
                if args.len() != 2 {
                    return None;
                }
                num(libm::pow(args[0].num, args[1].num))
            }
            "exp" => num(libm::exp(one(&args)?.num)),
            "log" => match args.len() {
                1 => num(libm::log(args[0].num)),
                2 => num(libm::log(args[0].num) / libm::log(args[1].num)),
                _ => return None,
            },
            "hypot" => {
                let first = *args.first()?;
                let sum: f64 = args.iter().map(|a| a.key(ctx).powi(2)).sum();
                first.like(sum.sqrt(), ctx)
            }
            "sin" => num(libm::sin(angle(&one(&args)?))),
            "cos" => num(libm::cos(angle(&one(&args)?))),
            "tan" => num(libm::tan(angle(&one(&args)?))),
            "asin" => Val { deg: libm::asin(one(&args)?.num).to_degrees(), ..Val::default() },
            "acos" => Val { deg: libm::acos(one(&args)?.num).to_degrees(), ..Val::default() },
            "atan" => Val { deg: libm::atan(one(&args)?.num).to_degrees(), ..Val::default() },
            "atan2" => {
                if args.len() != 2 {
                    return None;
                }
                Val { deg: libm::atan2(args[0].key(ctx), args[1].key(ctx)).to_degrees(), ..Val::default() }
            }
            "mod" | "rem" => {
                if args.len() != 2 {
                    return None;
                }
                let (a, b) = (args[0].key(ctx), args[1].key(ctx));
                if b == 0.0 {
                    return None;
                }
                let v = if name == "mod" { a - b * (a / b).floor() } else { a % b };
                args[0].like(v, ctx)
            }
            "round" => {
                // round([strategy,] value, step)
                let (strategy, rest) = match args.first() {
                    _ => ("nearest", &args[..]),
                };
                if rest.len() != 2 {
                    return None;
                }
                let (a, step) = (rest[0].key(ctx), rest[1].key(ctx));
                if step == 0.0 {
                    return None;
                }
                let q = a / step;
                let q = match strategy {
                    _ => q.round(),
                };
                rest[0].like(q * step, ctx)
            }
            _ => return None,
        };
        if [r.num, r.px, r.em, r.pct, r.deg].iter().any(|v| !v.is_finite()) {
            return None;
        }
        Some(r)
    }
}

fn format_number(v: f64) -> String {
    let rounded = (v * 1e6).round() / 1e6;
    if rounded == 0.0 {
        "0".to_string()
    } else {
        format!("{}", rounded)
    }
}

/// The value as one number with a unit that `svgtypes` reads.
fn emit(v: Val, ctx: &Ctx) -> Option<String> {
    let kinds = [v.px != 0.0, v.em != 0.0, v.pct != 0.0, v.deg != 0.0, v.num != 0.0]
        .iter()
        .filter(|k| **k)
        .count();
    if kinds <= 1 {
        return Some(if v.em != 0.0 {
            format!("{}em", format_number(v.em))
        } else if v.pct != 0.0 {
            format!("{}%", format_number(v.pct))
        } else if v.deg != 0.0 {
            format!("{}deg", format_number(v.deg))
        } else if v.px != 0.0 {
            format!("{}px", format_number(v.px))
        } else {
            format_number(v.num)
        });
    }
    if v.num != 0.0 || v.deg != 0.0 {
        return None;
    }
    // Lengths of several kinds: pixels.
    let px = v.px + v.em * ctx.font_size() + v.pct * ctx.percent_base() / 100.0;
    Some(format!("{}px", format_number(px)))
}

/// Replaces `calc()`, `min()`, `max()` and `clamp()` calls by their value.
fn rewrite_math(text: &str, ctx: &Ctx) -> Option<String> {
    rewrite_math_at(text, ctx, 0)
}

fn rewrite_math_at(text: &str, ctx: &Ctx, depth: u32) -> Option<String> {
    if depth > 32 {
        return None;
    }
    let b = text.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut changed = false;
    let mut i = 0;

    while i < b.len() {
        if b[i].is_ascii_alphabetic() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-' || b[i - 1] == b'_' || b[i - 1] == b'#')) {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
                i += 1;
            }
            if i < b.len() && b[i] == b'(' {
                let name = text[start..i].to_ascii_lowercase();
                let end = match super::function_end(&text[start..]) {
                    Some(e) => start + e,
                    None => break,
                };
                if matches!(name.as_str(), "calc" | "min" | "max" | "clamp") {
                    let call = &text[start..=end];
                    let mut calc = Calc {
                        s: call.as_bytes(),
                        text: call,
                        pos: 0,
                        ctx,
                        depth: 0,
                    };
                    if let Some(v) = calc.expr() {
                        if calc.pos == call.len() {
                            if let Some(s) = emit(v, ctx) {
                                out.push_str(&text[last..start]);
                                out.push_str(&s);
                                last = end + 1;
                                changed = true;
                            }
                        }
                    }
                    i = end + 1;
                    continue;
                }
                // Another function: look inside for calls.
                let inner = &text[i + 1..end];
                if let Some(rewritten) = rewrite_math_at(inner, ctx, depth + 1) {
                    out.push_str(&text[last..=i]);
                    out.push_str(&rewritten);
                    last = end;
                    changed = true;
                }
                i = end + 1;
                continue;
            }
            continue;
        }
        i += 1;
    }

    if !changed {
        return None;
    }
    out.push_str(&text[last..]);
    Some(out)
}

// ----------------------------------------------------------------------------------------------
// Units.

/// Writes `rem`, `vw`, `vh`, `vmin`, `vmax`, `ch`, `Q` and friends as pixels or `em`.
fn rewrite_units(text: &str, ctx: &Ctx) -> Option<String> {
    if !has_new_unit(text) {
        return None;
    }

    let b = text.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut changed = false;
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() || (b[i] == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            let prev_ok = i == 0
                || !(b[i - 1].is_ascii_alphanumeric()
                    || b[i - 1] == b'#'
                    || b[i - 1] == b'_'
                    || (b[i - 1] == b'-' && i > 1 && b[i - 2].is_ascii_alphabetic()));
            let (num, unit) = match split_number(&text[i..]) {
                Some(x) => x,
                None => {
                    i += 1;
                    continue;
                }
            };
            let num_len = text[i..].len() - unit.len();
            let unit_len = unit.bytes().take_while(|c| c.is_ascii_alphabetic()).count();
            let unit = &unit[..unit_len];
            let after = i + num_len + unit_len;
            if prev_ok && NEW_UNITS.contains(&unit) {
                let rep = match unit {
                    "ch" | "ic" => Some(format!(
                        "{}em",
                        format_number(num * if unit == "ch" { ctx.env.font_units[1] as f64 } else { 1.0 })
                    )),
                    "lh" | "rlh" => Some(format!("{}em", format_number(num * ctx.env.font_units[2] as f64))),
                    "cap" => Some(format!("{}em", format_number(num * 0.7))),
                    other => absolute_unit(other, &ctx.env).map(|k| format!("{}", format_number(num * k))),
                };
                if let Some(r) = rep {
                    out.push_str(&text[last..i]);
                    out.push_str(&r);
                    last = after;
                    changed = true;
                }
            }
            i = after.max(i + 1);
        } else {
            i += 1;
        }
    }

    if !changed {
        return None;
    }
    out.push_str(&text[last..]);
    Some(out)
}

/// A font size such as `16px` or `1.5em` (relative to nothing) in pixels, for the root.
pub(crate) fn absolute_length_px_plain(text: &str) -> Option<f32> {
    let env = Env::default();
    let (num, unit) = split_number(text.trim())?;
    if unit == "em" || unit == "%" || unit == "rem" {
        return None;
    }
    Some((num * absolute_unit(unit, &env)?) as f32)
}

// ----------------------------------------------------------------------------------------------
// CSS transforms.

const SVG_TRANSFORM_FUNCTIONS: [&str; 6] = ["matrix", "translate", "scale", "rotate", "skewX", "skewY"];

/// Whether a transform is written in more than SVG 1.1's plain numbers: units, other functions, `calc`.
fn transform_needs_rewrite(v: &str) -> bool {
    let b = v.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'%' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'%') {
                i += 1;
            }
            let word = &v[start..i];
            // The `e` of an exponent follows a digit.
            let after_digit = start > 0 && (b[start - 1].is_ascii_digit() || b[start - 1] == b'.');
            let exponent = after_digit
                && (word.starts_with('e') || word.starts_with('E'))
                && word[1..].bytes().all(|c| c.is_ascii_digit());
            if !(exponent || SVG_TRANSFORM_FUNCTIONS.contains(&word)) {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// One transform argument: a number, a length in pixels or an angle in degrees.
#[derive(Clone, Copy)]
enum Arg {
    Number(f64),
    Length(f64),
    Angle(f64),
}

fn transform_arg(token: &str, axis_is_x: bool, ctx: &Ctx) -> Option<Arg> {
    let t = token.trim();
    let (num, unit) = split_number(t)?;
    Some(match unit {
        "" => Arg::Number(num),
        "deg" => Arg::Angle(num),
        "grad" => Arg::Angle(num * 0.9),
        "rad" => Arg::Angle(num.to_degrees()),
        "turn" => Arg::Angle(num * 360.0),
        "%" => Arg::Length(num * if axis_is_x { ctx.env.vb_width } else { ctx.env.vb_height } as f64 / 100.0),
        "em" => Arg::Length(num * ctx.font_size()),
        "ex" => Arg::Length(num * ctx.font_size() * ctx.env.font_units[0] as f64),
        "ch" => Arg::Length(num * ctx.font_size() * ctx.env.font_units[1] as f64),
        other => Arg::Length(num * absolute_unit(other, &ctx.env)?),
    })
}

fn as_length(a: Arg) -> f64 {
    match a {
        Arg::Number(n) | Arg::Length(n) | Arg::Angle(n) => n,
    }
}

fn as_degrees(a: Arg) -> Option<f64> {
    match a {
        Arg::Angle(n) => Some(n),
        // A bare zero is an angle too.
        Arg::Number(n) if n == 0.0 => Some(0.0),
        _ => None,
    }
}

fn as_scale(token: &str) -> Option<f64> {
    let t = token.trim();
    if let Some(p) = t.strip_suffix('%') {
        return Some(p.trim().parse::<f64>().ok()? / 100.0);
    }
    t.parse().ok()
}

/// CSS transform functions written as SVG's, with units gone.
fn rewrite_transform(text: &str, ctx: &Ctx) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let open = rest.find('(')?;
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let close = super::function_end(rest)?;
        let inner = &rest[open + 1..close];
        rest = rest[close + 1..].trim_start_matches(|c: char| c == ',' || c.is_whitespace());

        let args: Vec<&str> = split_top(inner, ',')
            .into_iter()
            .flat_map(|p| p.split_whitespace().collect::<Vec<_>>())
            .collect();
        let f = |n: f64| format_number(n);

        match name {
            "translate" | "translate3d" => {
                let x = transform_arg(args.first()?, true, ctx)?;
                let y = match args.get(1) {
                    Some(a) => as_length(transform_arg(a, false, ctx)?),
                    None => 0.0,
                };
                out.push(format!("translate({} {})", f(as_length(x)), f(y)));
            }
            "translateX" => out.push(format!(
                "translate({} 0)",
                f(as_length(transform_arg(args.first()?, true, ctx)?))
            )),
            "translateY" => out.push(format!(
                "translate(0 {})",
                f(as_length(transform_arg(args.first()?, false, ctx)?))
            )),
            "translateZ" => {}
            "scale" | "scale3d" => {
                let x = as_scale(args.first()?)?;
                let y = match args.get(1) {
                    Some(a) => as_scale(a)?,
                    None => x,
                };
                out.push(format!("scale({} {})", f(x), f(y)));
            }
            "scaleX" => out.push(format!("scale({} 1)", f(as_scale(args.first()?)?))),
            "scaleY" => out.push(format!("scale(1 {})", f(as_scale(args.first()?)?))),
            "scaleZ" => {}
            "rotate" | "rotateZ" => {
                let a = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                out.push(format!("rotate({})", f(a)));
            }
            "rotate3d" => {
                if args.len() != 4 {
                    return None;
                }
                let x = args[0].parse::<f64>().ok()?;
                let y = args[1].parse::<f64>().ok()?;
                let z = args[2].parse::<f64>().ok()?;
                let a = as_degrees(transform_arg(args[3], true, ctx)?)?;
                if x == 0.0 && y == 0.0 && z != 0.0 {
                    out.push(format!("rotate({})", f(a * z.signum())));
                } else if y == 0.0 && z == 0.0 && x != 0.0 {
                    out.push(format!("scale(1 {})", f(libm::cos(a.to_radians()))));
                } else if x == 0.0 && z == 0.0 && y != 0.0 {
                    out.push(format!("scale({} 1)", f(libm::cos(a.to_radians()))));
                }
            }
            "rotateX" => {
                let a = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                out.push(format!("scale(1 {})", f(libm::cos(a.to_radians()))));
            }
            "rotateY" => {
                let a = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                out.push(format!("scale({} 1)", f(libm::cos(a.to_radians()))));
            }
            "skew" => {
                let ax = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                let ay = match args.get(1) {
                    Some(a) => as_degrees(transform_arg(a, true, ctx)?)?,
                    None => 0.0,
                };
                out.push(format!(
                    "matrix(1 {} {} 1 0 0)",
                    f(libm::tan(ay.to_radians())),
                    f(libm::tan(ax.to_radians()))
                ));
            }
            "skewX" => {
                let a = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                out.push(format!("skewX({})", f(a)));
            }
            "skewY" => {
                let a = as_degrees(transform_arg(args.first()?, true, ctx)?)?;
                out.push(format!("skewY({})", f(a)));
            }
            "matrix" => {
                if args.len() != 6 {
                    return None;
                }
                let n: Option<Vec<f64>> = args.iter().map(|a| a.parse::<f64>().ok()).collect();
                let n = n?;
                out.push(format!("matrix({})", n.iter().map(|v| f(*v)).collect::<Vec<_>>().join(" ")));
            }
            "matrix3d" => {
                if args.len() != 16 {
                    return None;
                }
                let n: Option<Vec<f64>> = args.iter().map(|a| a.parse::<f64>().ok()).collect();
                let n = n?;
                let pick = [n[0], n[1], n[4], n[5], n[12], n[13]];
                out.push(format!("matrix({})", pick.iter().map(|v| f(*v)).collect::<Vec<_>>().join(" ")));
            }
            "perspective" => {}
            _ => return None,
        }
    }
    if out.is_empty() {
        // Nothing that draws: the identity.
        return Some("matrix(1 0 0 1 0 0)".to_string());
    }
    Some(out.join(" "))
}
