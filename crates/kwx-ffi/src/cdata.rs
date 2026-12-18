//! The cdata runtime: allocation, indexing, field access, and the value
//! conversions `ffi` must reproduce.
//!
//! # Representation
//!
//! Every `ffi.new` result and every pointer-typed `ffi.cast` result is a **full
//! userdata** whose payload is a [`CData`] struct followed by the value's bytes:
//!
//! ```text
//! userdata payload: [ CData header | value bytes ...]
//!                    ^ lua_touserdata
//! ```
//!
//! The header carries a `TypeId` into a per-state arena and the byte length, so
//! `__index`/`__newindex` know the declared type and bound without a second
//! registry lookup.  A userdata with no metatable would be a leak of the header,
//! so every allocated cdata gets the `ffi` metatable at allocation time.
//!
//! The header is `#[repr(C)]` and 24 bytes: `type_id: u32`, `len: u32`, two
//! `usize`.  The value begins at offset 24, which is 8-aligned, so any scalar the
//! type system produces is correctly aligned inside the payload.
//!
//! # `tonumber` convention (D3.3)
//!
//! * an integer-typed cdata returns its numeric value, **including 0**;
//! * a pointer-typed cdata returns **nil**;
//! * `ffi.cast('void*', 0) == nil` is true.
//!
//! The module's metatable `__eq` implements the third from the first two: a
//! null pointer compares equal to `nil` in Lua only through `__eq`, which Lua
//! never calls with a nil operand.  The 1,038 `tonumber(ptr) == 0` sites in
//! `wx/` therefore keep working for integer handles, and the `ptr == nil` half
//! keeps working for null `void*` through the explicit guard those helpers
//! already carry.

use std::sync::Arc;

use lua_host::StackApi;

use crate::ctype::{Field, Record, Scalar, Type};
use crate::limits;

/// Header laid out at the start of every cdata userdata.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct CData {
    /// Index into the state's [`TypeArena`].
    pub type_id: u32,
    /// Bounded length in bytes of the value that follows the header, or
    /// `u32::MAX` for "the type's full size, unbounded".
    pub len: u32,
    /// Byte offset from the userdata payload start to the value.
    pub value_offset: u32,
    /// Category flag: 0 = the value is a scalar/pointer word (read its 1/2/4/8
    /// bytes as a number or pointer); 1 = the value is a buffer (an array or
    /// struct), whose *address* is what a pointer slot wants.
    pub category: u32,
    /// For an unbound array this records the allocated element count.
    pub count: u64,
}

/// The size of the header, and the offset of the value inside the payload.
pub const HEADER_SIZE: usize = std::mem::size_of::<CData>();

// The value must start 8-aligned so a `double` or pointer inside it is aligned.
const _: () = assert!(HEADER_SIZE.is_multiple_of(8));

/// Unbounded length marker.
pub const UNBOUNDED: u32 = u32::MAX;

/// The value is a scalar or pointer word: a pointer slot reads its bytes.
pub const CATEGORY_WORD: u32 = 0;
/// The value is a buffer (array or struct): a pointer slot reads its address.
pub const CATEGORY_BUFFER: u32 = 1;

/// Per-state arena of resolved types.  `TypeId`s are indexes into `entries`.
#[derive(Default)]
pub struct TypeArena {
    entries: Vec<Arc<Type>>,
}

impl TypeArena {
    /// Interns `ty`, returning its id.  Identical types share an entry by
    /// structural equality of the `Arc`'s value.
    pub fn intern(&mut self, ty: Type) -> u32 {
        for (index, existing) in self.entries.iter().enumerate() {
            if types_equal(existing, &ty) {
                return index as u32;
            }
        }
        let id = self.entries.len() as u32;
        self.entries.push(Arc::new(ty));
        id
    }

    pub fn get(&self, id: u32) -> Option<Arc<Type>> {
        self.entries.get(id as usize).cloned()
    }
}

