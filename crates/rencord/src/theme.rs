//! Vencord / BetterDiscord theme translator.
//!
//! Discord themes are CSS, and most of what they change is a set of CSS custom
//! properties (`--background-primary`, `--text-normal`, …). RustCord has no
//! CSS engine, but it can read those variables, resolve `var()`, `calc()`,
//! `hsl()` and friends, and map the results onto its native palette. The
//! font a theme names is read too (`font-family`, `--font-primary`) and
//! looked up among the PC's fonts by the app. Layout rules (sizes,
//! background images) can't be translated.

use std::collections::{BTreeMap, HashMap};

pub type Rgba = [u8; 4];

/// (slot, human label, CSS variables in priority order)
pub const SLOTS: &[(&str, &str, &[&str])] = &[
    ("bg_primary", "Chat background", &["--background-primary", "--background-base-lower", "--bg-base-primary", "--chat-background-default", "--bg-overlay-chat", "--bg-4", "--background-shading"]),
    ("bg_secondary", "Channel list", &["--background-secondary", "--background-base-lowest", "--background-base-low", "--bg-base-secondary", "--bg-3", "--card-shading"]),
    ("bg_secondary_alt", "User panel", &["--background-secondary-alt", "--bg-base-tertiary", "--bg-2", "--user-popout-overlay"]),
    ("bg_tertiary", "Server list", &["--background-tertiary", "--background-base-lowest", "--bg-base-tertiary", "--bg-overlay-app-frame", "--bg-4", "--bg-1"]),
    ("bg_floating", "Menus & popups", &["--background-floating", "--background-surface-high", "--background-surface-higher", "--background-surface-highest", "--bg-surface-overlay", "--popout-shading", "--bg-2"]),
    ("surface_high", "Raised panels", &["--background-surface-high", "--background-surface-higher", "--bg-surface-raised", "--popout-shading", "--bg-2"]),
    ("border_subtle", "Hairline borders", &["--border-subtle", "--border-faint", "--border-normal", "--border", "--bg-mod-subtle", "--background-modifier-accent"]),
    ("bg_hover", "Hovered item", &["--background-modifier-hover", "--bg-mod-faint", "--hover", "--background-modifier-accent"]),
    ("bg_selected", "Selected item", &["--background-modifier-selected", "--bg-mod-strong", "--active", "--background-modifier-active"]),
    ("bg_message_hover", "Hovered message", &["--background-message-hover", "--message-hover"]),
    ("bg_mentioned", "Mentioned message", &["--background-mentioned", "--mention-background", "--mention"]),
    ("input_bg", "Message box", &["--channeltextarea-background", "--input-background", "--bg-base-secondary", "--bg-3", "--bg-2"]),
    ("text_normal", "Text", &["--text-normal", "--text-default", "--text-primary", "--text-2", "--text-3"]),
    ("text_muted", "Muted text", &["--text-muted", "--text-secondary", "--text-4", "--text-5"]),
    ("header_primary", "Headings", &["--header-primary", "--text-strong", "--text-1"]),
    ("header_secondary", "Subheadings", &["--header-secondary", "--text-subtle", "--text-3"]),
    ("channel_default", "Default channels", &["--channels-default", "--channel-color", "--interactive-normal", "--text-4"]),
    ("interactive_normal", "Channel names", &["--interactive-normal", "--interactive-icon-default", "--channel-color", "--text-3"]),
    ("interactive_hover", "Hovered channel", &["--interactive-hover", "--interactive-icon-hover", "--channel-hover", "--text-2"]),
    ("interactive_active", "Selected channel", &["--interactive-active", "--interactive-icon-active", "--channel-selected", "--text-1"]),
    ("interactive_muted", "Muted channel", &["--interactive-muted", "--text-5"]),
    ("text_link", "Links", &["--text-link", "--text-brand", "--accent-2", "--url-color"]),
    ("accent", "Accent", &["--brand-experiment", "--brand-500", "--brand-560", "--brand-400", "--bg-brand", "--brand-experiment-500", "--button-filled-brand-background", "--accent-1", "--accent-2", "--accent-3", "--main-color"]),
    ("danger", "Danger", &["--status-danger", "--text-danger", "--red-400", "--red-430", "--button-danger-background"]),
];

/// BetterDiscord / Vencord JSDoc `@meta` fields parsed from the leading comment block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeMeta {
    pub name: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub source: Option<String>,
}

