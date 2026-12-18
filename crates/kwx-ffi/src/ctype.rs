//! A small C type system: the subset of C type syntax this repository's `ffi`
//! users actually write.
//!
//! Two syntaxes are parsed with the same tokenizer:
//!
//! * a **type string** as passed to `ffi.new`/`ffi.cast`/`ffi.typeof` —
//!   `int[1]`, `const char*`, `int(*)(void*, int)`, `struct sockaddr_in`;
//! * a **declaration** as recorded by `ffi.cdef` — the `typedef`s, `struct`
//!   bodies and function prototypes in `wx/*.lua` and `lua/wx/*.lua`.
//!
//! Nothing outside this file knows about C syntax.  A `Type` is fully resolved
//! when it is produced: typedef names are expanded and a `struct`'s field
//! layout is computed then, so `size_of`/`offset_of` need no registry.
//!
//! Deliberately unsupported: enums (the wx bindings expose constants as
//! functions, not enum types), bitfields, and struct arguments passed by value.
//! Each is rejected with a clear error rather than mis-sized.

use std::sync::Arc;

/// A built-in arithmetic type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    /// C `bool` / `_Bool`: one byte.
    Bool,
    /// A signed or unsigned integer of `bits` bits.
    Int { bits: u16, signed: bool },
    /// An IEEE float of `bits` bits (32 or 64).
    Float { bits: u16 },
}

impl Scalar {
    pub fn size(self) -> usize {
        match self {
            Scalar::Bool => 1,
            Scalar::Int { bits, .. } => (bits / 8) as usize,
            Scalar::Float { bits } => (bits / 8) as usize,
        }
    }

    pub fn align(self) -> usize {
        self.size()
    }
}

/// One field of a struct or union.
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    pub offset: usize,
}

/// A resolved struct or union layout.
#[derive(Clone, Debug)]
pub struct Record {
    pub name: String,
    pub is_union: bool,
    pub fields: Vec<Field>,
    pub size: usize,
    pub align: usize,
}

/// A resolved C type.
#[derive(Clone, Debug)]
pub enum Type {
    Void,
    Scalar(Scalar),
    Pointer {
        to: Box<Type>,
        is_const: bool,
    },
    /// `len == None` is the unbound `T[?]` form; the length is supplied by the
    /// initializer at `ffi.new` time.
    Array {
        of: Box<Type>,
        len: Option<usize>,
    },
    Record(Arc<Record>),
    /// `R(*)(A, ...)`.  Its size is a pointer's; casting a Lua closure to it
    /// acquires a trampoline slot.
    FunctionPointer {
        ret: Box<Type>,
        args: Vec<Type>,
        vararg: bool,
    },
}

impl Type {
    pub fn size(&self) -> usize {
        match self {
            Type::Void => 0,
            Type::Scalar(scalar) => scalar.size(),
            Type::Pointer { .. } => 8,
            Type::FunctionPointer { .. } => 8,
            Type::Array { of, len } => of.size() * len.unwrap_or(0),
            Type::Record(record) => record.size,
        }
    }

    pub fn align(&self) -> usize {
        match self {
            Type::Void => 1,
            Type::Scalar(scalar) => scalar.align(),
            Type::Pointer { .. } | Type::FunctionPointer { .. } => 8,
            Type::Array { of, .. } => of.align(),
            Type::Record(record) => record.align,
        }
    }