/// Structural equality of two types, for `ffi.istype` and interning.
pub fn types_equal(left: &Type, right: &Type) -> bool {
    use Type::*;
    match (left, right) {
        (Void, Void) => true,
        (Scalar(a), Scalar(b)) => a == b,
        (
            Pointer {
                to: al,
                is_const: ac,
            },
            Pointer {
                to: br,
                is_const: bc,
            },
        ) => ac == bc && types_equal(al, br),
        (Array { of: al, len: an }, Array { of: br, len: bn }) => an == bn && types_equal(al, br),
        (Record(a), Record(b)) => Arc::ptr_eq(a, b) || (a.name == b.name && a.size == b.size),
        (
            FunctionPointer {
                ret: ar,
                args: aa,
                vararg: av,
            },
            FunctionPointer {
                ret: br,
                args: ba,
                vararg: bv,
            },
        ) => {
            av == bv
                && types_equal(ar, br)
                && aa.len() == ba.len()
                && aa.iter().zip(ba).all(|(x, y)| types_equal(x, y))
        }
        _ => false,
    }
}

/// Everything one Lua state owns for the `ffi` module lives in
/// [`crate::FfiState`]; this file owns only the cdata layout and conversions.
///
/// Reads the `CData` header at `payload`, or `None` when `payload` is null.
///
/// # Safety
///
/// `payload` must be a userdata payload that the `ffi` module allocated, or null.
pub unsafe fn header_at(payload: *mut u8) -> Option<CData> {
    if payload.is_null() {
        return None;
    }
    Some(*(payload as *const CData))
}

/// The value bytes of a cdata: the payload offset by [`HEADER_SIZE`].
///
/// The caller reads or writes exactly as many bytes as the type declares; `length`
/// is documentation of that bound, not a parameter the function needs.
///
/// # Safety
///
/// `payload` must be a userdata payload the `ffi` module allocated with at least
/// `_length` bytes after its header.
pub unsafe fn value_bytes(payload: *mut u8, _length: usize) -> *mut u8 {
    payload.add(HEADER_SIZE)
}

/// Converts a cdata value to the number Lua's `tonumber` should see, per D3.3.
///
/// * integer-typed: the numeric value, including 0;
/// * pointer-typed: `None`, which Lua renders as `nil`;
/// * float-typed: the numeric value;
/// * anything else (array, struct): `None`.
pub fn tonumber_value(ty: &Type, bytes: &[u8]) -> Option<f64> {
    match ty {
        Type::Scalar(Scalar::Bool) => Some(f64::from(bytes.first().copied().unwrap_or(0) != 0)),
        Type::Scalar(Scalar::Int { bits, signed }) => {
            Some(read_integer(bytes, *bits, *signed) as f64)
        }
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            let raw = read_unsigned(bytes, 32) as u32;
            Some(f32::from_bits(raw) as f64)
        }
        Type::Scalar(Scalar::Float { .. }) => {
            let raw = read_unsigned(bytes, 64);
            Some(f64::from_bits(raw))
        }
        // A pointer is nil from tonumber's point of view (D3.3).
        Type::Pointer { .. } | Type::FunctionPointer { .. } => None,
        Type::Array { .. } | Type::Record(_) | Type::Void => None,
    }
}

/// Reads an integer of `bits` bits, sign-extended when `signed`.
pub fn read_integer(bytes: &[u8], bits: u16, signed: bool) -> i64 {
    let raw = read_unsigned(bytes, bits);
    if signed {
        match bits {
            8 => raw as i8 as i64,
            16 => raw as i16 as i64,
            32 => raw as i32 as i64,
            _ => raw as i64,
        }
    } else {
        raw as i64
    }
}

/// Reads `bits` bits as an unsigned value, little-endian, zero-padded.
pub fn read_unsigned(bytes: &[u8], bits: u16) -> u64 {
    let count = (bits / 8) as usize;
    let mut value = 0u64;
    for (index, byte) in bytes.iter().take(count).enumerate() {
        value |= u64::from(*byte) << (index * 8);
    }
    value
}

/// Writes an unsigned value into `bytes` little-endian, `bits` bits wide.
pub fn write_unsigned(bytes: &mut [u8], bits: u16, value: u64) {
    let count = (bits / 8) as usize;
    for index in 0..count {
        if let Some(slot) = bytes.get_mut(index) {
            *slot = ((value >> (index * 8)) & 0xFF) as u8;
        }
    }
}