/// Extract `@name`, `@author`, `@version`, `@description`, `@source` from BetterDiscord/Vencord comments.
pub fn parse_meta(css: &str) -> ThemeMeta {
    let mut meta = ThemeMeta::default();
    let Some(start) = css.find("/**") else { return meta };
    let rest = &css[start + 3..];
    let block = rest.find("*/").map_or(rest, |end| &rest[..end]);
    for line in block.lines() {
        let trimmed = line.trim().trim_start_matches('*').trim();
        let Some(tag) = trimmed.strip_prefix('@') else { continue };
        let Some((k, v)) = tag.split_once(char::is_whitespace) else { continue };
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        let target = match k.to_ascii_lowercase().as_str() {
            "name" => &mut meta.name,
            "author" => &mut meta.author,
            "version" => &mut meta.version,
            "description" => &mut meta.description,
            "source" | "website" => &mut meta.source,
            _ => continue,
        };
        if target.is_none() {
            *target = Some(val.to_string());
        }
    }
    meta
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportTarget {
    Https(String),
    Local(String),
}

#[derive(Clone, Debug, Default)]
pub struct Palette(pub BTreeMap<&'static str, Rgba>);

impl Palette {
    pub fn get(&self, slot: &str) -> Option<Rgba> {
        self.0.get(slot).copied()
    }
}

#[derive(Clone, Debug)]
pub struct Mapped {
    pub slot: &'static str,
    pub label: &'static str,
    pub variable: String,
    pub color: Rgba,
}

#[derive(Clone, Debug, Default)]
pub struct Translation {
    pub palette: Palette,
    pub mapped: Vec<Mapped>,
    pub variables_found: usize,
    pub warnings: Vec<String>,
    pub fonts: Fonts,
    pub meta: ThemeMeta,
}

/// Extract safe `@import` targets (`https://` URLs and safe relative `.css` paths).
pub fn extract_all_imports(css: &str) -> Vec<ImportTarget> {
    let css = strip_comments(css);
    let mut out = Vec::new();
    for part in css.split("@import").skip(1) {
        let part = part.trim_start();
        let rest = part.strip_prefix("url(").unwrap_or(part).trim_start();
        let quote = rest.chars().next();
        let raw: String = match quote {
            Some(q @ ('"' | '\'')) => rest[1..].chars().take_while(|c| *c != q).collect(),
            _ => rest.chars().take_while(|c| !matches!(c, ')' | ';' | ' ' | '\t' | '\n' | '\r')).collect(),
        };
        let url = raw.trim();
        if url.starts_with("https://") {
            out.push(ImportTarget::Https(url.to_string()));
        } else if is_safe_local_import(url) {
            out.push(ImportTarget::Local(url.to_string()));
        }
    }
    out
}

fn is_safe_local_import(path: &str) -> bool {
    if path.is_empty()
        || path.contains("://")
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.starts_with("//")
        || path.contains('\\')
    {
        return false;
    }
    let clean = path.split(['?', '#']).next().unwrap_or(path);
    !clean.is_empty()
        && clean.to_ascii_lowercase().ends_with(".css")
        && !clean.split('/').any(|seg| seg == "..")
}

/// URLs from `@import` rules, for the client to fetch and prepend.
pub fn extract_imports(css: &str) -> Vec<String> {
    extract_all_imports(css)
        .into_iter()
        .filter_map(|t| match t {
            ImportTarget::Https(u) => Some(u),
            ImportTarget::Local(_) => None,
        })
        .collect()
}

pub fn translate(css: &str) -> Translation {
    translate_for(css, false)
}

pub fn translate_for(css: &str, light: bool) -> Translation {
    let meta = parse_meta(css);
    let css = strip_comments(css);
    let vars = collect_vars(&css, light);
    let mut t = Translation { variables_found: vars.len(), fonts: collect_fonts(&css, &vars, light), meta, ..Default::default() };

    for (slot, label, candidates) in SLOTS {
        for var in *candidates {
            let Some(raw) = vars.get(*var) else { continue };
            let resolved = resolve(raw, &vars, 0);
            match parse_color(&resolved) {
                Some(color) => {
                    t.palette.0.insert(slot, color);
                    t.mapped.push(Mapped { slot, label, variable: var.to_string(), color });
                    break;
                }
                None => t.warnings.push(format!("{var}: couldn't read \"{}\" as a color", raw.trim())),
            }
        }
    }
    t
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn is_root_like(selector: &str, light: bool) -> bool {
    let s = selector.to_ascii_lowercase();
    let has_light = s.contains(".theme-light");
    let has_dark = [".theme-dark", ".theme-darker", ".theme-midnight", ".theme-amoled"].iter().any(|k| s.contains(k));
    if light {
        let root = [":root", "html", "body", ".visual-refresh", ".theme-light"].iter().any(|k| s.contains(k));
        let dark_only = has_dark && !has_light;
        root && !dark_only
    } else {
        let root = [":root", "html", "body", ".visual-refresh", ".theme-dark", ".theme-darker", ".theme-midnight", ".theme-amoled"]
            .iter()
            .any(|k| s.contains(k));
        let light_only = has_light && !has_dark;
        root && !light_only
    }
}

/// Calls `f(selector, declarations)` for every innermost rule block, in
/// order (the rules inside `@media` and the like included).
fn each_rule(css: &str, mut f: impl FnMut(&str, &str)) {
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut selector_start = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                // Find matching '}' for an innermost block (no nested '{').
                let body_start = i + 1;
                let mut j = body_start;
                while j < bytes.len() && bytes[j] != b'}' && bytes[j] != b'{' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'}' {
                    f(&css[selector_start..i], &css[body_start..j]);
                    i = j + 1;
                    selector_start = i;
                    continue;
                }
                // A block containing nested blocks (@media etc): descend.
                selector_start = i + 1;
            }
            b'}' => selector_start = i + 1,
            _ => {}
        }
        i += 1;
    }
}