    pub fn is_pointer(&self) -> bool {
        matches!(self, Type::Pointer { .. } | Type::FunctionPointer { .. })
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, Type::Scalar(Scalar::Bool | Scalar::Int { .. }))
    }

    #[allow(dead_code)]
    pub fn is_float(&self) -> bool {
        matches!(self, Type::Scalar(Scalar::Float { .. }))
    }

    /// True for a `void` pointer and for a pointer to `void`.
    #[allow(dead_code)]
    pub fn points_to_void(&self) -> bool {
        matches!(self, Type::Pointer { to, .. } if matches!(**to, Type::Void))
    }

    /// A canonical spelling, used by `tostring(ctype)`.
    pub fn display(&self) -> String {
        match self {
            Type::Void => String::from("void"),
            Type::Scalar(scalar) => scalar_name(*scalar).to_string(),
            Type::Pointer { to, is_const } => {
                let const_part = if *is_const { "const " } else { "" };
                format!("{const_part}{}*", to.display())
            }
            Type::Array { of, len } => match len {
                Some(length) => format!("{}[{length}]", of.display()),
                None => format!("{}[?]", of.display()),
            },
            Type::Record(record) => {
                let keyword = if record.is_union { "union" } else { "struct" };
                format!("{keyword} {}", record.name)
            }
            Type::FunctionPointer { ret, args, vararg } => {
                let mut params: Vec<String> = args.iter().map(Type::display).collect();
                if *vararg {
                    params.push(String::from("..."));
                }
                if params.is_empty() {
                    params.push(String::from("void"));
                }
                format!("{}(*)({})", ret.display(), params.join(", "))
            }
        }
    }
}

fn scalar_name(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "bool",
        Scalar::Int {
            bits: 8,
            signed: true,
        } => "int8_t",
        Scalar::Int {
            bits: 8,
            signed: false,
        } => "uint8_t",
        Scalar::Int {
            bits: 16,
            signed: true,
        } => "int16_t",
        Scalar::Int {
            bits: 16,
            signed: false,
        } => "uint16_t",
        Scalar::Int {
            bits: 32,
            signed: true,
        } => "int32_t",
        Scalar::Int {
            bits: 32,
            signed: false,
        } => "uint32_t",
        Scalar::Int {
            bits: 64,
            signed: true,
        } => "int64_t",
        Scalar::Int {
            bits: 64,
            signed: false,
        } => "uint64_t",
        Scalar::Int { .. } => "int",
        Scalar::Float { bits: 32 } => "float",
        Scalar::Float { .. } => "double",
    }
}

/// True for a single C keyword that must be combined with others before it is a
/// type (`unsigned`, `long`, `signed`, `short`, `const`, `volatile`).  These must
/// not take the single-identifier builtin shortcut in `parse_base`.
fn is_keyword_fragment(name: &str) -> bool {
    matches!(
        name,
        "unsigned" | "signed" | "long" | "short" | "const" | "volatile"
    )
}

/// The built-in typedef names that mean the same thing on every platform this
/// binary targets (LLP64: `long` is 4 bytes, pointers are 8).
fn builtin_scalar(name: &str) -> Option<Scalar> {
    let scalar = match name {
        "void" => return None, // handled by the parser, not a scalar
        "bool" | "_Bool" => Scalar::Bool,
        "char" | "int8_t" | "signed char" => Scalar::Int {
            bits: 8,
            signed: true,
        },
        "unsigned char" | "uint8_t" | "BYTE" => Scalar::Int {
            bits: 8,
            signed: false,
        },
        "short" | "short int" | "int16_t" | "signed short" => Scalar::Int {
            bits: 16,
            signed: true,
        },
        "unsigned short" | "uint16_t" | "WORD" => Scalar::Int {
            bits: 16,
            signed: false,
        },
        "int" | "int32_t" | "signed" | "signed int" => Scalar::Int {
            bits: 32,
            signed: true,
        },
        "unsigned" | "unsigned int" | "uint32_t" | "DWORD" => Scalar::Int {
            bits: 32,
            signed: false,
        },
        // LLP64: `long` is 4 bytes on Windows x64.
        "long" | "long int" | "signed long" => Scalar::Int {
            bits: 32,
            signed: true,
        },
        "unsigned long" | "SOCKET" => Scalar::Int {
            bits: 32,
            signed: false,
        },
        "long long" | "int64_t" => Scalar::Int {
            bits: 64,
            signed: true,
        },
        "unsigned long long" | "uint64_t" => Scalar::Int {
            bits: 64,
            signed: false,
        },
        "size_t" | "uintptr_t" | "lua_Unsigned" => Scalar::Int {
            bits: 64,
            signed: false,
        },
        "intptr_t" | "ptrdiff_t" | "ssize_t" | "lua_Integer" => Scalar::Int {
            bits: 64,
            signed: true,
        },
        "float" => Scalar::Float { bits: 32 },
        "double" => Scalar::Float { bits: 64 },
        _ => return None,
    };
    Some(scalar)
}

