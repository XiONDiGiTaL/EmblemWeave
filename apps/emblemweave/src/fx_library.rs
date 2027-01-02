//! ReShade FX shader library: discovery, parsing and native compatibility
//! classification for `.fx` effects.
//!
//! This is a parser and library manager, not a general ReShade FX compiler.
//! It reads effect definitions, parameters, textures, samplers and technique
//! passes, reports per-file errors, and identifies the effects that
//! EmblemWeave can run natively:
//!
//! * `EW_Vivid` maps to the runtime's colour controls (contrast, saturation,
//!   black level), which implement the same display-referred maths.
//! * `EW_RetroCRT` and `EW_GameBoy` map to native single-pass ports in the
//!   runtime's output shader (`[picture] effect`).
//!
//! Every other effect is reported as requiring an external ReShade-FX-capable
//! layer (for example an installed vkShade or vkBasalt layer managed on the
//! Graphics page). The parser never claims that an arbitrary `.fx` file can
//! run natively, and a missing include or unsupported feature is reported per
//! effect instead of hiding the whole library.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxCompat {
    NativeControls,
    NativeEffect,
    NeedsExternalLayer,
    Unsupported,
    Error,
}

impl Default for FxCompat {
    fn default() -> Self {
        FxCompat::Unsupported
    }
}

