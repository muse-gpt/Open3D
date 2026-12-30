//! Native ASCII Universal Scene Description (`.usda`) scene reader.
//!
//! Reads the layer header metadata (`metersPerUnit`, `upAxis`), the prim
//! hierarchy with `xformOpOrder` transforms, triangle/polygon `Mesh` prims with
//! points/face counts/indices/normals/`primvars:st`/`primvars:displayColor`,
//! and `Material` prims with `UsdPreviewSurface` inputs plus texture files.
//! Points are converted from the layer unit to millimetres and from a Z-up
//! layer to the document's Y-up space. Only ASCII `.usda` text is accepted;
//! binary USDC/USDZ, external references, variants and time-sampled animation
//! are refused or reported rather than silently guessed. Material colour inputs
//! and `displayColor` are linear per USD conventions and are applied directly.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map,
};

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Asset(String),
    Path(String),
    Num(f64),
    Sym(char),
}

#[derive(Clone, Debug)]
enum UsdVal {
    Scalar(f64),
    Str(String),
    Asset(String),
    Path(String),
    Tuple(Vec<UsdVal>),
    List(Vec<UsdVal>),
    Empty,
}

#[derive(Clone, Debug, Default)]
struct UsdProp {
    value: Option<UsdVal>,
    target: Option<String>,
    meta: BTreeMap<String, UsdVal>,
}

#[derive(Clone, Debug)]
struct UsdPrim {
    typ: String,
    name: String,
    path: String,
    props: BTreeMap<String, UsdProp>,
    children: Vec<UsdPrim>,
}

#[derive(Clone, Debug)]
struct UsdMaterialDef {
    name: String,
    diffuse: [f32; 4],
    roughness: f32,
    texture: Option<String>,
}

#[derive(Clone, Default)]
struct ParseWarnings {
    animated: usize,
    over_class: usize,
    variants: usize,
    external_refs: usize,
    unsupported_statements: BTreeSet<String>,
}

#[derive(Clone)]
struct Layer {
    prims: Vec<UsdPrim>,
    meters_per_unit: f64,
    up_axis: String,
    /// `subLayers` asset declarations in strength order (strongest first).
    sub_layers: Vec<String>,
    warnings: ParseWarnings,
}

fn is_word_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, '_' | '!' | '$' | '.')
}

fn is_word_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | ':' | '.' | '!' | '$')
}

fn lex(text: &str) -> Result<Vec<Tok>, Error> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        if ch == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '/' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '*' {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            if index + 1 >= chars.len() {
                return Err(Error::invalid_input("usda: unterminated block comment"));
            }
            index += 2;
            continue;
        }
        if ch == '"' {
            if index + 2 < chars.len() && chars[index + 1] == '"' && chars[index + 2] == '"' {
                index += 3;
                let mut value = String::new();
                let mut closed = false;
                while index < chars.len() {
                    if index + 2 < chars.len()
                        && chars[index] == '"'
                        && chars[index + 1] == '"'
                        && chars[index + 2] == '"'
                    {
                        index += 3;
                        closed = true;
                        break;
                    }
                    value.push(chars[index]);
                    index += 1;
                }
                if !closed {
                    return Err(Error::invalid_input("usda: unterminated triple-quoted string"));
                }
                tokens.push(Tok::Str(value));
                continue;
            }
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < chars.len() {
                let c = chars[index];
                if c == '\\' && index + 1 < chars.len() {
                    let next = chars[index + 1];
                    value.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                    index += 2;
                    continue;
                }
                if c == '"' {
                    index += 1;
                    closed = true;
                    break;
                }
                value.push(c);
                index += 1;
            }
            if !closed {
                return Err(Error::invalid_input("usda: unterminated string literal"));
            }
            tokens.push(Tok::Str(value));
            continue;
        }
        if ch == '@' {
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < chars.len() {
                if chars[index] == '@' {
                    index += 1;
                    closed = true;
                    break;
                }
                value.push(chars[index]);
                index += 1;
            }
            if !closed {
                return Err(Error::invalid_input("usda: unterminated asset path"));
            }
            tokens.push(Tok::Asset(value));
            continue;
        }
        if ch == '<' {
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < chars.len() {
                if chars[index] == '>' {
                    index += 1;
                    closed = true;
                    break;
                }
                value.push(chars[index]);
                index += 1;
            }
            if !closed {
                return Err(Error::invalid_input("usda: unterminated prim path"));
            }
            tokens.push(Tok::Path(value));
            continue;
        }
        let number_candidate = ch.is_ascii_digit()
            || (ch == '.' && index + 1 < chars.len() && chars[index + 1].is_ascii_digit())
            || (matches!(ch, '-' | '+') && index + 1 < chars.len() && (chars[index + 1].is_ascii_digit()
                || (chars[index + 1] == '.' && index + 2 < chars.len() && chars[index + 2].is_ascii_digit())));
        if number_candidate {
            let start = index;
            if matches!(chars[index], '-' | '+') {
                index += 1;
            }
            while index < chars.len()
                && (chars[index].is_ascii_digit() || matches!(chars[index], '.' | 'e' | 'E' | '+' | '-'))
            {
                let current = chars[index];
                if matches!(current, '+' | '-')
                    && !matches!(chars.get(index.wrapping_sub(1)), Some('e' | 'E'))
                {
                    break;
                }
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            let value = text
                .parse::<f64>()
                .map_err(|_| Error::invalid_input(format!("usda: invalid number `{text}`")))?;
            tokens.push(Tok::Num(value));
            continue;
        }
        if is_word_start(ch) {
            let start = index;
            index += 1;
            while index < chars.len() && is_word_continue(chars[index]) {
                index += 1;
            }
            let word: String = chars[start..index].iter().collect();
            tokens.push(Tok::Word(word));
            continue;
        }
        if matches!(ch, '{' | '}' | '[' | ']' | '(' | ')' | '=' | ',' | ';' | ':') {
            tokens.push(Tok::Sym(ch));
            index += 1;
            continue;
        }
        // Tolerate stray punctuation in metadata such as `|` or `?`.
        tokens.push(Tok::Sym(ch));
        index += 1;
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
    warnings: ParseWarnings,
}