/// A rule's declarations: (property, value without `!important`).
fn declarations(body: &str) -> impl Iterator<Item = (&str, &str)> {
    body.split(';').filter_map(|decl| decl.split_once(':')).map(|(name, value)| (name.trim(), value.trim().trim_end_matches("!important").trim()))
}

/// Custom properties declared in root-like rule blocks. Later wins.
fn collect_vars(css: &str, light: bool) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    each_rule(css, |selector, body| {
        if is_root_like(selector, light) {
            for (name, value) in declarations(body).filter(|(name, _)| name.starts_with("--")) {
                vars.insert(name.to_string(), value.to_string());
            }
        }
    });
    vars
}

/// The fonts a theme asks for, as `font-family` lists in CSS order, before
/// anything is looked up. Empty: RustCord's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fonts {
    /// The text font.
    pub text: Vec<String>,
    /// Code blocks and `inline code` (`--font-code`).
    pub code: Vec<String>,
}

/// The theme's fonts. `* { font-family }` sets every element's font and
/// wins; then `--font-primary` (`--font-display` without it), the one
/// Discord's own rules use; a `font-family` on `html`, `body` or `:root` comes
/// last, as Discord's rules set most elements' font over it.
fn collect_fonts(css: &str, vars: &HashMap<String, String>, light: bool) -> Fonts {
    let (mut every, mut root) = (None, None);
    each_rule(css, |selector, body| {
        let every_element = selector.split(',').map(str::trim).any(|s| s == "*" || s.ends_with(" *"));
        if !every_element && !is_root_like(selector, light) {
            return;
        }
        for (_, value) in declarations(body).filter(|(name, _)| name.eq_ignore_ascii_case("font-family")) {
            *(if every_element { &mut every } else { &mut root }) = Some(value.to_string());
        }
    });
    let var = |names: &[&str]| names.iter().find_map(|n| vars.get(*n)).cloned();
    let list = |value: Option<String>| value.map(|v| families(&resolve(&v, vars, 0))).unwrap_or_default();
    Fonts { text: list(every.or_else(|| var(&["--font-primary", "--font-display"])).or(root)), code: list(var(&["--font-code"])) }
}

/// `"Fira Sans", Arial, sans-serif` → its families, unquoted. At most 16,
/// each at most 64 bytes long (a font's name, not a paragraph).
fn families(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |name: &str| {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() && name.len() <= 64 && out.len() < 16 {
            out.push(name);
        }
    };
    let (mut current, mut quote) = (String::new(), None);
    for c in list.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, ',') => {
                push(&current);
                current.clear();
            }
            (None, c) => current.push(c),
        }
    }
    push(&current);
    out
}