/// One lexical token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Ident(String),
    Number(u64),
    Punct(String),
}

/// Splits C source into tokens, dropping comments and preprocessor lines.
pub fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut tokens = Vec::new();
    let mut at_line_start = true;

    while index < bytes.len() {
        let byte = bytes[index];

        // Newlines matter only for tracking `#define` lines.
        if byte == b'\n' {
            at_line_start = true;
            index += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }

        // Comments.
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
            continue;
        }

        // Preprocessor directives are not declarations we model.
        if byte == b'#' && at_line_start {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        at_line_start = false;

        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            tokens.push(Token::Ident(source[start..index].to_string()));
            continue;
        }

        if byte.is_ascii_digit() {
            let start = index;
            if byte == b'0' && matches!(bytes.get(index + 1), Some(b'x' | b'X')) {
                index += 2;
                while index < bytes.len() && bytes[index].is_ascii_hexdigit() {
                    index += 1;
                }
                let value = u64::from_str_radix(&source[start + 2..index], 16)
                    .map_err(|_| format!("bad hex literal '{}'", &source[start..index]))?;
                tokens.push(Token::Number(value));
            } else {
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                // A trailing integer suffix (u, l, ll) is accepted and ignored.
                while index < bytes.len() && matches!(bytes[index], b'u' | b'U' | b'l' | b'L') {
                    index += 1;
                }
                let digits = source[start..index].trim_end_matches(['u', 'U', 'l', 'L']);
                let value = digits
                    .parse::<u64>()
                    .map_err(|_| format!("bad integer literal '{digits}'"))?;
                tokens.push(Token::Number(value));
            }
            continue;
        }

        if byte == b'.'
            && bytes.get(index + 1) == Some(&b'.')
            && bytes.get(index + 2) == Some(&b'.')
        {
            tokens.push(Token::Punct(String::from("...")));
            index += 3;
            continue;
        }
        if b"*()[],;{}:?".contains(&byte) {
            tokens.push(Token::Punct((byte as char).to_string()));
            index += 1;
            continue;
        }

        return Err(format!(
            "unexpected character '{}' in C type or declaration",
            byte as char
        ));
    }

    Ok(tokens)
}

/// A cursor over a token list.
pub struct Parser<'a> {
    pub(crate) tokens: &'a [Token],
    pub(crate) pos: usize,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: &'a [Token]) -> Parser<'a> {
        Parser { tokens, pos: 0 }
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    pub fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    pub fn next(&mut self) -> Option<&'a Token> {
        let token = self.tokens.get(self.pos);
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    pub(crate) fn peek_ident(&self) -> Option<&'a str> {
        match self.tokens.get(self.pos) {
            Some(Token::Ident(text)) => Some(text.as_str()),
            _ => None,
        }
    }

    fn peek_punct(&self) -> Option<&'a str> {
        match self.tokens.get(self.pos) {
            Some(Token::Punct(text)) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Consumes `punct` if it is next; reports whether it did.
    pub fn eat(&mut self, punct: &str) -> bool {
        self.eat_punct(punct)
    }

    fn eat_punct(&mut self, punct: &str) -> bool {
        if self.peek_punct() == Some(punct) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, punct: &str) -> Result<(), String> {
        if self.eat_punct(punct) {
            Ok(())
        } else {
            Err(format!("expected '{punct}' in C declaration"))
        }
    }
}