impl Parser {
    fn new(tokens: Vec<Tok>) -> Self {
        Self { tokens, pos: 0, warnings: ParseWarnings::default() }
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn eat_sym(&mut self, sym: char) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(c)) if *c == sym) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: char, context: &str) -> Result<(), Error> {
        if self.eat_sym(sym) {
            Ok(())
        } else {
            Err(Error::invalid_input(format!(
                "usda: expected `{sym}` while parsing {context}, found {}",
                self.describe_peek()
            )))
        }
    }

    fn describe_peek(&self) -> String {
        match self.peek() {
            Some(Tok::Word(word)) => format!("`{word}`"),
            Some(Tok::Str(value)) => format!("string `{value}`"),
            Some(Tok::Asset(value)) => format!("asset `@{value}@`"),
            Some(Tok::Path(value)) => format!("path `<{value}>`"),
            Some(Tok::Num(value)) => format!("number `{value}`"),
            Some(Tok::Sym(c)) => format!("`{c}`"),
            None => "end of file".to_string(),
        }
    }

    fn parse_value(&mut self) -> Result<UsdVal, Error> {
        match self.peek().cloned() {
            Some(Tok::Sym('(')) => {
                self.next();
                let mut items = Vec::new();
                loop {
                    while matches!(self.peek(), Some(Tok::Sym(',' | ';'))) {
                        self.next();
                    }
                    if self.eat_sym(')') {
                        break;
                    }
                    if self.peek().is_none() {
                        return Err(Error::invalid_input("usda: unterminated tuple value"));
                    }
                    items.push(self.parse_value()?);
                }
                Ok(UsdVal::Tuple(items))
            }
            Some(Tok::Sym('[')) => {
                self.next();
                let mut items = Vec::new();
                loop {
                    while matches!(self.peek(), Some(Tok::Sym(',' | ';'))) {
                        self.next();
                    }
                    if self.eat_sym(']') {
                        break;
                    }
                    if self.peek().is_none() {
                        return Err(Error::invalid_input("usda: unterminated list value"));
                    }
                    items.push(self.parse_value()?);
                }
                Ok(UsdVal::List(items))
            }
            Some(Tok::Sym('{')) => {
                self.consume_braces()?;
                Ok(UsdVal::Empty)
            }
            Some(Tok::Num(value)) => {
                self.next();
                Ok(UsdVal::Scalar(value))
            }
            Some(Tok::Str(value)) => {
                self.next();
                Ok(UsdVal::Str(value))
            }
            Some(Tok::Asset(value)) => {
                self.next();
                Ok(UsdVal::Asset(value))
            }
            Some(Tok::Path(value)) => {
                self.next();
                Ok(UsdVal::Path(value))
            }
            Some(Tok::Word(word)) => {
                self.next();
                if let Ok(value) = word.parse::<f64>() {
                    Ok(UsdVal::Scalar(value))
                } else {
                    Ok(UsdVal::Str(word))
                }
            }
            Some(other) => Err(Error::invalid_input(format!(
                "usda: unexpected token {other:?} in value"
            ))),
            None => Err(Error::invalid_input("usda: unexpected end of file in value")),
        }
    }

    fn consume_braces(&mut self) -> Result<(), Error> {
        self.expect_sym('{', "dictionary value")?;
        let mut depth = 1usize;
        while let Some(token) = self.next() {
            match token {
                Tok::Sym('{') => depth += 1,
                Tok::Sym('}') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(Error::invalid_input("usda: unterminated dictionary value"))
    }

    fn parse_metadata(&mut self) -> Result<BTreeMap<String, UsdVal>, Error> {
        let mut map = BTreeMap::new();
        if !self.eat_sym('(') {
            return Ok(map);
        }
        while !matches!(self.peek(), None | Some(Tok::Sym(')'))) {
            match self.peek().cloned() {
                Some(Tok::Word(word)) if matches!(word.as_str(), "prepend" | "append" | "delete" | "custom" | "varying") => {
                    self.next();
                }
                Some(Tok::Sym(',' | ';')) => {
                    self.next();
                }
                Some(Tok::Word(key)) => {
                    self.next();
                    if self.eat_sym('=') {
                        let value = self.parse_value()?;
                        map.insert(key, value);
                    } else if matches!(self.peek(), Some(Tok::Sym('{'))) {
                        self.consume_braces()?;
                    }
                }
                Some(Tok::Sym('{')) => {
                    self.consume_braces()?;
                }
                Some(_) => {
                    self.next();
                }
                None => return Err(Error::invalid_input("usda: unterminated metadata block")),
            }
        }
        self.expect_sym(')', "metadata block")?;
        Ok(map)
    }

    fn skip_balanced_block(&mut self) -> Result<(), Error> {
        if !self.eat_sym('{') {
            return Ok(());
        }
        let mut depth = 1usize;
        while let Some(token) = self.next() {
            match token {
                Tok::Sym('{') => depth += 1,
                Tok::Sym('}') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(Error::invalid_input("usda: unterminated prim block"))
    }

    fn skip_declaration_block(&mut self, keyword: &str) -> Result<(), Error> {
        // Called just after consuming `over`, `class` or `variantSet`.
        // Consume an optional type/name, metadata blocks and the body block.
        while let Some(token) = self.peek().cloned() {
            match token {
                Tok::Sym('{') => {
                    self.skip_balanced_block()?;
                    return Ok(());
                }
                Tok::Sym('}') => return Ok(()),
                Tok::Sym('(') => {
                    let _ = self.parse_metadata()?;
                }
                Tok::Sym('=') => {
                    self.next();
                    if matches!(self.peek(), Some(Tok::Sym('{'))) {
                        self.consume_braces()?;
                    } else if self.peek().is_some() {
                        let _ = self.parse_value()?;
                    }
                }
                _ => {
                    self.next();
                }
            }
        }
        Err(Error::invalid_input(format!("usda: `{keyword}` declaration has no body")))
    }

    fn parse_property(&mut self, props: &mut BTreeMap<String, UsdProp>) -> Result<(), Error> {
        let mut saw_modifier = false;
        loop {
            match self.peek().cloned() {
                Some(Tok::Word(word)) if matches!(word.as_str(), "uniform" | "custom" | "varying" | "prepend" | "append" | "delete") => {
                    self.next();
                    saw_modifier = true;
                }
                _ => break,
            }
        }
        let Some(first) = self.peek().cloned() else {
            return Err(Error::invalid_input("usda: unexpected end of file in prim body"));
        };
        if let Tok::Word(word) = &first {
            if matches!(word.as_str(), "rel") {
                self.next();
                let name = match self.next() {
                    Some(Tok::Word(name)) => name,
                    Some(Tok::Str(name)) => name,
                    other => {
                        return Err(Error::invalid_input(format!(
                            "usda: expected a relationship name, found {other:?}"
                        )))
                    }
                };
                let mut meta = self.parse_metadata()?;
                let mut target = None;
                if self.eat_sym('=') {
                    let value = self.parse_value()?;
                    target = first_path(&value);
                }
                if matches!(self.peek(), Some(Tok::Sym('('))) {
                    let extra = self.parse_metadata()?;
                    meta.extend(extra);
                }
                props.insert(name, UsdProp { value: None, target, meta });
                return Ok(());
            }
            if matches!(
                word.as_str(),
                "references" | "payload" | "inherits" | "specializes" | "variantSets" | "variants" | "reorderNameOrder"
            ) {
                let keyword = word.clone();
                self.next();
                let mut had_asset = false;
                if self.eat_sym('=') {
                    let value = self.parse_value()?;
                    had_asset = value_has_asset(&value);
                }
                if matches!(self.peek(), Some(Tok::Sym('('))) {
                    let _ = self.parse_metadata()?;
                }
                if had_asset {
                    self.warnings.external_refs += 1;
                } else if keyword == "variantSets" || keyword == "variants" {
                    self.warnings.variants += 1;
                }
                return Ok(());
            }
        }
        // Untyped metadata-like property (`doc = "..."` in some hand-written files).
        if saw_modifier == false && matches!(self.peek(), Some(Tok::Sym('{'))) {
            self.consume_braces()?;
            return Ok(());
        }
        let type_word = match self.next() {
            Some(Tok::Word(word)) => word,
            Some(Tok::Str(_)) => {
                // A bare string metadata entry; skip it.
                return Ok(());
            }
            Some(other) => {
                self.warnings.unsupported_statements.insert(format!("{other:?}"));
                return Ok(());
            }
            None => return Err(Error::invalid_input("usda: unexpected end of file in property")),
        };
        if matches!(type_word.as_str(), "def" | "over" | "class") {
            // Should not occur here; leave the token stream in place is not possible,
            // so report the malformed property instead of silently swallowing a prim.
            return Err(Error::invalid_input(format!(
                "usda: unexpected `{type_word}` while parsing a prim body statement"
            )));
        }
        let mut dynamic_array = false;
        if self.eat_sym('[') {
            self.expect_sym(']', "array suffix")?;
            dynamic_array = true;
        }
        let _ = dynamic_array;
        let name = match self.peek().cloned() {
            Some(Tok::Word(name)) => {
                self.next();
                name
            }
            Some(Tok::Str(name)) => {
                self.next();
                name
            }
            Some(Tok::Sym('=')) => {
                // Untyped `doc = ...` style statement.
                self.next();
                let _ = self.parse_value()?;
                if matches!(self.peek(), Some(Tok::Sym('('))) {
                    let _ = self.parse_metadata()?;
                }
                return Ok(());
            }
            Some(other) => {
                self.warnings.unsupported_statements.insert(format!("{other:?}"));
                // Skip the remainder of this malformed statement conservatively.
                while let Some(token) = self.peek().cloned() {
                    match token {
                        Tok::Sym('}') => break,
                        Tok::Sym('{') => {
                            self.skip_balanced_block()?;
                            break;
                        }
                        _ => {
                            self.next();
                        }
                    }
                }
                return Ok(());
            }
            None => return Err(Error::invalid_input("usda: unexpected end of file in property name")),
        };
        let mut meta = self.parse_metadata()?;
        let mut value = None;
        if self.eat_sym('=') {
            value = Some(self.parse_value()?);
        }
        if matches!(self.peek(), Some(Tok::Sym('('))) {
            let extra = self.parse_metadata()?;
            meta.extend(extra);
        }
        if name.ends_with(".connect") {
            return Ok(());
        }
        if name.ends_with(".timeSamples") || name.ends_with(".spline") {
            self.warnings.animated += 1;
            return Ok(());
        }
        if value.is_some() {
            props.insert(name, UsdProp { value, target: None, meta });
        }
        Ok(())
    }

    fn parse_prim(&mut self, parent_path: &str) -> Result<UsdPrim, Error> {
        match self.next() {
            Some(Tok::Word(word)) if word == "def" => {}
            other => {
                return Err(Error::invalid_input(format!(
                    "usda: expected `def` to start a prim, found {other:?}"
                )))
            }
        }
        let typ = match self.next() {
            Some(Tok::Word(word)) => word,
            other => return Err(Error::invalid_input(format!("usda: expected prim type, found {other:?}"))),
        };
        let name = match self.next() {
            Some(Tok::Str(name)) => name,
            Some(Tok::Word(name)) => name,
            other => return Err(Error::invalid_input(format!("usda: expected prim name, found {other:?}"))),
        };
        let path = if parent_path.is_empty() {
            format!("/{name}")
        } else {
            format!("{parent_path}/{name}")
        };
        while matches!(self.peek(), Some(Tok::Sym('('))) {
            let _ = self.parse_metadata()?;
        }
        self.expect_sym('{', &format!("prim `{path}`"))?;
        let mut props = BTreeMap::new();
        let mut children = Vec::new();
        loop {
            match self.peek().cloned() {
                Some(Tok::Sym('}')) => {
                    self.next();
                    break;
                }
                None => {
                    return Err(Error::invalid_input(format!("usda: prim `{path}` is missing its closing `}}`")));
                }
                Some(Tok::Sym(';')) | Some(Tok::Sym(',')) => {
                    self.next();
                }
                Some(Tok::Word(word)) if word == "def" => {
                    children.push(self.parse_prim(&path)?);
                }
                Some(Tok::Word(word)) if word == "over" || word == "class" => {
                    self.next();
                    self.warnings.over_class += 1;
                    self.skip_declaration_block(&word)?;
                }
                Some(Tok::Word(word)) if word == "variantSet" => {
                    self.next();
                    self.warnings.variants += 1;
                    self.skip_declaration_block(&word)?;
                }
                _ => {
                    self.parse_property(&mut props)?;
                }
            }
        }
        Ok(UsdPrim { typ, name, path, props, children })
    }

    fn parse_layer(&mut self) -> Result<Layer, Error> {
        let layer_meta = if matches!(self.peek(), Some(Tok::Sym('('))) {
            self.parse_metadata()?
        } else {
            BTreeMap::new()
        };
        let mut prims = Vec::new();
        while let Some(token) = self.peek().cloned() {
            match token {
                Tok::Word(word) if word == "def" => prims.push(self.parse_prim("")?),
                Tok::Word(word) if word == "over" || word == "class" || word == "variantSet" => {
                    self.next();
                    if word == "variantSet" {
                        self.warnings.variants += 1;
                    } else {
                        self.warnings.over_class += 1;
                    }
                    self.skip_declaration_block(&word)?;
                }
                Tok::Sym(';') | Tok::Sym(',') => {
                    self.next();
                }
                _ => {
                    self.next();
                }
            }
        }
        let meters_per_unit = match layer_meta.get("metersPerUnit") {
            Some(UsdVal::Scalar(value)) if value.is_finite() && *value > 0.0 => *value,
            Some(_) => return Err(Error::invalid_input("usda: metersPerUnit must be a positive number")),
            None => 0.01,
        };
        let up_axis = match layer_meta.get("upAxis") {
            Some(UsdVal::Str(value)) => value.clone(),
            Some(_) => return Err(Error::invalid_input("usda: upAxis must be a token")),
            None => "Y".to_string(),
        };
        let sub_layers = match layer_meta.get("subLayers") {
            Some(UsdVal::List(items)) | Some(UsdVal::Tuple(items)) => items
                .iter()
                .filter_map(|item| match item {
                    UsdVal::Asset(uri) | UsdVal::Str(uri) => Some(uri.clone()),
                    _ => None,
                })
                .collect(),
            Some(UsdVal::Asset(uri)) => vec![uri.clone()],
            _ => Vec::new(),
        };
        Ok(Layer { prims, meters_per_unit, up_axis, sub_layers, warnings: std::mem::take(&mut self.warnings) })
    }
}

fn first_path(value: &UsdVal) -> Option<String> {
    match value {
        UsdVal::Path(path) => Some(path.clone()),
        UsdVal::Tuple(items) | UsdVal::List(items) => items.iter().find_map(first_path),
        _ => None,
    }
}

fn value_has_asset(value: &UsdVal) -> bool {
    match value {
        UsdVal::Asset(_) => true,
        UsdVal::Tuple(items) | UsdVal::List(items) => items.iter().any(value_has_asset),
        _ => false,
    }
}

fn bool_of(value: &UsdVal) -> Option<bool> {
    match value {
        UsdVal::Scalar(number) => Some(*number != 0.0),
        UsdVal::Str(text) if text.eq_ignore_ascii_case("true") || text == "1" => Some(true),
        UsdVal::Str(text) if text.eq_ignore_ascii_case("false") || text == "0" => Some(false),
        _ => None,
    }
}

fn scalar_of(value: &UsdVal) -> Option<f64> {
    match value {
        UsdVal::Scalar(number) => Some(*number),
        _ => None,
    }
}

fn vec3_of(value: &UsdVal) -> Option<[f32; 3]> {
    let items = match value {
        UsdVal::Tuple(items) | UsdVal::List(items) => items,
        _ => return None,
    };
    if items.len() < 3 {
        return None;
    }
    let x = scalar_of(&items[0])?;
    let y = scalar_of(&items[1])?;
    let z = scalar_of(&items[2])?;
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return None;
    }
    Some([x as f32, y as f32, z as f32])
}

fn string_of(value: &UsdVal) -> Option<String> {
    match value {
        UsdVal::Str(text) | UsdVal::Asset(text) => Some(text.clone()),
        UsdVal::Scalar(number) if number.is_finite() => Some(number.to_string()),
        _ => None,
    }
}

fn vec3_list(value: &UsdVal) -> Option<Vec<[f32; 3]>> {
    let items = match value {
        UsdVal::List(items) => items,
        UsdVal::Tuple(items) => items,
        _ => return None,
    };
    if items.is_empty() {
        return Some(Vec::new());
    }
    if items.iter().all(|item| matches!(item, UsdVal::Scalar(_))) {
        let flat: Vec<f64> = items.iter().filter_map(scalar_of).collect();
        if flat.len() % 3 != 0 {
            return None;
        }
        let mut result = Vec::with_capacity(flat.len() / 3);
        for chunk in flat.chunks_exact(3) {
            if !chunk.iter().all(|v| v.is_finite()) {
                return None;
            }
            result.push([chunk[0] as f32, chunk[1] as f32, chunk[2] as f32]);
        }
        return Some(result);
    }
    items.iter().map(vec3_of).collect()
}

fn vec2_list(value: &UsdVal) -> Option<Vec<[f32; 2]>> {
    let items = match value {
        UsdVal::List(items) => items,
        UsdVal::Tuple(items) => items,
        _ => return None,
    };
    if items.is_empty() {
        return Some(Vec::new());
    }
    if items.iter().all(|item| matches!(item, UsdVal::Scalar(_))) {
        let flat: Vec<f64> = items.iter().filter_map(scalar_of).collect();
        if flat.len() % 2 != 0 {
            return None;
        }
        let mut result = Vec::with_capacity(flat.len() / 2);
        for chunk in flat.chunks_exact(2) {
            if !chunk.iter().all(|v| v.is_finite()) {
                return None;
            }
            result.push([chunk[0] as f32, chunk[1] as f32]);
        }
        return Some(result);
    }
    let mut result = Vec::with_capacity(items.len());
    for item in items {
        let pair = match item {
            UsdVal::Tuple(pair) | UsdVal::List(pair) if pair.len() >= 2 => pair,
            _ => return None,
        };
        let u = scalar_of(&pair[0])?;
        let v = scalar_of(&pair[1])?;
        if !u.is_finite() || !v.is_finite() {
            return None;
        }
        result.push([u as f32, v as f32]);
    }
    Some(result)
}

fn token_list(value: &UsdVal) -> Option<Vec<String>> {
    match value {
        UsdVal::List(items) => items.iter().map(string_of).collect(),
        UsdVal::Tuple(items) => items.iter().map(string_of).collect(),
        UsdVal::Str(text) => Some(vec![text.clone()]),
        _ => None,
    }
}

fn parse_int_list(value: &UsdVal) -> Option<Vec<usize>> {
    let items = match value {
        UsdVal::List(items) | UsdVal::Tuple(items) => items,
        _ => return None,
    };
    let mut result = Vec::with_capacity(items.len());
    for item in items {
        let number = scalar_of(item)?;
        if !number.is_finite() || number < 0.0 || number.fract().abs() > 1e-6 {
            return None;
        }
        result.push(number.round() as usize);
    }
    Some(result)
}

#[derive(Clone, Copy, Debug)]
struct Mat3 {
    m: [[f32; 3]; 3],
}

impl Mat3 {
    fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] }
    }

    fn multiply(&self, other: &Self) -> Self {
        let mut result = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                result[row][column] = (0..3).map(|k| self.m[row][k] * other.m[k][column]).sum();
            }
        }
        Self { m: result }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * point[0] + self.m[0][1] * point[1] + self.m[0][2] * point[2],
            self.m[1][0] * point[0] + self.m[1][1] * point[1] + self.m[1][2] * point[2],
            self.m[2][0] * point[0] + self.m[2][1] * point[1] + self.m[2][2] * point[2],
        ]
    }

    fn determinant(&self) -> f32 {
        self.m[0][0] * (self.m[1][1] * self.m[2][2] - self.m[1][2] * self.m[2][1])
            - self.m[0][1] * (self.m[1][0] * self.m[2][2] - self.m[1][2] * self.m[2][0])
            + self.m[0][2] * (self.m[1][0] * self.m[2][1] - self.m[1][1] * self.m[2][0])
    }

    fn inverse(&self) -> Option<Self> {
        let det = self.determinant();
        if det.abs() < 1.0e-12 {
            return None;
        }
        let m = &self.m;
        let inv = [
            [
                (m[1][1] * m[2][2] - m[1][2] * m[2][1]) / det,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) / det,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) / det,
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) / det,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) / det,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) / det,
            ],
            [
                (m[1][0] * m[2][1] - m[1][1] * m[2][0]) / det,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) / det,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) / det,
            ],
        ];
        Some(Self { m: inv })
    }
}