impl FxCompat {
    pub fn label(self) -> &'static str {
        match self {
            FxCompat::NativeControls => "Native controls",
            FxCompat::NativeEffect => "Native effect",
            FxCompat::NeedsExternalLayer => "External layer only",
            FxCompat::Unsupported => "Unsupported",
            FxCompat::Error => "Parse error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FxError {
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FxParam {
    pub name: String,
    pub ty: String,
    pub default: f32,
    pub default_raw: String,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub step: Option<f32>,
    pub ui_type: String,
    pub label: String,
    pub tooltip: String,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FxPass {
    pub name: String,
    pub pixel_shader: String,
    pub vertex_shader: String,
    pub blend_enable: Option<bool>,
    pub render_target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FxTechnique {
    pub name: String,
    pub label: String,
    pub tooltip: String,
    pub passes: Vec<FxPass>,
}

/// The native implementation an effect maps to, when one exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeEffect {
    Vivid,
    RetroCrt,
    GameBoy,
}

impl NativeEffect {
    pub fn label(self) -> &'static str {
        match self {
            NativeEffect::Vivid => "Vivid (colour controls)",
            NativeEffect::RetroCrt => "Retro CRT",
            NativeEffect::GameBoy => "Game Boy",
        }
    }

    /// The `[picture] effect` value in `emblemweave.ini`; Vivid uses the generic
    /// colour controls instead of a single-pass effect.
    pub fn config_word(self) -> &'static str {
        match self {
            NativeEffect::Vivid => "none",
            NativeEffect::RetroCrt => "retro_crt",
            NativeEffect::GameBoy => "gameboy",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FxEffect {
    pub path: PathBuf,
    pub name: String,
    pub techniques: Vec<FxTechnique>,
    pub params: Vec<FxParam>,
    pub textures: Vec<String>,
    pub depth_textures: Vec<String>,
    pub samplers: Vec<String>,
    pub includes: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<FxError>,
    pub compat: FxCompat,
    pub native_map: Option<NativeEffect>,
    pub summary: String,
    pub lines: usize,
}

impl FxEffect {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty() || self.compat == FxCompat::Error
    }

    pub fn pass_count(&self) -> usize {
        self.techniques.iter().map(|t| t.passes.len()).sum()
    }

    pub fn is_native(&self) -> bool {
        matches!(
            self.compat,
            FxCompat::NativeControls | FxCompat::NativeEffect
        )
    }

    pub fn param(&self, name: &str) -> Option<&FxParam> {
        self.params.iter().find(|p| p.name == name)
    }
}

// ---- lexer ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Ident,
    Number,
    Str,
    Punct,
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    text: String,
    line: usize,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let chars: Vec<char> = source.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        if in_str {
            out.push(chars[i]);
            if chars[i] == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if chars[i] == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if chars[i] == '"' {
            in_str = true;
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            if i + 1 < chars.len() {
                i += 2;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn lex(source: &str, macros: &HashMap<String, String>) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '"' {
            let start = i;
            let start_line = line;
            i += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    match chars[i + 1] {
                        '0' => text.push('\0'),
                        'n' => text.push('\n'),
                        't' => text.push('\t'),
                        '"' => text.push('"'),
                        '\\' => text.push('\\'),
                        other => text.push(other),
                    }
                    if chars[i + 1] == '\n' {
                        line += 1;
                    }
                    i += 2;
                    continue;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                text.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            let _ = start;
            tokens.push(Token {
                kind: Kind::Str,
                text,
                line: start_line,
            });
            continue;
        }
        if is_ident_start(c) {
            let start_line = line;
            let mut text = String::new();
            while i < chars.len() && is_ident_char(chars[i]) {
                text.push(chars[i]);
                i += 1;
            }
            if let Some(replacement) = macros.get(&text) {
                let mut sub = lex(replacement, &HashMap::new());
                for t in &mut sub {
                    t.line = start_line;
                }
                tokens.extend(sub);
            } else {
                tokens.push(Token {
                    kind: Kind::Ident,
                    text,
                    line: start_line,
                });
            }
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let start_line = line;
            let mut text = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || chars[i] == '.'
                    || ((chars[i] == '+' || chars[i] == '-')
                        && !text.is_empty()
                        && (text.ends_with('e') || text.ends_with('E'))))
            {
                text.push(chars[i]);
                i += 1;
            }
            tokens.push(Token {
                kind: Kind::Number,
                text,
                line: start_line,
            });
            continue;
        }
        let start_line = line;
        let mut text = String::new();
        text.push(c);
        i += 1;
        if i < chars.len() {
            let pair: String = [c, chars[i]].iter().collect();
            if matches!(
                pair.as_str(),
                "==" | "!=" | "<=" | ">=" | "&&" | "||" | "<<" | ">>" | "+=" | "-=" | "*=" | "/="
            ) {
                text = pair;
                i += 1;
            }
        }
        tokens.push(Token {
            kind: Kind::Punct,
            text,
            line: start_line,
        });
    }
    tokens
}

// ---- preprocessor --------------------------------------------------------------------------------------

struct Preprocessed {
    text: String,
    includes: Vec<String>,
    warnings: Vec<String>,
    missing_include: bool,
}

fn preprocess(
    path: &Path,
    source: &str,
    out: &mut Preprocessed,
    depth: usize,
    seen: &mut BTreeSet<PathBuf>,
) {
    if depth > 6 {
        out.warnings
            .push("include depth exceeded (6); included files were not parsed".into());
        return;
    }
    let stripped = strip_comments(source);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut macros = HashMap::new();
    let mut kept = String::new();
    for (idx, raw) in stripped.lines().enumerate() {
        let line = raw.trim_start();
        if let Some(rest) = line.strip_prefix('#') {
            let rest = rest.trim();
            if let Some(arg) = rest.strip_prefix("include") {
                let arg = arg.trim();
                let name = if let Some(s) = arg.strip_prefix('"') {
                    s.split('"').next().unwrap_or("")
                } else if let Some(s) = arg.strip_prefix('<') {
                    s.split('>').next().unwrap_or("")
                } else {
                    ""
                };
                if name.is_empty() {
                    out.warnings
                        .push(format!("line {}: empty #include", idx + 1));
                    kept.push('\n');
                    continue;
                }
                out.includes.push(name.to_string());
                let inc = dir.join(name);
                if inc.is_file() {
                    if let Ok(canon) = std::fs::canonicalize(&inc) {
                        if seen.insert(canon) {
                            if let Ok(text) = std::fs::read_to_string(&inc) {
                                preprocess(&inc, &text, out, depth + 1, seen);
                            }
                        }
                    } else {
                        out.warnings.push(format!(
                            "line {}: include '{name}' could not be resolved",
                            idx + 1
                        ));
                        out.missing_include = true;
                    }
                } else {
                    out.warnings.push(format!(
                        "line {}: include '{name}' not found beside the effect",
                        idx + 1
                    ));
                    out.missing_include = true;
                }
                kept.push('\n');
                continue;
            }
            if let Some(def) = rest.strip_prefix("define") {
                let def = def.trim();
                let mut parts = def.splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or("").trim();
                let value = parts.next().unwrap_or("1").trim();
                if !name.is_empty() && !name.contains('(') {
                    macros.insert(name.to_string(), value.to_string());
                } else {
                    out.warnings.push(format!(
                        "line {}: function-like #define is not evaluated by the native parser",
                        idx + 1
                    ));
                }
                kept.push('\n');
                continue;
            }
            // Keep conditional lines out of the token stream but report them: the native parser sees every branch.
            if rest.starts_with("if")
                || rest.starts_with("else")
                || rest.starts_with("endif")
                || rest.starts_with("undef")
            {
                out.warnings.push(format!(
                    "line {}: preprocessor directive '#{}' is not evaluated by the native parser",
                    idx + 1,
                    rest.split_whitespace().next().unwrap_or("")
                ));
            } else {
                out.warnings.push(format!(
                    "line {}: unsupported preprocessor directive '#{}'",
                    idx + 1,
                    rest.split_whitespace().next().unwrap_or("")
                ));
            }
            kept.push('\n');
            continue;
        }
        kept.push_str(raw);
        kept.push('\n');
    }
    out.text.push_str(&kept);
}

// ---- parser --------------------------------------------------------------------------------------------

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    errors: Vec<FxError>,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }
    fn peek_text(&self) -> &str {
        self.peek().map(|t| t.text.as_str()).unwrap_or("")
    }
    fn next(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.at).cloned();
        if t.is_some() {
            self.at += 1;
        }
        t
    }
    fn eat(&mut self, text: &str) -> bool {
        if self.peek_text() == text {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn line(&self) -> usize {
        self.peek().map(|t| t.line).unwrap_or(0)
    }
    fn err(&mut self, message: impl Into<String>) {
        let line = self.line();
        let message = message.into();
        if self.errors.len() < 16
            && !self
                .errors
                .iter()
                .any(|e| e.line == line && e.message == message)
        {
            self.errors.push(FxError { line, message });
        }
    }
    fn expect(&mut self, text: &str, what: &str) -> bool {
        if self.eat(text) {
            true
        } else {
            let got = self.peek_text().to_string();
            self.err(format!(
                "expected {what}, found '{}'",
                if got.is_empty() {
                    "end of file"
                } else {
                    got.as_str()
                }
            ));
            false
        }
    }
    /// Skips a balanced block starting at the opening token (which is consumed here).
    fn skip_block(&mut self, open: &str, close: &str) {
        if !self.eat(open) {
            return;
        }
        let start_line = self.line();
        let mut depth = 1usize;
        while let Some(t) = self.next() {
            if t.text == open {
                depth += 1;
            } else if t.text == close {
                depth -= 1;
                if depth == 0 {
                    return;
                }
            }
        }
        self.errors.push(FxError {
            line: start_line,
            message: format!("unclosed '{open}' block (missing '{close}')"),
        });
    }
    fn skip_statement(&mut self) {
        while let Some(t) = self.next() {
            if t.text == ";" {
                return;
            }
            if t.text == "{" {
                self.at -= 1;
                self.skip_block("{", "}");
                return;
            }
        }
    }
    /// Reads tokens until a top-level ';' or the start of a block and returns them.
    fn expression_until(&mut self, stop: &[&str]) -> Vec<Token> {
        let mut out = Vec::new();
        let mut depth = 0i32;
        while let Some(t) = self.peek().cloned() {
            if depth == 0 && stop.contains(&t.text.as_str()) {
                break;
            }
            if t.text == "(" || t.text == "[" || t.text == "{" {
                depth += 1;
            } else if t.text == ")" || t.text == "]" || t.text == "}" {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            out.push(t);
            self.at += 1;
        }
        out
    }
    fn parse_annotations(&mut self) -> HashMap<String, (Vec<Token>, usize)> {
        let mut out = HashMap::new();
        if self.peek_text() != "<" {
            return out;
        }
        self.at += 1;
        while let Some(t) = self.peek().cloned() {
            if t.text == ">" {
                self.at += 1;
                break;
            }
            if t.text == ";" {
                self.at += 1;
                continue;
            }
            if t.kind != Kind::Ident {
                self.at += 1;
                continue;
            }
            let key = t.text.clone();
            let line = t.line;
            self.at += 1;
            if !self.eat("=") {
                self.skip_annotation_item();
                continue;
            }
            let value = self.expression_until(&[";", ">"]);
            out.insert(key.to_lowercase(), (value, line));
            self.eat(";");
        }
        out
    }
    fn skip_annotation_item(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            if depth == 0 && (t.text == ";" || t.text == ">") {
                self.eat(";");
                return;
            }
            if t.text == "(" || t.text == "[" || t.text == "{" {
                depth += 1;
            } else if t.text == ")" || t.text == "]" || t.text == "}" {
                depth -= 1;
            }
            self.at += 1;
        }
    }
}

fn annotation_string(tokens: &[Token]) -> String {
    tokens
        .iter()
        .filter(|t| t.kind == Kind::Str || t.kind == Kind::Ident || t.kind == Kind::Number)
        .map(|t| t.text.clone())
        .collect::<Vec<_>>()
        .join(" ")
}

fn eval_expr(tokens: &[Token]) -> Option<f32> {
    struct Eval<'a> {
        t: &'a [Token],
        at: usize,
    }
    impl<'a> Eval<'a> {
        fn peek(&self) -> Option<&Token> {
            self.t.get(self.at)
        }
        fn expr(&mut self) -> Option<f32> {
            let mut v = self.term()?;
            loop {
                if self.peek().map(|t| t.text.as_str()) == Some("+") {
                    self.at += 1;
                    v += self.term()?;
                } else if self.peek().map(|t| t.text.as_str()) == Some("-") {
                    self.at += 1;
                    v -= self.term()?;
                } else {
                    break;
                }
            }
            Some(v)
        }
        fn term(&mut self) -> Option<f32> {
            let mut v = self.unary()?;
            loop {
                if self.peek().map(|t| t.text.as_str()) == Some("*") {
                    self.at += 1;
                    v *= self.unary()?;
                } else if self.peek().map(|t| t.text.as_str()) == Some("/") {
                    self.at += 1;
                    let d = self.unary()?;
                    if d == 0.0 {
                        return None;
                    }
                    v /= d;
                } else {
                    break;
                }
            }
            Some(v)
        }
        fn unary(&mut self) -> Option<f32> {
            if self.peek().map(|t| t.text.as_str()) == Some("-") {
                self.at += 1;
                return Some(-self.unary()?);
            }
            if self.peek().map(|t| t.text.as_str()) == Some("+") {
                self.at += 1;
                return self.unary();
            }
            if self.peek().map(|t| t.text.as_str()) == Some("(") {
                self.at += 1;
                let v = self.expr()?;
                if self.peek().map(|t| t.text.as_str()) != Some(")") {
                    return None;
                }
                self.at += 1;
                return Some(v);
            }
            let (kind, text) = {
                let t = self.peek()?;
                (t.kind.clone(), t.text.clone())
            };
            if kind != Kind::Number {
                return None;
            }
            self.at += 1;
            let s = text
                .trim_end_matches(|c: char| matches!(c, 'f' | 'F' | 'u' | 'U' | 'l' | 'L'))
                .trim();
            if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                u32::from_str_radix(hex, 16).ok().map(|v| v as f32)
            } else {
                s.parse::<f32>().ok()
            }
        }
    }
    let mut e = Eval { t: tokens, at: 0 };
    let v = e.expr()?;
    if e.at == tokens.len() && v.is_finite() {
        Some(v)
    } else {
        None
    }
}