/// A declaration recorded by `ffi.cdef`: a function prototype the `ffi.C` and
/// `ffi.load` paths call through libffi.
#[derive(Clone, Debug)]
pub struct FunctionSig {
    pub ret: Type,
    pub args: Vec<Type>,
    /// A vararg prototype records `...`; the call path currently requires an
    /// exact argument count, so this is recorded for a later phase.
    #[allow(dead_code)]
    pub vararg: bool,
}

/// Names a declaration parser records, so type strings can refer to them.
#[derive(Default, Clone, Debug)]
pub struct DeclarationSet {
    pub aliases: std::collections::HashMap<String, Type>,
    pub records: std::collections::HashMap<String, Arc<Record>>,
    /// Function prototypes: the name a `ffi.C.name` or `ffi.load` path resolves.
    pub functions: std::collections::HashMap<String, FunctionSig>,
}

/// Parses a type string such as `int[1]` or `void(*)(void*)`.
pub fn parse_type_string(text: &str, decls: &DeclarationSet) -> Result<Type, String> {
    let tokens = tokenize(text)?;
    let mut parser = Parser::new(&tokens);
    let ty = parse_type(&mut parser, decls)?;
    if !parser.at_end() {
        return Err(format!("trailing tokens after C type '{text}'"));
    }
    Ok(ty)
}

/// Parses a base type and its pointer/array/function suffixes, with no
/// declarator name.  This is the entry point for a type string.
pub fn parse_type(parser: &mut Parser<'_>, decls: &DeclarationSet) -> Result<Type, String> {
    let base = parse_base(parser, decls)?;

    // Pointer prefixes, with optional `const` after each `*`.
    let mut ty = base;
    loop {
        if !parser.eat_punct("*") {
            break;
        }
        let mut is_const = false;
        while let Some(Token::Ident(word)) = parser.peek() {
            match word.as_str() {
                "const" => is_const = true,
                "restrict" | "volatile" => {}
                _ => break,
            }
            parser.pos += 1;
        }
        ty = Type::Pointer {
            to: Box::new(ty),
            is_const,
        };
    }

    // Function-pointer declarator: `( * ) ( params )`.
    if parser.peek_punct() == Some("(")
        && matches!(
            parser.tokens.get(parser.pos + 1),
            Some(Token::Punct(text)) if text == "*"
        )
    {
        parser.pos += 1;
        parser.expect_punct("*")?;
        parser.expect_punct(")")?;
        parser.expect_punct("(")?;
        let (args, vararg) = parse_parameters_open(parser, decls)?;
        return Ok(Type::FunctionPointer {
            ret: Box::new(ty),
            args,
            vararg,
        });
    }

    // Array suffixes (innermost-last): `int[2][3]`.
    while parser.eat_punct("[") {
        let len = parse_array_length(parser)?;
        ty = Type::Array {
            of: Box::new(ty),
            len,
        };
    }

    Ok(ty)
}

/// Parses the inside of `[ ... ]` after the opening bracket was consumed.
fn parse_array_length(parser: &mut Parser<'_>) -> Result<Option<usize>, String> {
    if parser.eat_punct("]") {
        return Ok(None);
    }
    if parser.eat_punct("?") {
        parser.expect_punct("]")?;
        return Ok(None);
    }
    match parser.next() {
        Some(Token::Number(value)) => {
            parser.expect_punct("]")?;
            Ok(Some(*value as usize))
        }
        _ => Err(String::from(
            "array bound must be an integer, '?', or empty",
        )),
    }
}