#[derive(Clone, Copy, Debug)]
struct Affine {
    linear: Mat3,
    translation: [f32; 3],
}

impl Affine {
    fn identity() -> Self {
        Self { linear: Mat3::identity(), translation: [0.0; 3] }
    }

    fn translate(offset: [f32; 3]) -> Self {
        Self { linear: Mat3::identity(), translation: offset }
    }

    fn scale(factors: [f32; 3]) -> Self {
        Self {
            linear: Mat3 { m: [[factors[0], 0.0, 0.0], [0.0, factors[1], 0.0], [0.0, 0.0, factors[2]]] },
            translation: [0.0; 3],
        }
    }

    fn rotate(linear: Mat3) -> Self {
        Self { linear, translation: [0.0; 3] }
    }

    /// Matrix product `self * child` (apply child first, then self).
    fn compose(&self, child: &Self) -> Self {
        let linear = self.linear.multiply(&child.linear);
        let rotated = self.linear.apply(child.translation);
        Self {
            linear,
            translation: [
                rotated[0] + self.translation[0],
                rotated[1] + self.translation[1],
                rotated[2] + self.translation[2],
            ],
        }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        let rotated = self.linear.apply(point);
        [
            rotated[0] + self.translation[0],
            rotated[1] + self.translation[1],
            rotated[2] + self.translation[2],
        ]
    }