/// Index of the ')' matching the '(' just before `start`.
fn matching_paren(s: &str, start: usize) -> Option<usize> {
    let mut depth = 1;
    for (i, c) in s[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A resolved value longer than this is cut off: a theme whose variables
/// expand into each other many times over can't eat the memory.
const MAX_RESOLVED: usize = 4096;

/// Most `var()`s one value may substitute, counting those inside the
/// variables it uses: variables that fan out into each other (ten uses of the
/// next, twelve deep) would otherwise take hours while staying short.
const MAX_SUBSTITUTIONS: u32 = 2000;

/// Substitute `var(--x, fallback)` recursively. A variable that (through
/// others) refers to itself, nesting deeper than 12, or a value that needs
/// more than [`MAX_SUBSTITUTIONS`] resolves to nothing, as in a browser: a
/// theme can't make this loop or grow without end.
fn resolve(value: &str, vars: &HashMap<String, String>, depth: u8) -> String {
    let mut budget = MAX_SUBSTITUTIONS;
    resolve_in(value, vars, depth, &mut Vec::new(), &mut budget)
}

fn resolve_in<'a>(value: &str, vars: &'a HashMap<String, String>, depth: u8, stack: &mut Vec<&'a str>, budget: &mut u32) -> String {
    if depth > 12 {
        return String::new();
    }
    let mut out = value.to_string();
    while let Some(pos) = out.find("var(") {
        if out.len() > MAX_RESOLVED || *budget == 0 {
            return String::new();
        }
        *budget -= 1;
        let inner_start = pos + 4;
        let Some(end) = matching_paren(&out, inner_start) else { break };
        let inner = &out[inner_start..end];
        // Split at the first top-level comma.
        let mut level = 0;
        let mut split = None;
        for (i, c) in inner.char_indices() {
            match c {
                '(' => level += 1,
                ')' => level -= 1,
                ',' if level == 0 => {
                    split = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let (name, fallback) = match split {
            Some(i) => (inner[..i].trim(), Some(inner[i + 1..].trim())),
            None => (inner.trim(), None),
        };
        let replacement = match vars.get_key_value(name) {
            Some(_) if stack.iter().any(|s| *s == name) => String::new(),
            Some((key, v)) => {
                stack.push(key.as_str());
                let r = resolve_in(v, vars, depth + 1, stack, budget);
                stack.pop();
                r
            }
            None => fallback.map(|f| resolve_in(f, vars, depth + 1, stack, budget)).unwrap_or_default(),
        };
        out.replace_range(pos..=end, &replacement);
    }
    out
}

/// Evaluate every `calc(...)` in `s` to a plain number (keeping `%`/`deg`).
fn eval_calcs(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(pos) = out.find("calc(") {
        let Some(end) = matching_paren(&out, pos + 5) else { break };
        let inner = out[pos + 5..end].to_string();
        let replacement = match Calc::new(&inner).eval() {
            Some((v, unit)) => format!("{v}{unit}"),
            None => inner,
        };
        out.replace_range(pos..=end, &replacement);
    }
    out
}

struct Calc<'a> {
    s: &'a [u8],
    i: usize,
    /// How many parentheses deep the parser is (it recurses per level).
    depth: u8,
}

impl<'a> Calc<'a> {
    fn new(s: &'a str) -> Self {
        Self { s: s.as_bytes(), i: 0, depth: 0 }
    }

    fn eval(mut self) -> Option<(f64, &'static str)> {
        let v = self.expr()?;
        self.ws();
        (self.i == self.s.len()).then_some(v)
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn expr(&mut self) -> Option<(f64, &'static str)> {
        let (mut v, mut unit) = self.term()?;
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.i) else { return Some((v, unit)) };
            if op != b'+' && op != b'-' {
                return Some((v, unit));
            }
            self.i += 1;
            let (r, u) = self.term()?;
            v = if op == b'+' { v + r } else { v - r };
            if unit.is_empty() {
                unit = u;
            }
        }
    }

    fn term(&mut self) -> Option<(f64, &'static str)> {
        let (mut v, mut unit) = self.factor()?;
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.i) else { return Some((v, unit)) };
            if op != b'*' && op != b'/' {
                return Some((v, unit));
            }
            self.i += 1;
            let (r, u) = self.factor()?;
            v = if op == b'*' { v * r } else if r != 0.0 { v / r } else { return None };
            if unit.is_empty() {
                unit = u;
            }
        }
    }

    fn factor(&mut self) -> Option<(f64, &'static str)> {
        self.ws();
        if self.s.get(self.i) == Some(&b'(') {
            // No real theme nests this far; a hostile one mustn't run the
            // stack out.
            if self.depth >= 32 {
                return None;
            }
            self.i += 1;
            self.depth += 1;
            let v = self.expr()?;
            self.depth -= 1;
            self.ws();
            if self.s.get(self.i) != Some(&b')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let start = self.i;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            self.i += 1;
        }
        let num: f64 = std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()?;
        let unit_start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphabetic() || self.s[self.i] == b'%') {
            self.i += 1;
        }
        let unit = match &self.s[unit_start..self.i] {
            b"%" => "%",
            b"deg" => "deg",
            _ => "",
        };
        Some((num, unit))
    }
}