/// Like [`parse_type`] but also reports the declarator name; used by the
/// declaration parser for fields, parameters, typedefs and prototypes.
pub fn parse_type_named(
    parser: &mut Parser<'_>,
    decls: &DeclarationSet,
) -> Result<(Type, String), String> {
    let base = parse_base(parser, decls)?;

    let mut ty = base;
    while parser.eat_punct("*") {
        let mut is_const = false;
        while let Some(Token::Ident(word)) = parser.peek() {
            match word.as_str() {
                "const" => is_const = true,
                "restrict" | "volatile" => {}
                _ => break,
            }
            parser.pos += 1;
        }
        ty = Type::Pointer {
            to: Box::new(ty),
            is_const,
        };
    }

    // Function pointer declarator.
    if parser.peek_punct() == Some("(")
        && matches!(
            parser.tokens.get(parser.pos + 1),
            Some(Token::Punct(text)) if text == "*"
        )
    {
        parser.pos += 1;
        parser.expect_punct("*")?;
        let name = match parser.next() {
            Some(Token::Ident(text)) => text.clone(),
            _ => String::new(),
        };
        parser.expect_punct(")")?;
        parser.expect_punct("(")?;
        let (args, vararg) = parse_parameters_open(parser, decls)?;
        return Ok((
            Type::FunctionPointer {
                ret: Box::new(ty),
                args,
                vararg,
            },
            name,
        ));
    }

    // A declarator name is optional in a parameter or a bare type string; the
    // caller decides whether it needed one.  A punctuation token here means the
    // type ended without a name (`void*` inside `(void*)`).
    let name = match parser.peek() {
        Some(Token::Ident(text)) => {
            let text = text.clone();
            parser.pos += 1;
            text
        }
        Some(Token::Punct(_)) | None => String::new(),
        _ => return Err(String::from("expected a declarator name")),
    };

    while parser.eat_punct("[") {
        let len = parse_array_length(parser)?;
        ty = Type::Array {
            of: Box::new(ty),
            len,
        };
    }

    Ok((ty, name))
}

/// Parses a base type: builtin keyword sequence, `struct`/`union` body, or a
/// typedef name.
fn parse_base(parser: &mut Parser<'_>, decls: &DeclarationSet) -> Result<Type, String> {
    // `struct` / `union` (with or without a body).
    if let Some(keyword) = parser.peek_ident() {
        if keyword == "struct" || keyword == "union" {
            let is_union = keyword == "union";
            parser.pos += 1;
            let tag = match parser.peek() {
                Some(Token::Ident(name)) if parser.peek_punct() != Some("{") => {
                    let name = name.clone();
                    // A body may still follow the tag: `struct X { ... }`.
                    parser.pos += 1;
                    Some(name)
                }
                _ => None,
            };
            if parser.peek_punct() == Some("{") {
                let fields = parse_record_body(parser, decls)?;
                let (size, align, fields) = layout(is_union, fields);
                let name = tag.clone().unwrap_or_default();
                let record = Arc::new(Record {
                    name: name.clone(),
                    is_union,
                    fields,
                    size,
                    align,
                });
                return Ok(Type::Record(record));
            }
            let Some(tag) = tag else {
                return Err(String::from("anonymous struct type without a body"));
            };
            return decls
                .records
                .get(&tag)
                .cloned()
                .map(Type::Record)
                .ok_or_else(|| format!("unknown struct/union '{tag}'"));
        }
    }

    // A typedef alias, or a fixed-width integer / handle name that needs no
    // declaration (the standard `<stdint.h>` names and the Win32 handle typedefs
    // this repository casts directly, e.g. `ffi.cast('intptr_t', p)`).
    //
    // A C keyword that can begin a multi-word type (`unsigned`, `long`, …) must
    // not take this shortcut: it would consume one word and leave the rest as a
    // declarator name.
    if let Some(ident) = parser.peek_ident() {
        if let Some(alias) = decls.aliases.get(ident) {
            parser.pos += 1;
            return Ok(alias.clone());
        }
        if !is_keyword_fragment(ident) {
            if let Some(scalar) = builtin_scalar(ident) {
                parser.pos += 1;
                return Ok(Type::Scalar(scalar));
            }
        }
    }

    // Builtin keyword sequence.
    let mut words: Vec<String> = Vec::new();
    while let Some(ident) = parser.peek_ident() {
        let is_builtin = matches!(
            ident,
            "void"
                | "char"
                | "short"
                | "int"
                | "long"
                | "signed"
                | "unsigned"
                | "float"
                | "double"
                | "bool"
                | "_Bool"
                | "const"
                | "volatile"
        );
        if !is_builtin {
            break;
        }
        words.push(ident.to_string());
        parser.pos += 1;
    }

    if words.is_empty() {
        return Err(String::from("expected a C type name"));
    }

    let spelling = words.join(" ");

    // `void` is its own type, never a scalar.
    if spelling == "void" || spelling == "const void" {
        return Ok(Type::Void);
    }

    if let Some(scalar) = builtin_scalar(&spelling) {
        return Ok(Type::Scalar(scalar));
    }

    // Normalise the common multi-word integer spellings that `builtin_scalar`
    // does not list verbatim.
    let normalized = normalize_integer_words(&words);
    if let Some(scalar) = builtin_scalar(&normalized) {
        return Ok(Type::Scalar(scalar));
    }

    Err(format!("unknown C type '{spelling}'"))
}