    fn inverted(&self) -> Option<Self> {
        let linear = self.linear.inverse()?;
        let rotated = linear.apply(self.translation);
        Some(Self {
            linear,
            translation: [-rotated[0], -rotated[1], -rotated[2]],
        })
    }
}

fn rotation_x(degrees: f32) -> Mat3 {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    Mat3 { m: [[1.0, 0.0, 0.0], [0.0, cos, -sin], [0.0, sin, cos]] }
}

fn rotation_y(degrees: f32) -> Mat3 {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    Mat3 { m: [[cos, 0.0, sin], [0.0, 1.0, 0.0], [-sin, 0.0, cos]] }
}

fn rotation_z(degrees: f32) -> Mat3 {
    let radians = degrees.to_radians();
    let (sin, cos) = radians.sin_cos();
    Mat3 { m: [[cos, -sin, 0.0], [sin, cos, 0.0], [0.0, 0.0, 1.0]] }
}

fn rotation_quaternion(quat: [f32; 4]) -> Mat3 {
    let length = (quat[0] * quat[0] + quat[1] * quat[1] + quat[2] * quat[2] + quat[3] * quat[3]).sqrt();
    if length < 1.0e-12 {
        return Mat3::identity();
    }
    let w = quat[0] / length;
    let x = quat[1] / length;
    let y = quat[2] / length;
    let z = quat[3] / length;
    Mat3 {
        m: [
            [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
            [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
            [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
        ],
    }
}

fn matrix4_to_affine(value: &UsdVal, path: &str) -> Option<Affine> {
    let rows: Vec<Vec<f64>> = match value {
        UsdVal::Tuple(rows) | UsdVal::List(rows) => rows
            .iter()
            .map(|row| match row {
                UsdVal::Tuple(items) | UsdVal::List(items) => items.iter().map(scalar_of).collect::<Option<Vec<f64>>>(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    if rows.len() != 4 || rows.iter().any(|row| row.len() != 4) {
        return None;
    }
    let mut linear = [[0.0f32; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            // USD matrices are row-vector row-major; transpose the linear block
            // for the document's column-vector affine convention.
            linear[column][row] = rows[row][column] as f32;
        }
    }
    let translation = [rows[3][0] as f32, rows[3][1] as f32, rows[3][2] as f32];
    if !linear.iter().flatten().all(|v| v.is_finite()) || !translation.iter().all(|v| v.is_finite()) {
        let _ = path;
        return None;
    }
    Some(Affine { linear: Mat3 { m: linear }, translation })
}

fn parse_xform(prim: &UsdPrim, report: &mut ImportReport) -> Affine {
    let order: Vec<String> = prim
        .props
        .get("xformOpOrder")
        .and_then(|prop| prop.value.as_ref())
        .and_then(token_list)
        .unwrap_or_default();
    let mut names = order;
    if names.is_empty() {
        let preferred = [
            "xformOp:translate",
            "xformOp:orient",
            "xformOp:rotateXYZ",
            "xformOp:rotateZYX",
            "xformOp:rotateYXZ",
            "xformOp:rotateX",
            "xformOp:rotateY",
            "xformOp:rotateZ",
            "xformOp:scale",
            "xformOp:transform",
        ];
        for key in prim.props.keys() {
            if key.starts_with("xformOp:") && key != "xformOpOrder" {
                if preferred.contains(&key.as_str()) {
                    names.push(key.clone());
                } else if let Some(base) = key.rsplit_once(':').map(|(head, _)| head) {
                    if !names.iter().any(|existing| existing == base) && preferred.contains(&base) {
                        names.push(key.clone());
                    } else {
                        names.push(key.clone());
                    }
                }
            }
        }
        names.sort_by_key(|name| {
            let base = name.split(':').nth(1).unwrap_or(name);
            preferred
                .iter()
                .position(|candidate| candidate.split(':').nth(1) == Some(base))
                .unwrap_or(usize::MAX)
        });
    }
    let mut local = Affine::identity();
    for raw_name in names {
        if raw_name == "!resetXformStack!" {
            continue;
        }
        let (inverse, op_name) = match raw_name.strip_prefix("!invert!") {
            Some(rest) => (true, rest.to_string()),
            None => (false, raw_name.clone()),
        };
        let Some(prop) = prim.props.get(&op_name) else {
            report.warnings.push(format!(
                "usda: prim `{}` xformOpOrder references missing `{op_name}`",
                prim.path
            ));
            continue;
        };
        let Some(value) = prop.value.as_ref() else { continue };
        let op_key = op_name.strip_prefix("xformOp:").unwrap_or(&op_name);
        let kind = op_key.split(':').next().unwrap_or(op_key);
        let op = match kind {
            "translate" => vec3_of(value).map(Affine::translate),
            "scale" => match value {
                UsdVal::Scalar(single) if single.is_finite() => {
                    let factor = *single as f32;
                    Some(Affine::scale([factor, factor, factor]))
                }
                _ => vec3_of(value).map(Affine::scale),
            },
            "rotateX" => scalar_of(value).filter(|v| v.is_finite()).map(|degrees| {
                Affine::rotate(rotation_x(degrees as f32))
            }),
            "rotateY" => scalar_of(value).filter(|v| v.is_finite()).map(|degrees| {
                Affine::rotate(rotation_y(degrees as f32))
            }),
            "rotateZ" => scalar_of(value).filter(|v| v.is_finite()).map(|degrees| {
                Affine::rotate(rotation_z(degrees as f32))
            }),
            "rotateXYZ" => vec3_of(value).map(|angles| {
                Affine::rotate(rotation_z(angles[2]).multiply(&rotation_y(angles[1])).multiply(&rotation_x(angles[0])))
            }),
            "rotateZYX" => vec3_of(value).map(|angles| {
                Affine::rotate(rotation_x(angles[0]).multiply(&rotation_y(angles[1])).multiply(&rotation_z(angles[2])))
            }),
            "rotateYXZ" => vec3_of(value).map(|angles| {
                Affine::rotate(rotation_z(angles[2]).multiply(&rotation_x(angles[0])).multiply(&rotation_y(angles[1])))
            }),
            "orient" => match value {
                UsdVal::Tuple(items) | UsdVal::List(items) if items.len() >= 4 => {
                    let values: Option<Vec<f64>> = items.iter().take(4).map(scalar_of).collect();
                    values.map(|values| {
                        Affine::rotate(rotation_quaternion([values[0] as f32, values[1] as f32, values[2] as f32, values[3] as f32]))
                    })
                }
                _ => None,
            },
            "transform" => matrix4_to_affine(value, &prim.path),
            other => {
                report.warnings.push(format!(
                    "usda: prim `{}` uses unsupported xformOp `{other}`",
                    prim.path
                ));
                None
            }
        };
        let Some(op) = op else {
            report.warnings.push(format!(
                "usda: prim `{}` xformOp `{op_name}` has an invalid value",
                prim.path
            ));
            continue;
        };
        let op = if inverse {
            match op.inverted() {
                Some(inverted) => inverted,
                None => {
                    report.warnings.push(format!(
                        "usda: prim `{}` xformOp `{op_name}` cannot be inverted",
                        prim.path
                    ));
                    continue;
                }
            }
        } else {
            op
        };
        local = local.compose(&op);
    }
    local
}

fn collect_shaders<'a>(prim: &'a UsdPrim, out: &mut Vec<&'a UsdPrim>) {
    if prim.typ == "Shader" {
        out.push(prim);
    }
    for child in &prim.children {
        collect_shaders(child, out);
    }
}

fn collect_materials(prims: &[UsdPrim], out: &mut BTreeMap<String, UsdMaterialDef>, report: &mut ImportReport) {
    for prim in prims {
        if prim.typ == "Material" {
            let mut shaders = Vec::new();
            collect_shaders(prim, &mut shaders);
            let surface = shaders
                .iter()
                .copied()
                .find(|shader| {
                    shader
                        .props
                        .get("info:id")
                        .and_then(|prop| prop.value.as_ref())
                        .and_then(string_of)
                        .is_some_and(|id| id == "UsdPreviewSurface")
                })
                .or_else(|| {
                    shaders.iter().copied().find(|shader| {
                        shader.props.contains_key("inputs:diffuseColor") || shader.props.contains_key("inputs:file")
                    })
                });
            let Some(surface) = surface else {
                report.warnings.push(format!(
                    "usda: material `{}` has no Shader prim; its binding falls back to the default material",
                    prim.path
                ));
                continue;
            };
            let diffuse_value = surface
                .props
                .get("inputs:diffuseColor")
                .and_then(|prop| prop.value.as_ref())
                .and_then(vec3_of);
            let diffuse = match diffuse_value {
                Some(rgb) => [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0), 1.0],
                None => [1.0, 1.0, 1.0, 1.0],
            };
            let opacity = surface
                .props
                .get("inputs:opacity")
                .and_then(|prop| prop.value.as_ref())
                .and_then(scalar_of)
                .map(|value| value.clamp(0.0, 1.0) as f32)
                .unwrap_or(1.0);
            let roughness = surface
                .props
                .get("inputs:roughness")
                .and_then(|prop| prop.value.as_ref())
                .and_then(scalar_of)
                .map(|value| value.clamp(0.04, 1.0) as f32)
                .unwrap_or(0.5);
            let texture = surface
                .props
                .get("inputs:file")
                .and_then(|prop| prop.value.as_ref())
                .and_then(string_of)
                .or_else(|| {
                    shaders.iter().find_map(|shader| {
                        shader
                            .props
                            .get("inputs:file")
                            .and_then(|prop| prop.value.as_ref())
                            .and_then(string_of)
                    })
                });
            out.insert(
                prim.path.clone(),
                UsdMaterialDef {
                    name: prim.name.clone(),
                    diffuse: [diffuse[0], diffuse[1], diffuse[2], opacity],
                    roughness,
                    texture,
                },
            );
        }
        collect_materials(&prim.children, out, report);
    }
}

fn transform_normal(linear: &Mat3, normal: [f32; 3]) -> [f32; 3] {
    let transformed = if let Some(inverse) = linear.inverse() {
        let m = inverse.m;
        [
            m[0][0] * normal[0] + m[1][0] * normal[1] + m[2][0] * normal[2],
            m[0][1] * normal[0] + m[1][1] * normal[1] + m[2][1] * normal[2],
            m[0][2] * normal[0] + m[1][2] * normal[1] + m[2][2] * normal[2],
        ]
    } else {
        linear.apply(normal)
    };
    let length = (transformed[0] * transformed[0] + transformed[1] * transformed[1] + transformed[2] * transformed[2]).sqrt();
    if length < 1.0e-12 {
        [0.0, 1.0, 0.0]
    } else {
        [transformed[0] / length, transformed[1] / length, transformed[2] / length]
    }
}

fn property_string(prim: &UsdPrim, name: &str) -> Option<String> {
    prim.props.get(name).and_then(|prop| prop.value.as_ref()).and_then(string_of)
}

fn prop_interpolation(prim: &UsdPrim, name: &str) -> Option<String> {
    prim.props
        .get(name)
        .and_then(|prop| prop.meta.get("interpolation"))
        .and_then(string_of)
}

struct BuildState<'a> {
    document: MeshDocument,
    report: ImportReport,
    resources: &'a BTreeMap<String, Vec<u8>>,
    strict: bool,
    materials: &'a BTreeMap<String, UsdMaterialDef>,
    material_slots: BTreeMap<String, u16>,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    mesh_counter: usize,
    total_vertices: usize,
    total_faces: usize,
    total_uvs: usize,
    total_normals: usize,
}

impl<'a> BuildState<'a> {
    fn mesh_material_slot(
        &mut self,
        key: String,
        name: &str,
        base_linear: [f32; 4],
        roughness: f32,
        double_sided: bool,
        texture: Option<&str>,
        mesh_path: &str,
    ) -> Result<Option<u16>, Error> {
        let key = format!("{key}|doubleSided:{double_sided}");
        if let Some(slot) = self.material_slots.get(&key) {
            return Ok(Some(*slot));
        }
        if let Some(uri) = texture {
            if uri.trim().is_empty() {
                // no texture
            } else if self.strict && find_resource(uri, self.resources).is_none() {
                return Err(Error::invalid_input(format!(
                    "usda: mesh `{mesh_path}` texture `{uri}` could not be resolved"
                )));
            }
        }
        let slot = add_static_material(
            &mut self.document,
            &mut self.report,
            self.resources,
            &StaticMaterialSpec {
                name,
                base_linear,
                roughness,
                double_sided,
                texture_uri: texture.filter(|uri| !uri.trim().is_empty()),
            },
        )?;
        self.material_slots.insert(key, slot);
        Ok(Some(slot))
    }

    fn display_slot(&mut self, color: [f32; 3], double_sided: bool) -> Result<u16, Error> {
        let key = format!(
            "display:{:.4}:{:.4}:{:.4}:{double_sided}",
            color[0].clamp(0.0, 1.0),
            color[1].clamp(0.0, 1.0),
            color[2].clamp(0.0, 1.0)
        );
        if let Some(slot) = self.material_slots.get(&key) {
            return Ok(*slot);
        }
        let r = (color[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (color[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (color[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        let name = format!("usda_display_{r:02x}{g:02x}{b:02x}");
        let slot = add_static_material(
            &mut self.document,
            &mut self.report,
            self.resources,
            &StaticMaterialSpec {
                name: &name,
                base_linear: [color[0].clamp(0.0, 1.0), color[1].clamp(0.0, 1.0), color[2].clamp(0.0, 1.0), 1.0],
                roughness: 0.7,
                double_sided,
                texture_uri: None,
            },
        )?;
        self.material_slots.insert(key, slot);
        Ok(slot)
    }
}

fn parse_display_colors(prim: &UsdPrim) -> Option<Vec<[f32; 3]>> {
    let value = prim.props.get("primvars:displayColor").and_then(|prop| prop.value.as_ref())?;
    vec3_list(value)
}

fn build_mesh_prim(
    prim: &UsdPrim,
    world: Affine,
    parent_binding: Option<&str>,
    state: &mut BuildState<'_>,
) -> Result<(), Error> {
    let Some(points_value) = prim.props.get("points").and_then(|prop| prop.value.as_ref()) else {
        state.report.warnings.push(format!("usda: mesh `{}` has no `points` and was skipped", prim.path));
        return Ok(());
    };
    let points = vec3_list(points_value)
        .ok_or_else(|| Error::invalid_input(format!("usda: mesh `{}` has an invalid `points` array", prim.path)))?;
    let counts = prim
        .props
        .get("faceVertexCounts")
        .and_then(|prop| prop.value.as_ref())
        .and_then(parse_int_list)
        .ok_or_else(|| Error::invalid_input(format!("usda: mesh `{}` has no valid `faceVertexCounts`", prim.path)))?;
    let indices = prim
        .props
        .get("faceVertexIndices")
        .and_then(|prop| prop.value.as_ref())
        .and_then(parse_int_list)
        .ok_or_else(|| Error::invalid_input(format!("usda: mesh `{}` has no valid `faceVertexIndices`", prim.path)))?;
    if points.is_empty() || counts.is_empty() {
        state.report.warnings.push(format!("usda: mesh `{}` has no geometry and was skipped", prim.path));
        return Ok(());
    }
    let expected_indices: usize = counts.iter().sum();
    if expected_indices != indices.len() {
        return Err(Error::invalid_input(format!(
            "usda: mesh `{}` faceVertexCounts sum {expected_indices} does not match faceVertexIndices length {}",
            prim.path,
            indices.len()
        )));
    }
    if let Some(&max_index) = indices.iter().max() {
        if max_index >= points.len() {
            return Err(Error::invalid_input(format!(
                "usda: mesh `{}` references vertex {max_index} but only {} points exist",
                prim.path,
                points.len()
            )));
        }
    }
    let orientation = property_string(prim, "orientation").unwrap_or_else(|| "rightHanded".to_string());
    let left_handed = match orientation.as_str() {
        "rightHanded" => false,
        "leftHanded" => true,
        other => {
            report_warning_once(state, &format!("usda: mesh `{}` uses unknown orientation `{other}`; treated as right-handed", prim.path));
            false
        }
    };
    if let Some(scheme) = property_string(prim, "subdivisionScheme") {
        if !scheme.eq_ignore_ascii_case("none") {
            state.report.warnings.push(format!(
                "usda: mesh `{}` subdivisionScheme `{scheme}` is imported at its base mesh resolution",
                prim.path
            ));
        }
    }
    let flip_winding = left_handed ^ (world.linear.determinant() < 0.0);

    let mut mesh = Mesh::new();
    let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(points.len());
    for point in &points {
        let transformed = world.apply(*point);
        if !transformed.iter().all(|value| value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "usda: mesh `{}` produced a non-finite transformed vertex",
                prim.path
            )));
        }
        vertex_ids.push(mesh.add_vertex(transformed));
    }

    // Optional normals (per point or per face corner).
    let normals: Option<Vec<[f32; 3]>> = prim
        .props
        .get("normals")
        .and_then(|prop| prop.value.as_ref())
        .and_then(vec3_list)
        .filter(|normals| !normals.is_empty());
    let normals_mode = normals.as_ref().map(|normals| {
        if normals.len() == points.len() {
            0u8
        } else if normals.len() == indices.len() {
            1u8
        } else {
            255u8
        }
    });
    if normals_mode == Some(255) {
        state.report.warnings.push(format!(
            "usda: mesh `{}` normals length {} matches neither points ({}) nor face corners ({}); normals were ignored",
            prim.path,
            normals.as_ref().map(|value| value.len()).unwrap_or(0),
            points.len(),
            indices.len()
        ));
    }

    // Optional texture coordinates (per point or per face corner).
    let uvs: Option<Vec<[f32; 2]>> = prim
        .props
        .get("primvars:st")
        .and_then(|prop| prop.value.as_ref())
        .and_then(vec2_list)
        .filter(|uvs| !uvs.is_empty());
    let uv_mode = uvs.as_ref().map(|uvs| {
        if uvs.len() == points.len() {
            0u8
        } else if uvs.len() == indices.len() {
            1u8
        } else {
            255u8
        }
    });
    if uv_mode == Some(255) {
        state.report.warnings.push(format!(
            "usda: mesh `{}` primvars:st length {} matches neither points ({}) nor face corners ({}); UVs were ignored",
            prim.path,
            uvs.as_ref().map(|value| value.len()).unwrap_or(0),
            points.len(),
            indices.len()
        ));
    }
    let _ = prop_interpolation(prim, "primvars:st");
    let _ = prop_interpolation(prim, "normals");

    // Material binding and display colours. Missing `doubleSided` keeps the
    // adapter's legacy double-sided default; our exporter always writes it.
    let double_sided = prim
        .props
        .get("doubleSided")
        .and_then(|prop| prop.value.as_ref())
        .and_then(bool_of)
        .unwrap_or(true);
    let direct_binding = prim
        .props
        .get("material:binding")
        .and_then(|prop| prop.target.clone());
    let inherited_binding = direct_binding.as_deref().or(parent_binding);
    let display_colors = if inherited_binding.is_none() { parse_display_colors(prim) } else { None };
    let display_slot = if inherited_binding.is_none() {
        match display_colors.as_ref().and_then(|colors| colors.first()) {
            Some(color) => Some(state.display_slot(*color, double_sided)?),
            None => None,
        }
    } else {
        None
    };
    let display_per_face = display_colors
        .as_ref()
        .filter(|colors| colors.len() > 1 && colors.len() == counts.len())
        .cloned();
    if let Some(colors) = &display_colors {
        if colors.len() > 1 && colors.len() != counts.len() {
            state.report.warnings.push(format!(
                "usda: mesh `{}` primvars:displayColor has {} entries for {} faces; only the first colour was used",
                prim.path,
                colors.len(),
                counts.len()
            ));
        }
    }
    let mut binding_slot: Option<u16> = None;
    if let Some(binding_path) = inherited_binding {
        if let Some(material) = state.materials.get(binding_path).cloned() {
            let key = format!("mat:{binding_path}");
            let texture = material.texture.clone();
            binding_slot = state.mesh_material_slot(
                key,
                &material.name,
                material.diffuse,
                material.roughness,
                double_sided,
                texture.as_deref(),
                &prim.path,
            )?;
        } else if !binding_path.is_empty() {
            state.report.warnings.push(format!(
                "usda: mesh `{}` references material `{binding_path}` that is not defined; default material used",
                prim.path
            ));
        }
    }

    let mut face_slots: Vec<Option<u16>> = Vec::new();
    if let Some(colors) = &display_per_face {
        for color in colors {
            face_slots.push(Some(state.display_slot(*color, double_sided)?));
        }
    }

    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut flat_cursor = 0usize;
    for (polygon_index, &count) in counts.iter().enumerate() {
        if count < 3 {
            flat_cursor += count;
            state.report.warnings.push(format!(
                "usda: mesh `{}` face {polygon_index} has fewer than 3 vertices and was skipped",
                prim.path
            ));
            continue;
        }
        let polygon_indices = &indices[flat_cursor..flat_cursor + count];
        let polygon_corners: Vec<(usize, usize)> = polygon_indices
            .iter()
            .enumerate()
            .map(|(offset, point_index)| (*point_index, flat_cursor + offset))
            .collect();
        let ordered: Vec<(usize, usize)> = if flip_winding {
            polygon_corners.iter().rev().copied().collect()
        } else {
            polygon_corners
        };
        let emission_face_material = if let Some(_colors) = &display_per_face {
            face_slots.get(polygon_index).copied().flatten()
        } else if let Some(slot) = binding_slot {
            Some(slot)
        } else {
            display_slot
        };
        for corner_k in 1..ordered.len() - 1 {
            let triangle = [ordered[0], ordered[corner_k], ordered[corner_k + 1]];
            let ids = [
                vertex_ids[triangle[0].0],
                vertex_ids[triangle[1].0],
                vertex_ids[triangle[2].0],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("usda: mesh `{}`: {}", prim.path, error.message)))?;
            if let Some(slot) = emission_face_material {
                mesh.set_material(face, slot)?;
            }
            if let (Some(uv_values), Some(1)) = (uvs.as_ref(), uv_mode) {
                let _ = uv_values;
                for (output_corner, (_, flat_index)) in triangle.iter().enumerate() {
                    if let Some(uv) = uvs.as_ref().and_then(|values| values.get(*flat_index)) {
                        uv_samples.push(CornerUv { face, corner: output_corner as u32, uv: *uv });
                    }
                }
            } else if let (Some(uv_values), Some(0)) = (uvs.as_ref(), uv_mode) {
                for (output_corner, (point_index, _)) in triangle.iter().enumerate() {
                    if let Some(uv) = uv_values.get(*point_index) {
                        uv_samples.push(CornerUv { face, corner: output_corner as u32, uv: *uv });
                    }
                }
            }
            if let (Some(normal_values), Some(1)) = (normals.as_ref(), normals_mode) {
                for (output_corner, (_, flat_index)) in triangle.iter().enumerate() {
                    if let Some(normal) = normal_values.get(*flat_index) {
                        normal_samples.push(CornerNormal {
                            face,
                            corner: output_corner as u32,
                            normal: transform_normal(&world.linear, *normal),
                        });
                    }
                }
            } else if let (Some(normal_values), Some(0)) = (normals.as_ref(), normals_mode) {
                for (output_corner, (point_index, _)) in triangle.iter().enumerate() {
                    if let Some(normal) = normal_values.get(*point_index) {
                        normal_samples.push(CornerNormal {
                            face,
                            corner: output_corner as u32,
                            normal: transform_normal(&world.linear, *normal),
                        });
                    }
                }
            }
            state.total_faces += 1;
        }
        flat_cursor += count;
    }
    if mesh.face_count() == 0 {
        state.report.warnings.push(format!("usda: mesh `{}` has no renderable faces and was skipped", prim.path));
        return Ok(());
    }
    axis_check_warnings(state, prim, &uvs, uv_mode, &normals, normals_mode);
    mesh.set_corner_uvs(&uv_samples)?;
    mesh.set_corner_normals(&normal_samples)?;
    state.total_uvs += uv_samples.len();
    state.total_normals += normal_samples.len();
    state.total_vertices += points.len();
    state.mesh_counter += 1;
    let base_name = if prim.name.trim().is_empty() {
        format!("usda_mesh_{}", state.mesh_counter)
    } else {
        prim.name.trim().to_string()
    };
    let definition_name = dedupe_name(&base_name, &state.used_definitions);
    state.used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(&base_name, &state.used_objects);
    state.used_objects.insert(object_name.clone());
    let definition = state.document.add_definition(&definition_name, mesh)?;
    state.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok(())
}

fn report_warning_once(state: &mut BuildState<'_>, message: &str) {
    if !state.report.warnings.iter().any(|existing| existing == message) {
        state.report.warnings.push(message.to_string());
    }
}

fn axis_check_warnings(
    _state: &mut BuildState<'_>,
    _prim: &UsdPrim,
    _uvs: &Option<Vec<[f32; 2]>>,
    _uv_mode: Option<u8>,
    _normals: &Option<Vec<[f32; 3]>>,
    _normals_mode: Option<u8>,
) {
    // Reserved for source-axis diagnostics; UVs follow the USD st convention
    // (origin at lower-left) and are stored directly as V-up corner UVs.
}

fn visit_prim(
    prim: &UsdPrim,
    parent_world: Affine,
    parent_binding: Option<&str>,
    state: &mut BuildState<'_>,
) -> Result<(), Error> {
    let local = parse_xform(prim, &mut state.report);
    let resets = prim
        .props
        .get("xformOpOrder")
        .and_then(|prop| prop.value.as_ref())
        .and_then(token_list)
        .is_some_and(|tokens| tokens.iter().any(|token| token == "!resetXformStack!"));
    let world = if resets { local } else { parent_world.compose(&local) };
    let binding = prim
        .props
        .get("material:binding")
        .and_then(|prop| prop.target.clone())
        .or_else(|| parent_binding.map(ToString::to_string));
    if prim.typ == "Mesh" {
        build_mesh_prim(prim, world, binding.as_deref(), state)?;
    } else if matches!(
        prim.typ.as_str(),
        "Cube" | "Sphere" | "Cone" | "Cylinder" | "Plane" | "Capsule" | "BasisCurves" | "Points"
    ) {
        let message = format!(
            "usda: `{}` primitive `{}` is not mapped; only Mesh geometry is imported",
            prim.typ, prim.path
        );
        report_warning_once(state, &message);
    }
    for child in &prim.children {
        visit_prim(child, world, binding.as_deref(), state)?;
    }
    Ok(())
}

/// Parses one ASCII USDA layer text into its metadata, prims and sublayer declarations.
fn parse_usda_layer(bytes: &[u8]) -> Result<Layer, Error> {
    if bytes.starts_with(b"PXR-USDC") {
        return Err(Error::invalid_input("usda: binary USDC files are not supported; export ASCII USDA"));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(Error::invalid_input("usda: USDZ archives are not supported; extract and export ASCII USDA"));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("usda: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let trimmed = text.trim_start();
    if !trimmed.starts_with("#usda 1.0") {
        return Err(Error::invalid_input(
            "usda: expected an ASCII `#usda 1.0` header (binary USD is not supported)",
        ));
    }
    // Remove the header line before lexing; `#` comments are ignored by the lexer.
    let body = match trimmed.find('\n') {
        Some(index) => &trimmed[index + 1..],
        None => "",
    };
    let tokens = lex(body)?;
    let mut parser = Parser::new(tokens);
    parser.parse_layer()
}

/// Merges a stronger layer's prim into the composed prim list.
///
/// A stronger prim keeps its own definition type, overrides only the properties
/// it authors, and recurses into children. Properties the stronger layer leaves
/// unauthored continue to come from the weaker layer.
fn merge_prim_into(prims: &mut Vec<UsdPrim>, incoming: UsdPrim) {
    if let Some(existing) = prims.iter_mut().find(|candidate| candidate.path == incoming.path) {
        if !incoming.typ.is_empty() {
            existing.typ = incoming.typ;
        }
        for (name, incoming_prop) in incoming.props {
            match existing.props.get_mut(&name) {
                None => {
                    existing.props.insert(name, incoming_prop);
                }
                Some(existing_prop) => {
                    if incoming_prop.value.is_some() {
                        existing_prop.value = incoming_prop.value;
                    }
                    if incoming_prop.target.is_some() {
                        existing_prop.target = incoming_prop.target;
                    }
                    existing_prop.meta.extend(incoming_prop.meta);
                }
            }
        }
        for child in incoming.children {
            merge_prim_into(&mut existing.children, child);
        }
    } else {
        prims.push(incoming);
    }
}

/// Normalizes one sub-layer asset path against the directory of the layer
/// that declared it. Absolute paths, schemes and parent escapes are refused.
fn normalize_layer_uri(base_dir: &str, uri: &str) -> Result<String, Error> {
    let cleaned = uri.trim().trim_matches('"').replace('\\', "/");
    if cleaned.is_empty() {
        return Err(Error::invalid_input("usda: empty subLayer asset path"));
    }
    if cleaned.starts_with('/') || cleaned.contains("://") {
        return Err(Error::invalid_input(format!(
            "usda: subLayer `{uri}` must be a package-relative path"
        )));
    }
    let joined = if base_dir.is_empty() { cleaned } else { format!("{base_dir}/{cleaned}") };
    let mut parts = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(Error::invalid_input(format!(
                        "usda: subLayer `{uri}` escapes the asset root"
                    )));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(Error::invalid_input(format!("usda: invalid subLayer path `{uri}`")));
    }
    Ok(parts.join("/"))
}

fn layer_directory(key: &str) -> &str {
    key.rsplit_once('/').map(|(directory, _)| directory).unwrap_or("")
}

fn lookup_layer<'a>(key: &str, resources: &'a BTreeMap<String, Vec<u8>>) -> Option<&'a [u8]> {
    if let Some(bytes) = resources.get(key) {
        return Some(bytes.as_slice());
    }
    let mut matches = resources.iter().filter(|(candidate, _)| candidate.eq_ignore_ascii_case(key));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.1.as_slice())
}

/// Appends layers in strong-to-weak depth-first order: the declaring layer is
/// strongest, followed by each sub-layer in declaration order and its own
/// strongest descendants.
fn collect_layer_stack(
    layer: &Layer,
    base_dir: &str,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root_meters: f64,
    root_up: &str,
    active: &mut Vec<String>,
    seen: &mut BTreeSet<String>,
    stack: &mut Vec<Vec<UsdPrim>>,
    report: &mut ImportReport,
) -> Result<(), Error> {
    stack.push(layer.prims.clone());
    for uri in &layer.sub_layers {
        let key = normalize_layer_uri(base_dir, uri)?;
        if active.iter().any(|candidate| candidate == &key) {
            let mut chain = active.join(" -> ");
            if !chain.is_empty() {
                chain.push_str(" -> ");
            }
            chain.push_str(&key);
            return Err(Error::invalid_input(format!(
                "usda: cyclic subLayer dependency: {chain}"
            )));
        }
        if !seen.insert(key.clone()) {
            // A shared dependency is already composed at its stronger position.
            continue;
        }
        let Some(bytes) = lookup_layer(&key, resources) else {
            if strict {
                return Err(Error::invalid_input(format!(
                    "usda: subLayer `{uri}` (resolved as `{key}`) is declared but the file was not provided; sub-layer dependencies must be supplied"
                )));
            }
            report.warnings.push(format!(
                "usda: subLayer `{uri}` (resolved as `{key}`) was declared but not provided and was not composed"
            ));
            continue;
        };
        let child = match parse_usda_layer(bytes) {
            Ok(child) => child,
            Err(error) => {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "usda: subLayer `{key}` could not be composed: {error}"
                    )));
                }
                report.warnings.push(format!(
                    "usda: subLayer `{key}` could not be composed: {error}"
                ));
                continue;
            }
        };
        if (child.meters_per_unit - root_meters).abs() > f64::EPSILON
            || !child.up_axis.eq_ignore_ascii_case(root_up)
        {
            let message = format!(
                "usda: subLayer `{key}` uses metersPerUnit {} / upAxis {} while the root layer uses {} / {}; it was not composed",
                child.meters_per_unit, child.up_axis, root_meters, root_up
            );
            if strict {
                return Err(Error::invalid_input(message));
            }
            report.warnings.push(message);
            continue;
        }
        active.push(key.clone());
        collect_layer_stack(
            &child,
            layer_directory(&key),
            resources,
            strict,
            root_meters,
            root_up,
            active,
            seen,
            stack,
            report,
        )?;
        active.pop();
    }
    Ok(())
}