/// Parse a CSS color. Supports hex, `rgb[a]()`, `hsl[a]()`, `hwb()`, `oklab()`,
/// `oklch()`, `color-mix()`, and common named colors.
pub fn parse_color(input: &str) -> Option<Rgba> {
    parse_color_depth(input, 0)
}

fn parse_color_depth(input: &str, depth: u8) -> Option<Rgba> {
    // Longer than any colour is written: not worth the parsing.
    if input.len() > 1024 || depth > 4 {
        return None;
    }
    let s = eval_calcs(input.trim()).to_ascii_lowercase();
    let s = s.trim();

    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(named) = named_color(s) {
        return Some(named);
    }

    let open = s.find('(')?;
    let func = &s[..open];
    let close = s.rfind(')')?;
    let body = &s[open + 1..close];

    if func == "color-mix" {
        return parse_color_mix(body, depth + 1);
    }

    let args: Vec<&str> = body
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|a| !a.is_empty())
        .collect();
    if args.len() < 3 {
        return None;
    }
    let alpha = match args.get(3) {
        Some(a) => parse_alpha(a)?,
        None => 255,
    };

    match func {
        "rgb" | "rgba" => {
            let ch = |a: &str| -> Option<u8> {
                Some(if let Some(p) = a.strip_suffix('%') {
                    (p.parse::<f64>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8
                } else {
                    a.parse::<f64>().ok()?.round().clamp(0.0, 255.0) as u8
                })
            };
            Some([ch(args[0])?, ch(args[1])?, ch(args[2])?, alpha])
        }
        "hsl" | "hsla" => {
            let h = parse_angle_deg(args[0])?;
            let pct = |a: &str| a.trim_end_matches('%').parse::<f64>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0));
            let (r, g, b) = hsl_to_rgb(h, pct(args[1])?, pct(args[2])?);
            Some([r, g, b, alpha])
        }
        "hwb" => {
            let h = parse_angle_deg(args[0])?;
            let pct = |a: &str| a.trim_end_matches('%').parse::<f64>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0));
            let (r, g, b) = hwb_to_rgb(h, pct(args[1])?, pct(args[2])?);
            Some([r, g, b, alpha])
        }
        "oklab" => {
            let l = parse_oklab_l(args[0])?;
            let a = parse_oklab_ab(args[1], 0.4)?;
            let b = parse_oklab_ab(args[2], 0.4)?;
            let (r, g, b_out) = oklab_to_srgb(l, a, b);
            Some([r, g, b_out, alpha])
        }
        "oklch" => {
            let l = parse_oklab_l(args[0])?;
            let c = parse_oklab_ab(args[1], 0.4)?.max(0.0);
            let h_rad = parse_angle_deg(args[2])?.to_radians();
            let (r, g, b_out) = oklab_to_srgb(l, c * h_rad.cos(), c * h_rad.sin());
            Some([r, g, b_out, alpha])
        }
        _ => None,
    }
}

fn named_color(s: &str) -> Option<Rgba> {
    Some(match s {
        "transparent" => [0, 0, 0, 0],
        "black" => [0, 0, 0, 255],
        "white" => [255, 255, 255, 255],
        "red" => [255, 0, 0, 255],
        "lime" => [0, 255, 0, 255],
        "blue" => [0, 0, 255, 255],
        "yellow" => [255, 255, 0, 255],
        "cyan" | "aqua" => [0, 255, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255, 255],
        "silver" => [192, 192, 192, 255],
        "gray" | "grey" => [128, 128, 128, 255],
        "maroon" => [128, 0, 0, 255],
        "olive" => [128, 128, 0, 255],
        "green" => [0, 128, 0, 255],
        "purple" => [128, 0, 128, 255],
        "teal" => [0, 128, 128, 255],
        "navy" => [0, 0, 128, 255],
        "orange" => [255, 165, 0, 255],
        "orangered" => [255, 69, 0, 255],
        "coral" => [255, 127, 80, 255],
        "salmon" => [250, 128, 114, 255],
        "tomato" => [255, 99, 71, 255],
        "gold" => [255, 215, 0, 255],
        "pink" => [255, 192, 203, 255],
        "hotpink" => [255, 105, 180, 255],
        "deeppink" => [255, 20, 147, 255],
        "violet" => [238, 130, 238, 255],
        "indigo" => [75, 0, 130, 255],
        "royalblue" => [65, 105, 225, 255],
        "dodgerblue" => [30, 144, 255, 255],
        "deepskyblue" => [0, 191, 255, 255],
        "skyblue" => [135, 206, 235, 255],
        "turquoise" => [64, 224, 208, 255],
        "springgreen" => [0, 255, 127, 255],
        "crimson" => [220, 20, 60, 255],
        _ => return None,
    })
}