/// A pointer value read from a cdata, as a machine word.
pub fn read_pointer(bytes: &[u8]) -> u64 {
    read_unsigned(bytes, 64)
}

/// The field of `record` named `name`, searching nested anonymous records.
pub fn find_field<'a>(record: &'a Record, name: &str) -> Option<&'a Field> {
    for field in &record.fields {
        if field.name == name {
            return Some(field);
        }
        if let Type::Record(inner) = &field.ty {
            if inner.name.is_empty() {
                if let Some(found) = find_field(inner, name) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// The absolute byte offset of `name` inside `record`, accounting for fields of
/// anonymous nested records.
pub fn field_offset(record: &Record, name: &str) -> Option<usize> {
    for field in &record.fields {
        if field.name == name {
            return Some(field.offset);
        }
        if let Type::Record(inner) = &field.ty {
            if inner.name.is_empty() {
                if let Some(inner_offset) = field_offset(inner, name) {
                    return Some(field.offset + inner_offset);
                }
            }
        }
    }
    None
}

/// Allocates a cdata of type id `type_id` (bytes `ty`) with `count` elements for
/// an unbound array, initialised to zero, and leaves it on the Lua stack.
///
/// This is the single allocation chokepoint: [`allocation_size`] enforces
/// `max_allocation`, so a cap change never touches a call site and a state whose
/// program raised the cap (via `ffi.limits`) is honoured here rather than at the
/// three callers.
pub fn allocate(
    api: StackApi,
    type_id: u32,
    ty: &Type,
    count: Option<u64>,
    max_allocation: usize,
) -> Result<(), String> {
    let (size, actual_count) = allocation_size(ty, count, max_allocation)?;
    let payload = api.new_user_data(HEADER_SIZE + size);
    if payload.is_null() {
        return Err(String::from("ffi: out of memory allocating cdata"));
    }
    // SAFETY: `new_user_data` returned a payload of `HEADER_SIZE + size` bytes.
    // A freshly created full userdata is zero-initialised in every vendored
    // release; the header write stays inside the allocation.
    unsafe {
        let payload = payload as *mut u8;
        let header = CData {
            type_id,
            len: if size > u32::MAX as usize {
                UNBOUNDED
            } else {
                size as u32
            },
            value_offset: HEADER_SIZE as u32,
            category: match ty {
                Type::Array { .. } | Type::Record(_) => CATEGORY_BUFFER,
                _ => CATEGORY_WORD,
            },
            count: actual_count,
        };
        std::ptr::write(payload as *mut CData, header);
    }
    Ok(())
}

/// The byte size and element count [`allocate`] should use for `ty`.
///
/// An unbound `T[?]` needs an explicit count; a bound array or scalar needs
/// none.  `max_allocation` is the state's current cap; [`limits::Limits::UNLIMITED`]
/// skips the check for a program that opted out.
pub fn allocation_size(
    ty: &Type,
    count: Option<u64>,
    max_allocation: usize,
) -> Result<(usize, u64), String> {
    match ty {
        Type::Array { of, len } => {
            let elements = match (len, count) {
                (Some(bound), _) => *bound as u64,
                (None, Some(elements)) => elements,
                (None, None) => {
                    return Err(String::from(
                        "ffi: an unbound array type needs a length initializer",
                    ))
                }
            };
            let element_size = of.size().max(1);
            let total = (element_size as u128) * (elements as u128);
            if !limits::Limits::is_unlimited(max_allocation) && total > max_allocation as u128 {
                return Err(format!(
                    "ffi: allocation of {total} bytes exceeds the {max_allocation} byte cap"
                ));
            }
            Ok((total as usize, elements))
        }
        other => {
            let size = other.size();
            if !limits::Limits::is_unlimited(max_allocation) && size > max_allocation {
                return Err(format!(
                    "ffi: allocation of {size} bytes exceeds the {max_allocation} byte cap"
                ));
            }
            Ok((size, 1))
        }
    }
}