/// Composes a layer and its sub-layers. Weakest layers are merged first so the
/// strongest authored opinion wins per property; a layer reached twice stays at
/// its strongest position while recursion is detected through the active stack.
fn compose_sub_layers(
    layer: &mut Layer,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    report: &mut ImportReport,
) -> Result<(), Error> {
    let root_meters = layer.meters_per_unit;
    let root_up = layer.up_axis.clone();
    let mut stack = Vec::new();
    let mut active = Vec::new();
    let mut seen = BTreeSet::new();
    collect_layer_stack(
        layer,
        "",
        resources,
        strict,
        root_meters,
        &root_up,
        &mut active,
        &mut seen,
        &mut stack,
        report,
    )?;
    let mut composed = Vec::new();
    for prims in stack.iter().rev() {
        for prim in prims {
            merge_prim_into(&mut composed, prim.clone());
        }
    }
    layer.prims = composed;
    Ok(())
}

/// Imports one ASCII USDA scene into an editable document.
pub(crate) fn import_usda_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = resource_map(root, resources);
    let mut report = ImportReport::default();
    let mut layer = parse_usda_layer(bytes)?;
    compose_sub_layers(&mut layer, &map, strict, &mut report)?;
    if layer.prims.is_empty() {
        return Err(Error::invalid_input("usda: layer contains no prims"));
    }
    let document = MeshDocument::new();
    let mut materials = BTreeMap::new();
    collect_materials(&layer.prims, &mut materials, &mut report);

    let unit_mm = layer.meters_per_unit * 1000.0;
    if !unit_mm.is_finite() || unit_mm <= 0.0 {
        return Err(Error::invalid_input("usda: metersPerUnit produces an invalid millimetre scale"));
    }
    let global = match layer.up_axis.trim().to_ascii_uppercase().as_str() {
        "Y" => Affine::scale([unit_mm as f32, unit_mm as f32, unit_mm as f32]),
        "Z" => {
            // Z-up to Y-up: (x, y, z) -> (x, z, -y), i.e. -90 degrees around X.
            let up = Affine::rotate(rotation_x(-90.0));
            Affine::scale([unit_mm as f32, unit_mm as f32, unit_mm as f32]).compose(&up)
        }
        other => {
            report.warnings.push(format!(
                "usda: upAxis `{other}` is not Y or Z; coordinates were kept in the layer frame"
            ));
            Affine::scale([unit_mm as f32, unit_mm as f32, unit_mm as f32])
        }
    };
    if layer.warnings.animated > 0 {
        report.warnings.push(format!(
            "usda: {} time-sampled or spline property value(s) are not evaluated; static default values were imported",
            layer.warnings.animated
        ));
    }
    if layer.warnings.over_class > 0 {
        report.warnings.push(format!(
            "usda: {} `over`/`class` prim declaration(s) were not mapped",
            layer.warnings.over_class
        ));
    }
    if layer.warnings.variants > 0 {
        report.warnings.push(format!(
            "usda: {} variant declaration(s) were not mapped",
            layer.warnings.variants
        ));
    }
    if layer.warnings.external_refs > 0 {
        report.warnings.push(format!(
            "usda: {} external reference declaration(s) were not resolved",
            layer.warnings.external_refs
        ));
    }
    if !layer.warnings.unsupported_statements.is_empty() {
        let list = layer.warnings.unsupported_statements.iter().cloned().collect::<Vec<_>>().join(", ");
        report.warnings.push(format!("usda: unsupported statement token(s) skipped ({list})"));
    }

    let mut state = BuildState {
        document,
        report,
        resources: &map,
        strict,
        materials: &materials,
        material_slots: BTreeMap::new(),
        used_definitions: BTreeSet::new(),
        used_objects: BTreeSet::new(),
        mesh_counter: 0,
        total_vertices: 0,
        total_faces: 0,
        total_uvs: 0,
        total_normals: 0,
    };
    for prim in &layer.prims {
        visit_prim(prim, global, None, &mut state)?;
    }
    let BuildState {
        document,
        mut report,
        mesh_counter,
        total_vertices,
        total_faces,
        total_uvs,
        total_normals,
        ..
    } = state;
    if mesh_counter == 0 || document.objects().is_empty() {
        return Err(Error::invalid_input("usda: scene has no renderable Mesh prims"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = total_vertices;
    report.faces = total_faces;
    report.uv_corners = total_uvs;
    report.textures = document.textures().len();
    let _ = total_normals;
    Ok((document, report))
}