fn parse_effect(path: &Path, source: &str) -> FxEffect {
    let mut effect = FxEffect {
        path: path.to_path_buf(),
        name: path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "effect".into()),
        lines: source.lines().count(),
        ..Default::default()
    };
    let mut pp = Preprocessed {
        text: String::new(),
        includes: Vec::new(),
        warnings: Vec::new(),
        missing_include: false,
    };
    let mut seen = BTreeSet::new();
    if let Ok(canon) = std::fs::canonicalize(path) {
        seen.insert(canon);
    }
    // Collect object-like macros from the top-level file and substitute them before lexing. Includes are parsed
    // separately for declarations; their macros are not merged because they rarely define effect parameters.
    let stripped = strip_comments(source);
    let mut macros = HashMap::new();
    let mut kept = String::new();
    for raw in stripped.lines() {
        let line = raw.trim_start();
        if let Some(rest) = line.strip_prefix("#define") {
            let rest = rest.trim();
            let mut parts = rest.splitn(2, char::is_whitespace);
            let name = parts.next().unwrap_or("").trim();
            let value = parts.next().unwrap_or("1").trim();
            if !name.is_empty() && !name.contains('(') {
                macros.insert(name.to_string(), value.to_string());
            }
            kept.push('\n');
        } else {
            kept.push_str(raw);
            kept.push('\n');
        }
    }
    preprocess(path, &kept, &mut pp, 0, &mut seen);
    effect.includes = pp.includes.clone();
    effect.warnings.extend(pp.warnings.clone());

    if pp.missing_include {
        effect.warnings.push("one or more includes were not found beside the effect; this is normal for effects that rely on a ReShade shader repository, and requires an external layer to compile".into());
    }

    let tokens = lex(&pp.text, &macros);
    let mut p = Parser {
        tokens,
        at: 0,
        errors: Vec::new(),
    };
    let mut functions: Vec<String> = Vec::new();
    let mut has_conditional_markers = false;
    while let Some(t) = p.peek().cloned() {
        match t.text.as_str() {
            "uniform" => {
                p.at += 1;
                let ty = p.next().map(|x| x.text).unwrap_or_default();
                let name = match p.next() {
                    Some(n) if n.kind == Kind::Ident => n.text,
                    Some(n) => {
                        p.err(format!(
                            "expected a uniform name after type '{ty}', found '{}'",
                            n.text
                        ));
                        continue;
                    }
                    None => {
                        p.err("unexpected end of file after uniform type");
                        break;
                    }
                };
                let annotations = p.parse_annotations();
                if !p.eat("=") {
                    p.err(format!("uniform '{name}' has no default value"));
                }
                let default_tokens = p.expression_until(&[";"]);
                if !p.expect(";", "';' after uniform default") {
                    // keep going at the next token
                }
                let default_raw = default_tokens
                    .iter()
                    .map(|x| x.text.clone())
                    .collect::<Vec<_>>()
                    .join(" ");
                let default = eval_expr(&default_tokens).unwrap_or_else(|| {
                    if !default_raw.is_empty() && !matches!(ty.as_str(), "bool") {
                        effect.warnings.push(format!("uniform '{name}': default '{default_raw}' is not a numeric expression; using 0"));
                    }
                    0.0
                });
                let mut param = FxParam {
                    name: name.clone(),
                    ty: ty.clone(),
                    default,
                    default_raw,
                    ui_type: "slider".into(),
                    label: name.clone(),
                    ..Default::default()
                };
                if ty == "bool" {
                    param.ui_type = "checkbox".into();
                }
                for (key, (value, _line)) in annotations {
                    match key.as_str() {
                        "ui_type" => param.ui_type = annotation_string(&value).to_lowercase(),
                        "ui_label" => param.label = annotation_string(&value),
                        "ui_tooltip" => param.tooltip = annotation_string(&value),
                        "ui_min" => param.min = eval_expr(&value),
                        "ui_max" => param.max = eval_expr(&value),
                        "ui_step" => param.step = eval_expr(&value),
                        "ui_items" => {
                            param.items = value
                                .iter()
                                .filter(|x| x.kind == Kind::Str)
                                .flat_map(|x| {
                                    x.text
                                        .split('\0')
                                        .map(|s| s.to_string())
                                        .filter(|s| !s.is_empty())
                                })
                                .collect();
                        }
                        _ => {}
                    }
                }
                effect.params.push(param);
            }
            "texture2D" | "texture" | "texture3D" => {
                let kind = t.text.clone();
                p.at += 1;
                let name = p.next().map(|x| x.text).unwrap_or_default();
                let semantic = if p.eat(":") {
                    p.next().map(|x| x.text).unwrap_or_default()
                } else {
                    String::new()
                };
                if !p.eat(";") {
                    p.skip_statement();
                }
                if kind == "texture3D" {
                    effect.warnings.push(format!(
                        "texture3D '{name}': only 2D textures are modeled by the native parser"
                    ));
                }
                if semantic.eq_ignore_ascii_case("DEPTH") {
                    effect.depth_textures.push(name);
                } else {
                    effect.textures.push(name);
                }
            }
            "sampler2D" | "sampler" => {
                p.at += 1;
                let name = p.next().map(|x| x.text).unwrap_or_default();
                if p.peek_text() == "{" {
                    p.skip_block("{", "}");
                }
                p.eat(";");
                effect.samplers.push(name);
            }
            "technique" => {
                p.at += 1;
                let name = p
                    .next()
                    .map(|x| x.text)
                    .unwrap_or_else(|| "technique".into());
                let annotations = p.parse_annotations();
                let mut tech = FxTechnique {
                    name: name.clone(),
                    label: name.clone(),
                    ..Default::default()
                };
                for (key, (value, _)) in &annotations {
                    if key == "ui_label" {
                        tech.label = annotation_string(value);
                    } else if key == "ui_tooltip" {
                        tech.tooltip = annotation_string(value);
                    }
                }
                if !p.expect("{", "'{' after technique name") {
                    continue;
                }
                loop {
                    match p.peek_text() {
                        "" => {
                            p.err(format!("technique '{name}' is missing its closing '}}'"));
                            break;
                        }
                        "}" => {
                            p.at += 1;
                            break;
                        }
                        "pass" => {
                            p.at += 1;
                            let mut pass = FxPass::default();
                            if p.peek().is_some_and(|t| t.kind == Kind::Ident)
                                && p.peek_text() != "pass"
                            {
                                pass.name = p.next().map(|t| t.text).unwrap_or_default();
                            }
                            let _pass_annotations = p.parse_annotations();
                            if !p.expect("{", "'{' after pass") {
                                p.skip_statement();
                                continue;
                            }
                            loop {
                                match p.peek_text() {
                                    "" => {
                                        p.err(format!("pass in technique '{name}' is missing its closing '}}'"));
                                        break;
                                    }
                                    "}" => {
                                        p.at += 1;
                                        break;
                                    }
                                    ";" => {
                                        p.at += 1;
                                    }
                                    _ => {
                                        if p.peek().is_some_and(|t| t.kind == Kind::Ident) {
                                            let key = p.next().map(|t| t.text).unwrap_or_default();
                                            let _ = p.eat("=");
                                            let value = p.expression_until(&[";", "}"]);
                                            p.eat(";");
                                            let val = value
                                                .iter()
                                                .map(|t| t.text.clone())
                                                .collect::<Vec<_>>()
                                                .join(" ");
                                            match key.to_lowercase().as_str() {
                                                "pixelshader" => pass.pixel_shader = val,
                                                "vertexshader" => pass.vertex_shader = val,
                                                "blendenable" => {
                                                    pass.blend_enable = Some(
                                                        val.trim() != "0"
                                                            && !val.eq_ignore_ascii_case("false"),
                                                    )
                                                }
                                                "rendertarget" => pass.render_target = val,
                                                _ => {}
                                            }
                                        } else {
                                            p.at += 1;
                                        }
                                    }
                                }
                            }
                            tech.passes.push(pass);
                        }
                        _ => {
                            // Unknown statement inside a technique: skip it without failing the whole file.
                            p.skip_statement();
                        }
                    }
                }
                effect.techniques.push(tech);
            }
            "if" | "ifdef" | "ifndef" | "else" | "endif" => {
                has_conditional_markers = true;
                p.at += 1;
            }
            "#" => {
                has_conditional_markers = true;
                p.at += 1;
            }
            _ => {
                // A function definition or a global declaration. Record function names so the classification can see
                // the pixel shader, then skip the body/declaration.
                if t.kind == Kind::Ident {
                    // Look ahead for an identifier followed by '(' => function definition.
                    let save = p.at;
                    let _ret = p.next();
                    if let Some(name_tok) = p.peek().cloned() {
                        if name_tok.kind == Kind::Ident {
                            let after = p.tokens.get(p.at + 1).cloned();
                            if after.as_ref().is_some_and(|x| x.text == "(") {
                                functions.push(name_tok.text.clone());
                                p.at += 1;
                                p.skip_block("(", ")");
                                // Optional semantic (: SV_Target) or template noise before the body.
                                while let Some(x) = p.peek() {
                                    if x.text == "{" || x.text == ";" {
                                        break;
                                    }
                                    p.at += 1;
                                }
                                if p.peek_text() == "{" {
                                    p.skip_block("{", "}");
                                } else {
                                    p.eat(";");
                                }
                                continue;
                            }
                        }
                    }
                    p.at = save;
                }
                p.skip_statement();
            }
        }
    }
    if has_conditional_markers {
        effect.warnings.push("conditional compilation directives are reported as warnings; the native parser does not evaluate branches".into());
    }
    effect.errors = p.errors;

    // Function bodies are skipped in the token walk, but the known effect names are visible in the source and in
    // the pixel shader / technique names. Classify the shipped EW effects only when the structure matches what the
    // native port implements: one technique, one pass.
    let known = classify_known(&effect, &functions);
    if let Some(map) = known {
        let single = effect.techniques.len() == 1 && effect.techniques[0].passes.len() == 1;
        if single && effect.errors.is_empty() {
            effect.native_map = Some(map);
            effect.compat = match map {
                NativeEffect::Vivid => FxCompat::NativeControls,
                NativeEffect::RetroCrt | NativeEffect::GameBoy => FxCompat::NativeEffect,
            };
            effect.summary = match map {
                NativeEffect::Vivid => {
                    "Native controls: maps to contrast, saturation and black level".into()
                }
                NativeEffect::RetroCrt => "Native effect: Retro CRT single-pass port".into(),
                NativeEffect::GameBoy => "Native effect: Game Boy single-pass port".into(),
            };
        } else if single {
            effect.compat = FxCompat::Error;
            effect.summary = "Parse error".into();
        } else {
            effect.compat = FxCompat::Unsupported;
            effect.warnings.push(format!("{} is a multi-technique or multi-pass effect; the native port implements only the single-pass shipped effect", map.label()));
            effect.summary = "Unsupported: multi-technique or multi-pass".into();
        }
    } else if !effect.errors.is_empty() {
        effect.compat = FxCompat::Error;
        effect.summary = format!("Parse error: {}", effect.errors[0].message);
    } else if effect.techniques.is_empty() {
        effect.compat = FxCompat::Unsupported;
        effect.summary = "Unsupported: no technique found".into();
    } else {
        effect.compat = FxCompat::NeedsExternalLayer;
        effect.summary = format!(
            "External layer only: {} technique(s), {} pass(es), {} parameter(s)",
            effect.techniques.len(),
            effect.pass_count(),
            effect.params.len()
        );
        if !effect.depth_textures.is_empty() {
            effect.warnings.push(
                "reads a DEPTH texture; external layers need depth access configured for the game"
                    .into(),
            );
        }
        if effect.pass_count() > 1 {
            effect
                .warnings
                .push("multi-pass effect: needs an external ReShade-FX-capable layer".into());
        }
    }
    if effect.params.is_empty() && effect.is_native() {
        effect
            .warnings
            .push("no uniforms parsed; defaults are used".into());
    }
    if effect.errors.is_empty() && effect.techniques.is_empty() && effect.native_map.is_none() {
        if effect.warnings.is_empty() {
            effect.warnings.push("file contains no technique".into());
        }
    }
    effect
}