fn parse_angle_deg(a: &str) -> Option<f64> {
    if let Some(v) = a.strip_suffix("deg") {
        v.parse().ok()
    } else if let Some(v) = a.strip_suffix("turn") {
        Some(v.parse::<f64>().ok()? * 360.0)
    } else if let Some(v) = a.strip_suffix("rad") {
        Some(v.parse::<f64>().ok()?.to_degrees())
    } else if let Some(v) = a.strip_suffix("grad") {
        Some(v.parse::<f64>().ok()? * 0.9)
    } else {
        a.parse().ok()
    }
}

fn parse_oklab_l(a: &str) -> Option<f64> {
    match a.strip_suffix('%') {
        Some(p) => Some((p.parse::<f64>().ok()? / 100.0).clamp(0.0, 1.0)),
        None => Some(a.parse::<f64>().ok()?.clamp(0.0, 1.0)),
    }
}

fn parse_oklab_ab(a: &str, pct_scale: f64) -> Option<f64> {
    match a.strip_suffix('%') {
        Some(p) => Some((p.parse::<f64>().ok()? / 100.0) * pct_scale),
        None => a.parse::<f64>().ok(),
    }
}

fn hwb_to_rgb(h: f64, w: f64, b: f64) -> (u8, u8, u8) {
    let sum = w + b;
    let (w, b) = if sum >= 1.0 { (w / sum, b / sum) } else { (w, b) };
    let (r, g, bl) = hsl_to_rgb(h, 1.0, 0.5);
    let mix = |v: u8| (((v as f64 / 255.0) * (1.0 - w - b) + w).clamp(0.0, 1.0) * 255.0).round() as u8;
    (mix(r), mix(g), mix(bl))
}

