//! `ffi.cdef`: record C declarations and expose them to `ctype`.
//!
//! Real `ffi.cdef` calls in user code number zero (measured, `.private/luaport/
//! feasibility.md` D3.1), but the generated tree calls it 983 times and
//! `lua/wx/` 4 times, so it must accept and record, and it must never raise on a
//! declaration form this repository actually emits.
//!
//! Recording matters beyond "does not raise": `ffi.C.name` and `ffi.load(name)`
//! call an export through libffi, and libffi needs the signature.  Those
//! signatures come from exactly these `cdef` texts, so the prototype parser here
//! is what makes `ffi.C` a real call path rather than a stub.
//!
//! The set is per state, not global: two states can have different `cdef`
//! histories, and a struct layout is only meaningful for the set it was declared
//! in.

use crate::ctype::{
    parse_parameters_open, parse_type, parse_type_named, tokenize, DeclarationSet, FunctionSig,
    Parser, Token, Type,
};

/// The parsed declarations of one state.
#[derive(Default, Clone, Debug)]
pub struct Cdefs {
    pub decls: DeclarationSet,
    /// Every text block recorded, in order, so a later phase can audit or re-emit
    /// what the generated modules declared.
    pub blocks: Vec<String>,
}

impl Cdefs {
    /// Records one `ffi.cdef[[ ... ]]` block.
    ///
    /// A construct this parser does not model is skipped rather than rejected:
    /// the generated modules include comments and preprocessor lines, and the
    /// contract is "must not raise".  Whatever *does* parse registers its
    /// typedef, record or prototype.
    pub fn record(&mut self, source: &str) {
        self.blocks.push(source.to_string());
        let Ok(tokens) = tokenize(source) else {
            return;
        };
        parse_declarations(&tokens, &mut self.decls);
    }

    /// Resolves a type string against the recorded declarations.
    pub fn type_of(&self, text: &str) -> Result<Type, String> {
        crate::ctype::parse_type_string(text, &self.decls)
    }

    /// The recorded signature of `name`, if any.
    pub fn function(&self, name: &str) -> Option<&FunctionSig> {
        self.decls.functions.get(name)
    }
}

/// Walks a token list and records every typedef, record and prototype it can
/// parse.  Errors are swallowed: a block that half-parses still yields whatever
/// was understood before the failure.
fn parse_declarations(tokens: &[Token], decls: &mut DeclarationSet) {
    let mut parser = Parser::new(tokens);

    while !parser.at_end() {
        let Some(word) = parser.peek_ident() else {
            parser.pos += 1;
            continue;
        };

        match word {
            "typedef" => {
                parser.pos += 1;
                if let Ok((ty, name)) = parse_type_named(&mut parser, decls) {
                    if !name.is_empty() {
                        decls.aliases.insert(name, ty);
                    }
                    let _ = parser.eat(";");
                    continue;
                }
                skip_to_semicolon(&mut parser);
            }
            "struct" | "union" => {
                let start = parser.pos;
                if let Ok(Type::Record(record)) = parse_type(&mut parser, decls) {
                    if !record.name.is_empty() {
                        decls.records.insert(record.name.clone(), record);
                    }
                    if parser.eat(";") {
                        continue;
                    }
                }
                parser.pos = start;
                skip_to_semicolon(&mut parser);
            }
            _ => {
                // A prototype `ret name(args);` or a variable.  Only the
                // prototype is modelled.
                if record_prototype(&mut parser, decls) {
                    continue;
                }
                skip_to_semicolon(&mut parser);
            }
        }
    }
}

/// Tries to read `ret name ( params ) ;` at the cursor and record a signature.
/// Returns false, restoring the cursor, when the form is not a prototype.
fn record_prototype(parser: &mut Parser<'_>, decls: &mut DeclarationSet) -> bool {
    let start = parser.pos;
    let Ok((ret, name)) = parse_type_named(parser, decls) else {
        parser.pos = start;
        return false;
    };
    if !parser.eat("(") {
        parser.pos = start;
        return false;
    }
    let Ok((args, vararg)) = parse_parameters_open(parser, decls) else {
        parser.pos = start;
        return false;
    };
    if !parser.eat(";") || name.is_empty() {
        parser.pos = start;
        return false;
    }
    decls
        .functions
        .insert(name, FunctionSig { ret, args, vararg });
    true
}

fn skip_to_semicolon(parser: &mut Parser<'_>) {
    while let Some(token) = parser.next() {
        if matches!(token, Token::Punct(text) if text == ";") {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cdefs;

    #[test]
    fn records_a_typedef_and_uses_it() {
        let mut cdefs = Cdefs::default();
        cdefs.record(
            "typedef unsigned int SOCKET;\n\
             typedef struct { unsigned short sin_family; char sin_zero[8]; } sockaddr_in;",
        );
        assert_eq!(cdefs.type_of("SOCKET").unwrap().size(), 4);
        let addr = cdefs.type_of("sockaddr_in").unwrap();
        // 2 bytes family, char array at offset 2, total 10 rounded to 2.
        assert_eq!(addr.size(), 10);
    }

    #[test]
    fn records_a_prototype() {
        let mut cdefs = Cdefs::default();
        cdefs.record("int WSAStartup(unsigned short version, void* data);");
        let sig = cdefs.function("WSAStartup").expect("recorded");
        assert_eq!(sig.args.len(), 2);
        assert!(sig.ret.is_integer());
    }

    #[test]
    fn records_a_prototype_with_a_multiword_return() {
        let mut cdefs = Cdefs::default();
        cdefs.record("unsigned long htonl(unsigned long hostlong);");
        let sig = cdefs.function("htonl").expect("recorded");
        assert_eq!(sig.args.len(), 1);
    }

    #[test]
    fn a_comment_only_block_records_without_panicking() {
        let mut cdefs = Cdefs::default();
        cdefs.record("// no real cdef calls in user code\n");
        assert_eq!(cdefs.blocks.len(), 1);
    }

    #[test]
    fn unmodelled_forms_do_not_raise() {
        let mut cdefs = Cdefs::default();
        cdefs.record("#define FOO 1\nenum E { A, B };\n");
        assert_eq!(cdefs.blocks.len(), 1);
    }
}