fn classify_known(effect: &FxEffect, functions: &[String]) -> Option<NativeEffect> {
    // Match parsed identifiers (file stem, technique, shader and function names) only;
    // scanning raw comments or string literals mislabels unrelated shaders that merely
    // mention the same words.
    let file_name = effect.name.to_ascii_lowercase();
    let tech_names: Vec<String> = effect
        .techniques
        .iter()
        .map(|t| t.name.to_ascii_lowercase())
        .collect();
    let shader_names: Vec<String> = effect
        .techniques
        .iter()
        .flat_map(|t| t.passes.iter())
        .map(|p| p.pixel_shader.to_ascii_lowercase())
        .collect();
    let funcs: Vec<String> = functions.iter().map(|f| f.to_ascii_lowercase()).collect();
    let has = |needle: &str| {
        file_name == needle
            || tech_names.iter().any(|x| x == needle)
            || shader_names.iter().any(|x| x == needle)
            || funcs.iter().any(|x| x == needle)
    };
    if has("ps_ew_vivid") || has("ew_vivid") {
        Some(NativeEffect::Vivid)
    } else if has("ps_ew_retrocrt") || has("ew_retrocrt") {
        Some(NativeEffect::RetroCrt)
    } else if has("ps_ew_gameboy") || has("ew_gameboy") {
        Some(NativeEffect::GameBoy)
    } else {
        None
    }
}