/// Standard OKLab → linear sRGB → sRGB conversion (Bjorn Ottosson).
fn oklab_to_srgb(l: f64, a: f64, b: f64) -> (u8, u8, u8) {
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r_lin = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
    let g_lin = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
    let b_lin = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3;
    let to_srgb = |c: f64| -> u8 {
        let c = c.clamp(0.0, 1.0);
        let gamma = if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (gamma * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (to_srgb(r_lin), to_srgb(g_lin), to_srgb(b_lin))
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut level = 0i32;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            ',' if level == 0 => {
                parts.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].trim());
    parts
}

fn parse_mix_component(part: &str, depth: u8) -> Option<(Rgba, Option<f64>)> {
    let part = part.trim();
    // Optional trailing percentage (outside parentheses), e.g. `red 25%` or `25% red`.
    let mut tokens: Vec<&str> = Vec::new();
    let mut level = 0i32;
    let mut start = 0;
    for (i, c) in part.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            w if w.is_whitespace() && level == 0 => {
                let tok = part[start..i].trim();
                if !tok.is_empty() {
                    tokens.push(tok);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = part[start..].trim();
    if !last.is_empty() {
        tokens.push(last);
    }
    match tokens.as_slice() {
        [color] => Some((parse_color_depth(color, depth)?, None)),
        [a, b] => {
            if let Some(pct) = b.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()) {
                Some((parse_color_depth(a, depth)?, Some(pct.clamp(0.0, 100.0) / 100.0)))
            } else if let Some(pct) = a.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()) {
                Some((parse_color_depth(b, depth)?, Some(pct.clamp(0.0, 100.0) / 100.0)))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_color_mix(body: &str, depth: u8) -> Option<Rgba> {
    let parts = split_top_level_commas(body);
    if parts.len() != 3 || !parts[0].starts_with("in ") {
        return None;
    }
    let (c1, p1) = parse_mix_component(parts[1], depth)?;
    let (c2, p2) = parse_mix_component(parts[2], depth)?;
    let (w1, w2) = match (p1, p2) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, 1.0 - a),
        (None, Some(b)) => (1.0 - b, b),
        (None, None) => (0.5, 0.5),
    };
    let sum = w1 + w2;
    if sum <= 0.0 {
        return None;
    }
    let (t1, t2) = (w1 / sum, w2 / sum);
    let mix = |a: u8, b: u8| ((a as f64 * t1 + b as f64 * t2).round().clamp(0.0, 255.0)) as u8;
    Some([mix(c1[0], c2[0]), mix(c1[1], c2[1]), mix(c1[2], c2[2]), mix(c1[3], c2[3])])
}

fn parse_alpha(a: &str) -> Option<u8> {
    let v = match a.strip_suffix('%') {
        Some(p) => p.parse::<f64>().ok()? / 100.0,
        None => a.parse::<f64>().ok()?,
    };
    Some((v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|d| d * 17);
    let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        3 => Some([digit(0)?, digit(1)?, digit(2)?, 255]),
        4 => Some([digit(0)?, digit(1)?, digit(2)?, digit(3)?]),
        6 => Some([pair(0)?, pair(2)?, pair(4)?, 255]),
        8 => Some([pair(0)?, pair(2)?, pair(4)?, pair(6)?]),
        _ => None,
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let c = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    (c(hue(h + 1.0 / 3.0)), c(hue(h)), c(hue(h - 1.0 / 3.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#11223380"), Some([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(parse_color("rgba(10, 20, 30, 0.5)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("rgb(10 20 30 / 50%)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("hsl(0, 100%, 50%)"), Some([255, 0, 0, 255]));
        assert_eq!(parse_color("hsl(220 calc(1*7.7%) 22.9% / 1)"), Some([54, 57, 63, 255]));
    }

    #[test]
    fn hostile_values_are_given_up_on() {
        // Variables that fan out while staying empty: 10^12 substitutions
        // without the budget.
        let mut vars: HashMap<String, String> =
            (0..12).map(|i| (format!("--e{i}"), format!("var(--e{}) ", i + 1).repeat(10).trim().to_string())).collect();
        vars.insert("--e12".into(), String::new());
        let started = std::time::Instant::now();
        assert_eq!(resolve("var(--e0)", &vars, 0).trim(), "");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // Parentheses nested past what the stack would hold.
        let deep = format!("calc({}1{})", "(".repeat(200), ")".repeat(200));
        assert_eq!(parse_color(&deep), None);
        assert_eq!(Calc::new(&format!("{}1{}", "(".repeat(100), ")".repeat(100))).eval(), None);
        assert_eq!(parse_color(&format!("calc({}1{})", "(".repeat(100_000), ")".repeat(100_000))), None);
    }

    #[test]
    fn self_referring_and_exploding_variables_resolve_quickly() {
        let vars: HashMap<String, String> = [
            ("--loop", "var(--loop)"),
            ("--a", "var(--b)"),
            ("--b", "var(--a) red"),
            ("--x0", "var(--x1) var(--x1) var(--x1) var(--x1)"),
            ("--x1", "var(--x2) var(--x2) var(--x2) var(--x2)"),
            ("--x2", "var(--x3) var(--x3) var(--x3) var(--x3)"),
            ("--x3", "var(--x4) var(--x4) var(--x4) var(--x4)"),
            ("--x4", "var(--x5) var(--x5) var(--x5) var(--x5)"),
            ("--x5", "var(--x6) var(--x6) var(--x6) var(--x6)"),
            ("--x6", "#123456"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let started = std::time::Instant::now();
        assert_eq!(resolve("var(--loop)", &vars, 0), "");
        assert_eq!(resolve("var(--a)", &vars, 0).trim(), "red");
        assert!(resolve("var(--x0)", &vars, 0).len() <= MAX_RESOLVED + 64);
        assert_eq!(resolve("var(--missing, blue)", &vars, 0), "blue");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // The one-liner from the audit no longer hangs.
        let t = translate(":root{--background-primary: var(--background-primary)}");
        assert!(t.variables_found >= 1);
        assert!(extract_imports("@import url('http://evil.example/x.css');").is_empty());
    }

    #[test]
    fn translates_vencord_style_theme() {
        let css = r#"
            @import url("https://example.com/base.css");
            /* comment { --background-primary: red; } */
            :root { --saturation-factor: 1; --primary-630-hsl: 220 calc(var(--saturation-factor, 1)*7.7%) 22.9%; }
            .theme-dark {
                --background-primary: hsl(var(--primary-630-hsl) / 1) !important;
                --text-normal: #e0e0e0;
                --brand-experiment: var(--my-accent, #ff00ff);
            }
            .theme-light { --background-secondary: #ffffff; }
            @media (min-width: 10px) { :root { --background-tertiary: rgb(1,2,3); } }
        "#;
        assert_eq!(extract_imports(css), vec!["https://example.com/base.css"]);
        let t = translate(css);
        assert_eq!(t.palette.get("bg_primary"), Some([54, 57, 63, 255]));
        assert_eq!(t.palette.get("text_normal"), Some([0xe0, 0xe0, 0xe0, 255]));
        assert_eq!(t.palette.get("accent"), Some([255, 0, 255, 255]));
        assert_eq!(t.palette.get("bg_tertiary"), Some([1, 2, 3, 255]));
        assert_eq!(t.palette.get("bg_secondary"), None, "light-only rules are ignored");
        assert_eq!(t.fonts, Fonts::default(), "no font named");
    }

    #[test]
    fn reads_the_font_a_theme_names() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // The QuickCSS of issue #45.
        let t = translate(r#"* { font-family: "FreeSerif", Helvetica, Arial, sans-serif; }"#);
        assert_eq!(t.fonts.text, list(&["FreeSerif", "Helvetica", "Arial", "sans-serif"]));
        // Discord's own variables, through var() and with !important.
        let t = translate(":root { --my-font: 'Fira Sans'; --font-primary: var(--my-font), sans-serif !important; --font-code: Consolas; }");
        assert_eq!((t.fonts.text, t.fonts.code), (list(&["Fira Sans", "sans-serif"]), list(&["Consolas"])));
        // `*` wins over --font-primary, which wins over body; later wins.
        let t = translate("body { font-family: A; } :root { --font-primary: B; } * { font-family: C; } * { font-family: D; }");
        assert_eq!(t.fonts.text, list(&["D"]));
        let t = translate("body { font-family: A; } .theme-light { --font-primary: B; }");
        assert_eq!(t.fonts.text, list(&["A"]));
        // Rules for other elements don't set RustCord's font.
        assert!(translate(".message { font-family: A; } h1 { font-family: B }").fonts.text.is_empty());
        // Names stay names: whitespace folded, the absurd dropped.
        assert_eq!(families(&format!("  Comic   Sans MS ,, {} ", "x".repeat(65))), list(&["Comic Sans MS"]));
        assert_eq!(families(&"a,".repeat(40)).len(), 16);
    }

    #[test]
    fn parses_bd_meta_and_local_vs_remote_imports() {
        let css = r#"
            /**
             * @name Midnight Glass
             * @author refact0r
             * @version 1.2.3
             * @description Clean theme
             * @source https://github.com/example/midnight
             */
            @import url("https://example.com/base.css");
            @import "./parts/colors.css";
            @import "../escape.css";
            @import "/abs/nope.css";
            @import url("http://insecure.example/x.css");
        "#;
        let meta = parse_meta(css);
        assert_eq!(meta.name.as_deref(), Some("Midnight Glass"));
        assert_eq!(meta.author.as_deref(), Some("refact0r"));
        assert_eq!(meta.version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.description.as_deref(), Some("Clean theme"));
        assert_eq!(meta.source.as_deref(), Some("https://github.com/example/midnight"));
        assert_eq!(
            extract_all_imports(css),
            vec![
                ImportTarget::Https("https://example.com/base.css".into()),
                ImportTarget::Local("./parts/colors.css".into()),
            ]
        );
    }

    #[test]
    fn translates_modern_css_colors_light_mode_and_bd_tokens() {
        assert_eq!(parse_color("oklch(0.65 0.15 250 / 0.5)").map(|c| c[3]), Some(128));
        assert!(parse_color("oklab(0.5 -0.1 0.1)").is_some());
        assert_eq!(parse_color("hwb(0 0% 0%)"), Some([255, 0, 0, 255]));
        assert_eq!(parse_color("color-mix(in srgb, #ff0000 50%, #0000ff)"), Some([128, 0, 128, 255]));
        assert_eq!(parse_color("crimson"), Some([220, 20, 60, 255]));

        let css = r#"
            .theme-light { --bg-4: #f2f3f5; --text-1: #060607; --border-subtle: #d0d0d5; }
            .theme-dark { --bg-4: #111214; --text-1: #ffffff; --accent-2: #7289da; }
        "#;
        let light = translate_for(css, true);
        assert_eq!(light.palette.get("bg_primary"), Some([0xf2, 0xf3, 0xf5, 255]));
        assert_eq!(light.palette.get("header_primary"), Some([0x06, 0x06, 0x07, 255]));
        assert_eq!(light.palette.get("border_subtle"), Some([0xd0, 0xd0, 0xd5, 255]));
        let dark = translate_for(css, false);
        assert_eq!(dark.palette.get("bg_primary"), Some([0x11, 0x12, 0x14, 255]));
        assert_eq!(dark.palette.get("accent"), Some([0x72, 0x89, 0xda, 255]));
    }
}