/// Folds `[const] [unsigned|signed] [short|long...] [int|char]` into the
/// spellings `builtin_scalar` knows.
fn normalize_integer_words(words: &[String]) -> String {
    let mut unsigned = false;
    let mut signed = false;
    let mut long_count = 0;
    let mut short = false;
    let mut base = None;

    for word in words {
        match word.as_str() {
            "unsigned" => unsigned = true,
            "signed" => signed = true,
            "long" => long_count += 1,
            "short" => short = true,
            "int" => base = Some("int"),
            "char" => base = Some("char"),
            "const" | "volatile" => {}
            other => {
                base = Some(match other {
                    "float" => "float",
                    "double" => "double",
                    "bool" | "_Bool" => "bool",
                    _ => "int",
                })
            }
        }
    }

    let mut result = String::new();
    if unsigned {
        result.push_str("unsigned ");
    } else if signed && base != Some("char") {
        result.push_str("signed ");
    }
    if short {
        result.push_str("short ");
    }
    for _ in 0..long_count {
        result.push_str("long ");
    }
    if let Some(base) = base {
        result.push_str(base);
    }
    result.trim().to_string()
}

/// Parses `{ field; field; ... }` and returns the fields with no offsets yet.
fn parse_record_body(
    parser: &mut Parser<'_>,
    decls: &DeclarationSet,
) -> Result<Vec<(String, Type)>, String> {
    let mut fields = Vec::new();
    parser.expect_punct("{")?;
    while !parser.eat_punct("}") {
        if parser.at_end() {
            return Err(String::from("unterminated struct body"));
        }
        let (ty, name) = parse_type_named(parser, decls)?;
        if name.is_empty() {
            return Err(String::from("struct field without a name"));
        }
        parser.expect_punct(";")?;
        fields.push((name, ty));
    }
    Ok(fields)
}

/// Assigns offsets to `fields` and computes the record's size and alignment.
fn layout(is_union: bool, fields: Vec<(String, Type)>) -> (usize, usize, Vec<Field>) {
    let mut placed = Vec::with_capacity(fields.len());
    let mut offset = 0usize;
    let mut align = 1usize;

    for (name, ty) in fields {
        let field_align = ty.align().max(1);
        align = align.max(field_align);
        let field_offset = if is_union {
            0
        } else {
            offset = round_up(offset, field_align);
            offset
        };
        let size = ty.size();
        if !is_union {
            offset += size;
        }
        placed.push(Field {
            name,
            ty,
            offset: field_offset,
        });
    }

    let raw_size = if is_union {
        placed
            .iter()
            .map(|field| field.ty.size())
            .max()
            .unwrap_or(0)
    } else {
        offset
    };
    (round_up(raw_size, align), align, placed)
}

fn round_up(value: usize, align: usize) -> usize {
    if align == 0 {
        value
    } else {
        value.div_ceil(align) * align
    }
}