/// Parses one `.fx` file. Unreadable files come back as an effect with an Error
/// report, never as a panic. File size is bounded to 512 KiB.
pub fn parse_file(path: &Path) -> FxEffect {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "effect".into());
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > 512 * 1024 => FxEffect {
            path: path.to_path_buf(),
            name: name.clone(),
            compat: FxCompat::Error,
            errors: vec![FxError {
                line: 0,
                message: "effect is larger than 512 KiB; inspection was refused".into(),
            }],
            summary: "Parse error: file too large".into(),
            ..Default::default()
        },
        Err(e) => FxEffect {
            path: path.to_path_buf(),
            name: name.clone(),
            compat: FxCompat::Error,
            errors: vec![FxError {
                line: 0,
                message: format!("cannot read effect: {e}"),
            }],
            summary: "Parse error: unreadable".into(),
            ..Default::default()
        },
        Ok(_) => match std::fs::read_to_string(path) {
            Ok(text) => parse_effect(path, &text),
            Err(e) => FxEffect {
                path: path.to_path_buf(),
                name,
                compat: FxCompat::Error,
                errors: vec![FxError {
                    line: 0,
                    message: format!("effect is not valid UTF-8 text: {e}"),
                }],
                summary: "Parse error: unreadable text".into(),
                ..Default::default()
            },
        },
    }
}

/// Default search folders: `EMBLEMWEAVE_FX_DIR` (path list), the launcher's
/// `shaders` folder, the game's `reshade-shaders/Shaders`, the engine's shipped
/// shaders, and any extra roots the caller supplies.
pub fn search_roots(extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(list) = std::env::var("EMBLEMWEAVE_FX_DIR") {
        for p in std::env::split_paths(&list) {
            if !p.as_os_str().is_empty() {
                roots.push(p);
            }
        }
    }
    if let Some(dir) = crate::config::Config::dir() {
        roots.push(dir.join("shaders"));
    }
    if let Some(dir) = crate::engine::game_folder() {
        roots.push(dir.join("reshade-shaders").join("Shaders"));
    }
    if let Some(dir) = crate::engine::shipped_shaders_dir() {
        roots.push(dir);
    }
    roots.extend(extra.iter().cloned());
    roots
}

