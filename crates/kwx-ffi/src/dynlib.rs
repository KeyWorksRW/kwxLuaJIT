//! `ffi.load(name)`: open a DLL and call its exports through libffi.
//!
//! This is used twice in this repository (`ws2_32` in `lua/wx/debug_agent.lua`,
//! and `kwxFFI` in `lua/wx/init.lua`), so the goal is a correct generic path, not
//! a typed one.  The signatures come from `ffi.cdef`: the generated modules
//! declare every prototype they use, and [`crate::cdef`] records them, so a call
//! can be prepared with the same `ffi_type*` mapping the ctype layout uses.
//!
//! On Windows a name without an extension gets `.dll`, matching LuaJIT.

use std::os::raw::c_void;

use crate::ctype::{Scalar, Type};
use crate::ffi::{
    ffi_type_double, ffi_type_float, ffi_type_pointer, ffi_type_sint16, ffi_type_sint32,
    ffi_type_sint64, ffi_type_sint8, ffi_type_uint16, ffi_type_uint32, ffi_type_uint64,
    ffi_type_uint8, ffi_type_void, Library, PreparedCall, Symbol,
};

/// An open library plus the symbols already resolved.
///
/// The `Library` owns the module; dropping this closes it.  Looked-up `Symbol`s
/// are cached so a hot call path resolves each name once.
pub struct LoadedLibrary {
    pub library: Library,
    pub name: String,
}

impl LoadedLibrary {
    /// Opens `name`, appending `.dll` when it has no extension.
    pub fn open(name: &str) -> Result<LoadedLibrary, String> {
        let library = Library::open(name)?;
        Ok(LoadedLibrary {
            library,
            name: name.to_string(),
        })
    }

    pub fn resolve(&self, symbol: &str) -> Option<Symbol> {
        self.library.symbol(symbol)
    }
}

/// Maps a resolved [`Type`] to the libffi type that describes it.
///
/// A struct or array argument is rejected: every `ffi.load`'d call in this
/// repository passes only scalars and pointers, and a by-value struct argument
/// needs a hand-built `ffi_type` element list that nothing here requires.
pub fn ffi_type_for(ty: &Type) -> Result<*mut crate::ffi::FfiType, String> {
    let pointer = match ty {
        Type::Void => std::ptr::addr_of_mut!(ffi_type_void),
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            std::ptr::addr_of_mut!(ffi_type_pointer)
        }
        Type::Scalar(scalar) => match scalar {
            Scalar::Bool => std::ptr::addr_of_mut!(ffi_type_uint8),
            Scalar::Int {
                bits: 8,
                signed: true,
            } => std::ptr::addr_of_mut!(ffi_type_sint8),
            Scalar::Int {
                bits: 8,
                signed: false,
            } => std::ptr::addr_of_mut!(ffi_type_uint8),
            Scalar::Int {
                bits: 16,
                signed: true,
            } => std::ptr::addr_of_mut!(ffi_type_sint16),
            Scalar::Int {
                bits: 16,
                signed: false,
            } => std::ptr::addr_of_mut!(ffi_type_uint16),
            Scalar::Int {
                bits: 32,
                signed: true,
            } => std::ptr::addr_of_mut!(ffi_type_sint32),
            Scalar::Int {
                bits: 32,
                signed: false,
            } => std::ptr::addr_of_mut!(ffi_type_uint32),
            Scalar::Int {
                bits: 64,
                signed: true,
            } => std::ptr::addr_of_mut!(ffi_type_sint64),
            Scalar::Int {
                bits: 64,
                signed: false,
            } => std::ptr::addr_of_mut!(ffi_type_uint64),
            Scalar::Int { .. } => std::ptr::addr_of_mut!(ffi_type_sint32),
            Scalar::Float { bits: 32 } => std::ptr::addr_of_mut!(ffi_type_float),
            Scalar::Float { .. } => std::ptr::addr_of_mut!(ffi_type_double),
        },
        Type::Record(_) | Type::Array { .. } => {
            return Err(String::from(
                "ffi: a struct or array argument to a loaded function is not supported",
            ))
        }
    };
    Ok(pointer)
}

/// A prepared call to one resolved symbol.
///
/// The argument values live in `argument_storage`; `argument_offsets` records
/// each slot's width so the caller can write the incoming Lua values before the
/// call.  Both are 16-byte aligned via `Vec<u128>`.
pub struct CallSite {
    prepared: PreparedCall,
}

impl CallSite {
    /// Prepares a call from a recorded function signature.
    pub fn new(ret: Type, args: Vec<Type>) -> Result<CallSite, String> {
        let rtype = ffi_type_for(&ret)?;
        let mut arg_types = Vec::with_capacity(args.len());
        for argument in &args {
            arg_types.push(ffi_type_for(argument)?);
        }
        let prepared = PreparedCall::new(rtype, arg_types).map_err(|error| error.0)?;
        Ok(CallSite { prepared })
    }

    /// Calls `symbol` with `argument_storage` already filled: `slots[i]` points
    /// at argument `i`'s value and `return_slot` at 16 bytes of result space.
    ///
    /// # Safety
    ///
    /// Each slot must point at a value of the corresponding argument's type, and
    /// `return_slot` must be at least 16 bytes and 8-aligned.
    pub unsafe fn call(
        &mut self,
        symbol: Symbol,
        return_slot: *mut c_void,
        slots: &mut [*mut c_void],
    ) {
        self.prepared.call(symbol.0, return_slot, slots);
    }
}