/// Parses a parameter list after its `(` has been consumed: `type, type, ...)`.
/// A sole `void` means none.
pub fn parse_parameters_open(
    parser: &mut Parser<'_>,
    decls: &DeclarationSet,
) -> Result<(Vec<Type>, bool), String> {
    let mut params = Vec::new();
    let mut vararg = false;

    if parser.eat_punct(")") {
        return Ok((params, vararg));
    }

    loop {
        if parser.eat_punct("...") {
            vararg = true;
            parser.expect_punct(")")?;
            break;
        }
        // A parameter may carry a name; only its type matters.
        let (ty, _name) = parse_type_named(parser, decls)?;
        if matches!(ty, Type::Void) && params.is_empty() && parser.peek_punct() == Some(")") {
            parser.pos += 1;
            break;
        }
        params.push(ty);
        if parser.eat_punct(",") {
            continue;
        }
        parser.expect_punct(")")?;
        break;
    }

    Ok((params, vararg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decls() -> DeclarationSet {
        DeclarationSet::default()
    }

    #[test]
    fn sizes_follow_windows_llp64() {
        let set = decls();
        assert_eq!(parse_type_string("int", &set).unwrap().size(), 4);
        assert_eq!(parse_type_string("long", &set).unwrap().size(), 4);
        assert_eq!(parse_type_string("long long", &set).unwrap().size(), 8);
        assert_eq!(parse_type_string("void*", &set).unwrap().size(), 8);
        assert_eq!(parse_type_string("intptr_t", &set).unwrap().size(), 8);
        assert_eq!(parse_type_string("double", &set).unwrap().size(), 8);
    }

    #[test]
    fn parses_arrays_and_function_pointers() {
        let set = decls();
        let array = parse_type_string("int[1]", &set).unwrap();
        assert_eq!(array.size(), 4);
        assert!(matches!(array, Type::Array { .. }));

        let hook = parse_type_string("void(*)(void*, int)", &set).unwrap();
        assert!(matches!(hook, Type::FunctionPointer { .. }));
        assert_eq!(hook.size(), 8);

        let spaced = parse_type_string("void* (*)(void*)", &set).unwrap();
        match spaced {
            Type::FunctionPointer { ret, args, .. } => {
                assert!(ret.points_to_void());
                assert_eq!(args.len(), 1);
            }
            other => panic!("expected a function pointer, got {other:?}"),
        }
    }

    #[test]
    fn parses_a_typedef_and_a_struct() {
        let mut set = DeclarationSet::default();
        let tokens = tokenize("typedef unsigned int SOCKET; int x;").unwrap();
        let mut parser = Parser::new(&tokens);
        assert_eq!(parser.peek_ident(), Some("typedef"));
        parser.pos += 1;
        let (ty, name) = parse_type_named(&mut parser, &set).unwrap();
        assert_eq!(name, "SOCKET");
        assert_eq!(ty.size(), 4);
        parser.expect_punct(";").unwrap();
        set.aliases.insert(name, ty);

        let from_alias = parse_type_string("SOCKET", &set).unwrap();
        assert_eq!(from_alias.size(), 4);
    }

    #[test]
    fn lays_out_a_struct_with_alignment() {
        let mut set = DeclarationSet::default();
        let tokens = tokenize("struct S { char a; int b; };").unwrap();
        let mut parser = Parser::new(&tokens);
        let ty = parse_type(&mut parser, &set).unwrap();
        match &ty {
            Type::Record(record) => {
                assert_eq!(record.fields[0].offset, 0);
                assert_eq!(record.fields[1].offset, 4);
                assert_eq!(record.size, 8);
                assert_eq!(record.align, 4);
            }
            other => panic!("expected a record, got {other:?}"),
        }
        let name = match &ty {
            Type::Record(record) => record.name.clone(),
            _ => unreachable!(),
        };
        if let Type::Record(record) = ty {
            set.records.insert(name, record);
        }
        let via_tag = parse_type_string("struct S", &set).unwrap();
        assert_eq!(via_tag.size(), 8);
    }
}