fn walk_fx(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, seen: &mut BTreeSet<PathBuf>) {
    if depth > 3 || out.len() >= 256 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if !ft.is_symlink() {
                walk_fx(&p, depth + 1, out, seen);
            }
        } else if ft.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("fx")) {
            if p.metadata().is_ok_and(|m| m.len() <= 512 * 1024) {
                let key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                if seen.insert(key) {
                    out.push(p);
                }
            }
        }
    }
}

/// Discovers and parses `.fx` files under exactly the given folders. Missing
/// folders are ignored. Native effects are listed first, then external-layer
/// effects, then errors; each group is sorted by name.
pub fn discover_in(roots: &[PathBuf]) -> Vec<FxEffect> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    for root in roots {
        walk_fx(root, 0, &mut files, &mut seen);
    }
    let mut effects: Vec<FxEffect> = files.iter().map(|p| parse_file(p)).collect();
    effects.sort_by(|a, b| {
        let rank = |e: &FxEffect| match e.compat {
            FxCompat::NativeEffect => 0,
            FxCompat::NativeControls => 1,
            FxCompat::NeedsExternalLayer => 2,
            FxCompat::Unsupported => 3,
            FxCompat::Error => 4,
        };
        rank(a).cmp(&rank(b)).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    effects
}

/// Discovers and parses `.fx` files in the default search roots plus any extra
/// folders the caller supplies.
pub fn discover(extra: &[PathBuf]) -> Vec<FxEffect> {
    discover_in(&search_roots(extra))
}

static CACHE: OnceLock<Mutex<Option<(Instant, Vec<FxEffect>)>>> = OnceLock::new();

/// A short-lived copy of [`discover`] for the Graphics page, so painting the
/// page does not re-read every shader file each frame. The cache lasts five
/// seconds; Rescan calls [`clear_cache`].
pub fn cached() -> Vec<FxEffect> {
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = guard.as_ref() {
        if at.elapsed() < Duration::from_secs(5) {
            return list.clone();
        }
    }
    let list = discover(&[]);
    *guard = Some((Instant::now(), list.clone()));
    list
}

/// Drops the cached shader list so the next paint rescans the search folders.
pub fn clear_cache() {
    if let Some(lock) = CACHE.get() {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

/// Applies an effect's shipped defaults to the Graphics fields. Returns true
/// when the effect has a native mapping. Vivid writes the colour controls;
/// Retro CRT and Game Boy select the single-pass native effect and set their
/// parameters. External-layer effects are not enabled here.
pub fn apply_native_defaults(effect: &FxEffect, g: &mut crate::config::Graphics) -> bool {
    let Some(map) = effect.native_map else {
        return false;
    };
    match map {
        NativeEffect::Vivid => {
            g.postfx_effect = "none".into();
            g.postfx_contrast = effect
                .param("Contrast")
                .map(|p| p.default)
                .unwrap_or(1.06)
                .clamp(0.5, 1.5);
            g.postfx_saturation = effect
                .param("Saturation")
                .map(|p| p.default)
                .unwrap_or(1.18)
                .clamp(0.0, 2.0);
            g.postfx_black = effect
                .param("BlackPoint")
                .map(|p| p.default)
                .unwrap_or(-0.015)
                .clamp(-0.5, 0.25);
        }
        NativeEffect::RetroCrt => {
            g.postfx_effect = "retro_crt".into();
            g.postfx_scanline_strength = effect
                .param("ScanlineStrength")
                .map(|p| p.default)
                .unwrap_or(0.35)
                .clamp(0.0, 1.0);
            g.postfx_scanline_count = effect
                .param("ScanlineCount")
                .map(|p| p.default)
                .unwrap_or(480.0)
                .clamp(180.0, 1200.0);
            g.postfx_mask_strength = effect
                .param("MaskStrength")
                .map(|p| p.default)
                .unwrap_or(0.12)
                .clamp(0.0, 1.0);
            g.postfx_vignette = effect
                .param("Vignette")
                .map(|p| p.default)
                .unwrap_or(0.22)
                .clamp(0.0, 1.0);
            g.postfx_glow = effect
                .param("Glow")
                .map(|p| p.default)
                .unwrap_or(0.12)
                .clamp(0.0, 1.0);
        }
        NativeEffect::GameBoy => {
            g.postfx_effect = "gameboy".into();
            g.postfx_gameboy_palette = effect
                .param("Palette")
                .map(|p| p.default.round() as u32)
                .unwrap_or(0)
                .min(1);
            g.postfx_gameboy_dither = effect
                .param("Dither")
                .map(|p| p.default)
                .unwrap_or(0.75)
                .clamp(0.0, 1.0);
            g.postfx_gameboy_block_size = effect
                .param("BlockSize")
                .map(|p| p.default)
                .unwrap_or(2.0)
                .clamp(1.0, 8.0);
        }
    }
    true
}

/// True when the Graphics fields currently match the native effect the `.fx`
/// file maps to. Used by the library list to show what is active.
pub fn is_active(effect: &FxEffect, g: &crate::config::Graphics) -> bool {
    match effect.native_map {
        Some(NativeEffect::RetroCrt) => g.postfx_effect == "retro_crt",
        Some(NativeEffect::GameBoy) => g.postfx_effect == "gameboy",
        Some(NativeEffect::Vivid) => {
            g.postfx_effect == "none"
                && (g.postfx_contrast - effect.param("Contrast").map(|p| p.default).unwrap_or(1.06))
                    .abs()
                    < 0.01
                && (g.postfx_saturation
                    - effect
                        .param("Saturation")
                        .map(|p| p.default)
                        .unwrap_or(1.18))
                .abs()
                    < 0.01
                && (g.postfx_black
                    - effect
                        .param("BlackPoint")
                        .map(|p| p.default)
                        .unwrap_or(-0.015))
                .abs()
                    < 0.002
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(name: &str) -> FxEffect {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../engine/weavecore/reshade/Shaders")
            .join(name);
        parse_file(&path)
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "emblemweave-fx-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shipped_vivid_maps_to_native_colour_controls() {
        let fx = shipped("EW_Vivid.fx");
        assert_eq!(fx.compat, FxCompat::NativeControls, "{:?}", fx.errors);
        assert_eq!(fx.native_map, Some(NativeEffect::Vivid));
        assert_eq!(fx.techniques.len(), 1);
        assert_eq!(fx.techniques[0].name, "EW_Vivid");
        assert_eq!(fx.techniques[0].passes.len(), 1);
        assert_eq!(fx.techniques[0].passes[0].pixel_shader, "PS_EW_Vivid");
        assert_eq!(fx.textures, vec!["BackBufferTex"]);
        assert_eq!(fx.params.len(), 3);
        let sat = fx.param("Saturation").unwrap();
        assert_eq!(
            (sat.min, sat.max, sat.step),
            (Some(0.0), Some(2.0), Some(0.01))
        );
        assert!((sat.default - 1.18).abs() < 0.001);
        assert_eq!(sat.label, "Saturation");
        assert!(sat.tooltip.contains("vivid"));
    }

    #[test]
    fn unrelated_effect_mentioning_vivid_words_is_not_native() {
        let dir = tmp("unrelated");
        let path = dir.join("ColorTone.fx");
        std::fs::write(
            &path,
            "// blackpoint saturation contrast mentions must not classify this shader\nuniform float Gain < ui_min = 0.0; ui_max = 2.0; > = 1.0;\ntechnique Tone { pass { PixelShader = PS_Custom; } }\n",
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(
            fx.compat,
            FxCompat::NeedsExternalLayer,
            "{:?} {:?}",
            fx.errors,
            fx.warnings
        );
        assert_eq!(fx.native_map, None);
    }

    #[test]
    fn shipped_retro_crt_maps_to_native_effect_with_parameters() {
        let fx = shipped("EW_RetroCRT.fx");
        assert_eq!(fx.compat, FxCompat::NativeEffect, "{:?}", fx.errors);
        assert_eq!(fx.native_map, Some(NativeEffect::RetroCrt));
        assert_eq!(fx.params.len(), 5);
        assert_eq!(fx.param("ScanlineCount").unwrap().default, 480.0);
        assert_eq!(fx.param("MaskStrength").unwrap().default, 0.12);
        assert_eq!(fx.techniques[0].passes[0].pixel_shader, "PS_EW_RetroCRT");
    }

    #[test]
    fn shipped_gameboy_maps_to_native_effect_with_combo_items() {
        let fx = shipped("EW_GameBoy.fx");
        assert_eq!(fx.compat, FxCompat::NativeEffect, "{:?}", fx.errors);
        assert_eq!(fx.native_map, Some(NativeEffect::GameBoy));
        assert_eq!(fx.params.len(), 3);
        let pal = fx.param("Palette").unwrap();
        assert_eq!(pal.ty, "int");
        assert_eq!(pal.ui_type, "combo");
        assert_eq!(pal.items, vec!["Four (DMG)", "Eight (Pocket)"]);
        assert_eq!(fx.param("BlockSize").unwrap().default, 2.0);
    }

    #[test]
    fn apply_native_defaults_writes_the_right_graphics_fields() {
        let mut g = crate::config::Graphics::default();
        let crt = shipped("EW_RetroCRT.fx");
        assert!(apply_native_defaults(&crt, &mut g));
        assert_eq!(g.postfx_effect, "retro_crt");
        assert!((g.postfx_scanline_count - 480.0).abs() < 0.01);
        assert!((g.postfx_glow - 0.12).abs() < 0.001);
        assert!(is_active(&crt, &g));

        let gb = shipped("EW_GameBoy.fx");
        assert!(apply_native_defaults(&gb, &mut g));
        assert_eq!(g.postfx_effect, "gameboy");
        assert_eq!(g.postfx_gameboy_palette, 0);
        assert!((g.postfx_gameboy_block_size - 2.0).abs() < 0.01);
        assert!(is_active(&gb, &g));
        assert!(!is_active(&crt, &g));

        let vivid = shipped("EW_Vivid.fx");
        assert!(apply_native_defaults(&vivid, &mut g));
        assert_eq!(g.postfx_effect, "none");
        assert!((g.postfx_saturation - 1.18).abs() < 0.001);
        assert!((g.postfx_contrast - 1.06).abs() < 0.001);
        assert!((g.postfx_black + 0.015).abs() < 0.001);
        assert!(is_active(&vivid, &g));
    }

    #[test]
    fn unknown_effect_parses_techniques_passes_and_depths_as_external_only() {
        let dir = tmp("external");
        let path = dir.join("Multi.fx");
        std::fs::write(
            &path,
            r#"#define STRENGTH 0.5
#define unused_flag 1
texture2D ColorTex : COLOR;
texture2D DepthTex : DEPTH;
sampler2D ColorSampler { Texture = ColorTex; };
sampler2D DepthSampler { Texture = DepthTex; };
uniform float Amount < ui_type = "slider"; ui_min = 0.0; ui_max = 1.0; ui_step = 0.05; ui_label = "Amount"; > = STRENGTH;
uniform int Mode < ui_type = "combo"; ui_items = "One\0Two\0"; > = 1;
technique First < ui_label = "First look"; > {
    pass One { PixelShader = PS_A; VertexShader = VS; }
    pass Two { PixelShader = PS_B; VertexShader = VS; BlendEnable = 1; }
}
technique Second < ui_label = "Second look"; > {
    pass One { PixelShader = PS_C; }
}
"#,
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(
            fx.compat,
            FxCompat::NeedsExternalLayer,
            "{:?} {:?}",
            fx.errors,
            fx.warnings
        );
        assert_eq!(fx.native_map, None);
        assert_eq!(fx.params.len(), 2);
        assert!((fx.param("Amount").unwrap().default - 0.5).abs() < 0.001);
        assert_eq!(fx.param("Amount").unwrap().ui_label_or(), "Amount");
        assert_eq!(fx.param("Mode").unwrap().items, vec!["One", "Two"]);
        assert_eq!(fx.techniques.len(), 2);
        assert_eq!(fx.techniques[0].label, "First look");
        assert_eq!(fx.techniques[0].passes.len(), 2);
        assert_eq!(fx.techniques[0].passes[1].blend_enable, Some(true));
        assert_eq!(fx.techniques[1].passes.len(), 1);
        assert_eq!(fx.depth_textures, vec!["DepthTex"]);
        assert_eq!(fx.textures, vec!["ColorTex"]);
        assert_eq!(fx.samplers, vec!["ColorSampler", "DepthSampler"]);
        assert!(fx.warnings.iter().any(|w| w.contains("DEPTH")));
        assert!(fx.warnings.iter().any(|w| w.contains("multi-pass")));
        // An external effect cannot be enabled through the native default path.
        let mut g = crate::config::Graphics::default();
        assert!(!apply_native_defaults(&fx, &mut g));
        assert_eq!(g.postfx_effect, "none");
    }

    trait ParamExt {
        fn ui_label_or(&self) -> &str;
    }
    impl ParamExt for FxParam {
        fn ui_label_or(&self) -> &str {
            &self.label
        }
    }

    #[test]
    fn missing_include_is_reported_per_effect_and_does_not_hide_the_effect() {
        let dir = tmp("include");
        let path = dir.join("NeedsHeader.fx");
        std::fs::write(
            &path,
            "#include \"ReShade.fxh\"\nuniform float Gain < ui_min = 0; ui_max = 2; > = 1;\ntechnique T { pass { PixelShader = PS; } }\n",
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(fx.compat, FxCompat::NeedsExternalLayer, "{:?}", fx.errors);
        assert_eq!(fx.includes, vec!["ReShade.fxh"]);
        assert!(fx.warnings.iter().any(|w| w.contains("not found")));
        assert!(fx.warnings.iter().any(|w| w.contains("external layer")));
    }

    #[test]
    fn include_relative_file_is_read_and_unknown_declarations_are_tolerated() {
        let dir = tmp("include-ok");
        std::fs::write(
            dir.join("Common.fxh"),
            "uniform float FromHeader < ui_min = 0; ui_max = 4; > = 2;\n",
        )
        .unwrap();
        let path = dir.join("WithHeader.fx");
        std::fs::write(
            &path,
            "#include \"Common.fxh\"\nuniform float Local = 1;\ntechnique T { pass { PixelShader = PS; } }\n",
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(fx.compat, FxCompat::NeedsExternalLayer, "{:?}", fx.errors);
        assert!(fx.errors.is_empty(), "{:?}", fx.errors);
        assert!(fx.includes.contains(&"Common.fxh".to_string()));
        assert!(
            fx.params.iter().any(|p| p.name == "FromHeader"),
            "included declarations are parsed: {:?}",
            fx.params
        );
        assert!(fx.params.iter().any(|p| p.name == "Local"));
    }

    #[test]
    fn broken_effect_reports_error_with_line_and_is_isolated() {
        let dir = tmp("broken");
        let path = dir.join("Broken.fx");
        std::fs::write(
            &path,
            "uniform float A = 1;\ntechnique T {\n pass { PixelShader = PS; }\n",
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(fx.compat, FxCompat::Error);
        assert!(!fx.errors.is_empty());
        assert!(fx.errors[0].message.contains("closing"), "{:?}", fx.errors);
        assert!(fx.summary.starts_with("Parse error"));

        // An invalid file does not stop discovery of the valid shipped effects or the sibling effect.
        let good = dir.join("Good.fx");
        std::fs::write(
            &good,
            "uniform float A = 1;\ntechnique Good { pass { PixelShader = PS; } }\n",
        )
        .unwrap();
        let found = discover_in(&[dir]);
        assert_eq!(found.len(), 2);
        assert!(found
            .iter()
            .any(|e| e.name == "Broken" && e.compat == FxCompat::Error));
        assert!(found
            .iter()
            .any(|e| e.name == "Good" && e.compat == FxCompat::NeedsExternalLayer));
    }

    #[test]
    fn non_numeric_uniform_default_is_warned_and_uses_zero() {
        let dir = tmp("default");
        let path = dir.join("Expr.fx");
        std::fs::write(&path, "uniform float A < ui_min = 0; > = SOME_CONST;\ntechnique T { pass { PixelShader = PS; } }\n").unwrap();
        let fx = parse_file(&path);
        assert!(fx.errors.is_empty(), "{:?}", fx.errors);
        assert_eq!(fx.param("A").unwrap().default, 0.0);
        assert!(fx
            .warnings
            .iter()
            .any(|w| w.contains("not a numeric expression")));
    }

    #[test]
    fn multi_technique_variant_of_a_known_effect_is_not_claimed_native() {
        let dir = tmp("known-multi");
        let path = dir.join("EW_RetroCRT.fx");
        std::fs::write(
            &path,
            "texture2D BackBufferTex : COLOR;\nuniform float ScanlineStrength = 0.35;\n\
             technique EW_RetroCRT { pass { PixelShader = PS_EW_RetroCRT; } }\n\
             technique Extra { pass { PixelShader = PS_EW_RetroCRT; } }\n",
        )
        .unwrap();
        let fx = parse_file(&path);
        assert_eq!(fx.compat, FxCompat::Unsupported);
        assert_eq!(fx.native_map, None);
        assert!(fx.warnings.iter().any(|w| w.contains("multi-technique")));
    }

    #[test]
    fn discovery_finds_fx_files_and_dedupes_across_roots() {
        let dir = tmp("discover");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(
            dir.join("A.fx"),
            "technique A { pass { PixelShader = PS; } }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sub").join("B.fx"),
            "technique B { pass { PixelShader = PS; } }\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "not an effect").unwrap();
        let fx = discover_in(&[dir.clone(), dir.clone()]);
        assert_eq!(fx.len(), 2);
        assert_eq!(fx[0].name, "A");
        assert_eq!(fx[1].name, "B");
    }

    #[test]
    fn unreadable_and_oversized_files_are_errors_not_panics() {
        let dir = tmp("unreadable");
        let missing = parse_file(&dir.join("missing.fx"));
        assert_eq!(missing.compat, FxCompat::Error);
        assert!(missing.summary.contains("unreadable"));
        let big = dir.join("huge.fx");
        std::fs::write(&big, vec![b' '; 512 * 1024 + 1]).unwrap();
        let fx = parse_file(&big);
        assert_eq!(fx.compat, FxCompat::Error);
        assert!(fx.summary.contains("too large"));
    }
}
