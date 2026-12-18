//! Every Lua-visible `ffi` operation, driven from [`crate::invoke`].
//!
//! Each function reports results by leaving them on the stack and returning the
//! count, or returns `Err` with a message.  No function here calls a Lua error
//! function: raising is the shim's job, after the Rust frame has returned.
//!
//! # The `tonumber` problem, and the representation that solves it
//!
//! Upstream Lua 5.1–5.5 has **no** `__tonumber` metamethod and never routes a
//! `userdata == number` comparison through `__eq`.  A full-userdata cdata therefore
//! cannot reproduce LuaJIT's `tonumber(cdata)` or `cdata == nil`.  The 1,038
//! `tonumber(ptr) == 0` sites in `wx/` depend on that behaviour, so the
//! representation is chosen to reproduce it *without* a metamethod:
//!
//! | `ffi` expression | result | why the idiom works |
//! |---|---|---|
//! | `ffi.cast('intptr_t', 0)` | Lua number `0` | `tonumber(0) == 0` |
//! | a scalar cdata (`int`, handle typedefs) | Lua number | `tonumber` is identity |
//! | `ffi.cast('void*', 0)` / any null pointer | `nil` | `ptr == nil` is true |
//! | a non-null pointer / array / struct | userdata | `tonumber(userdata)` is `nil` |
//!
//! Every row matches the measured LuaJIT behaviour in
//! `.private/luaport/feasibility.md` D3.3.  The substitution for the two rows that
//! LuaJIT answers with a native value is documented there and in the crate docs.

use std::os::raw::c_int;

use lua_host::StackApi;

use crate::callback::{family_arity, CallbackHandle};
use crate::cdata::{
    allocate, field_offset, find_field, header_at, read_integer, read_pointer, read_unsigned,
    tonumber_value, value_bytes, write_unsigned,
};
use crate::ctype::{Scalar, Type};
use crate::{build_module, with_state, Op};

/// Metatable field marking a cdata userdata.
pub(crate) const CDATA_METATABLE: &str = "__kwx_ffi_cdata";
/// Metatable field recording a cast closure's trampoline handle.  The handle is
/// stored in the cdata header's `count` word, so this field name is reserved for
/// a future per-value table and currently unused.
#[allow(dead_code)]
pub(crate) const CALLBACK_ID: &str = "__kwx_ffi_callback";
/// Table field marking an `ffi.C` table.
pub(crate) const KIND_C_FIELD: &str = "__kwx_ffi_c";
/// Table field naming a loaded library's table.
pub(crate) const LIBRARY_FIELD: &str = "__kwx_ffi_library";
/// Table field a ctype value stores its interned id under.
pub(crate) const CTYPE_ID_FIELD: &str = "__kwx_ffi_ctype_id";
/// Table field a ctype value stores its display spelling under.
pub(crate) const CTYPE_NAME_FIELD: &str = "__kwx_ffi_name";
/// Table field marking a callable that wraps a resolved C symbol.
pub(crate) const CFUNC_FIELD: &str = "__kwx_ffi_cfunc";

/// The `lua_type` values this module tests.  Named here because a bare `5` is
/// easy to mistake for userdata when it is the table tag.
pub(crate) mod lua_type {
    pub const NIL: i32 = 0;
    pub const BOOLEAN: i32 = 1;
    pub const NUMBER: i32 = 3;
    pub const STRING: i32 = 4;
    pub const USERDATA: i32 = 7;
}

/// Dispatches one entry.  See [`crate::invoke`].
pub(crate) fn dispatch(api: StackApi, op: Op) -> Result<c_int, String> {
    match op {
        Op::PreloadFfi => {
            build_module(api);
            Ok(1)
        }
        Op::New => new_(api),
        Op::Cast => cast(api),
        Op::Typeof => typeof_(api),
        Op::String => string(api),
        Op::Sizeof => sizeof(api),
        Op::Fill => fill(api),
        Op::Cdef => cdef(api),
        Op::Load => load(api),
        Op::Abi => abi(api),
        Op::Index => index(api),
        Op::NewIndex => newindex(api),
        Op::ToString => to_string(api),
        Op::Call => call(api),
        Op::Release => release(api),
        Op::IsType => is_type(api),
        Op::Gc => gc(api),
        Op::Offsetof => offsetof(api),
        Op::Metatype => Err(String::from(
            "ffi: metatype is not supported by this runtime",
        )),
        Op::Limits => limits_op(api),
        // `__eq`, `__tonumber` and the callable cotype are not dispatched:
        // `__eq` and `__tonumber` are not installed on the cdata metatable (the
        // representation avoids them), so these ops are never pushed as closures.
        // If one somehow arrives, return a catchable error rather than panic.
        Op::Eq | Op::Tonumber => Err(String::from(
            "ffi: internal: a removed metamethod path was dispatched",
        )),
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn type_argument(api: StackApi, index: c_int) -> Result<String, String> {
    let Some(bytes) = api.to_bytes(index) else {
        return Err(String::from("ffi: expected a string"));
    };
    String::from_utf8(bytes).map_err(|_| String::from("ffi: string is not valid UTF-8"))
}

/// The `Type` a `ffi.*` first argument names: a type string, or a ctype value.
///
/// A number is rejected rather than converted: `lua_tolstring` would turn `42`
/// into `"42"` and the failure would then be reported as "unknown C type '42'"
/// instead of naming the actual mistake.
fn ctype_argument(
    state: &mut crate::FfiState,
    api: StackApi,
    index: c_int,
) -> Result<Type, String> {
    if api.is_table(index) {
        api.raw_get_field(index, CTYPE_ID_FIELD);
        let id = api.to_integer(-1);
        api.set_top(-2);
        if let Some(id) = id {
            if let Some(ty) = state.types.get(id as u32) {
                return Ok((*ty).clone());
            }
        }
        return Err(String::from("ffi: expected a ctype or a C type string"));
    }
    if api.type_of(index) != lua_type::STRING {
        return Err(String::from("ffi: expected a ctype or a C type string"));
    }
    let text = type_argument(api, index)?;
    state.cdefs.type_of(&text)
}

/// Pushes a ctype value: a table tagged with the interned type id.
fn push_ctype(api: StackApi, id: u32, ty: &Type) {
    api.create_table(0, 2);
    api.push_integer(i64::from(id));
    api.set_field(-2, CTYPE_ID_FIELD);
    api.push_str(&ty.display());
    api.set_field(-2, CTYPE_NAME_FIELD);
}

// ---------------------------------------------------------------------------
// ffi.new
// ---------------------------------------------------------------------------

/// `ffi.new(ct, ...)`.
///
/// A scalar type yields a **Lua number**, per the representation note.  Every
/// other type yields a full userdata carrying the cdata header.
pub(crate) fn new_(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let ty = ctype_argument(state, api, 1)?;

        // A scalar `ffi.new('int')` — rare, but `ffi.new('long[1]')` is the norm.
        // Only a non-array scalar takes the number path.
        if matches!(ty, Type::Scalar(_)) {
            let number = api.to_number(2).unwrap_or(0.0);
            push_scalar_number(api, &ty, number);
            return Ok(1);
        }

        let count = initializer_count(api, &ty);
        let type_id = state.types.intern(ty.clone());
        // Capture the argument count before `allocate` pushes the userdata, so the
        // initializer walk knows which stack slots are arguments.
        let arg_top = api.get_top();
        allocate(api, type_id, &ty, count, state.limits.max_allocation)?;
        attach_cdata_metatable(api);
        apply_initializer(state, api, &ty, count, arg_top)?;
        Ok(1)
    })
}

/// The element count an unbound `T[?]` initializer supplies: the first variadic
/// number argument (`ffi.new("char[?]", n)`).
fn initializer_count(api: StackApi, ty: &Type) -> Option<u64> {
    if matches!(ty, Type::Array { len: None, .. }) {
        return api.to_integer(2).map(|value| value as u64);
    }
    None
}

/// Pushes a scalar as a Lua value: an integer slot for integer types, a number
/// slot for floats.
pub(crate) fn push_scalar_number(api: StackApi, ty: &Type, number: f64) {
    if ty.is_integer() {
        api.push_integer(number as i64);
    } else {
        api.push_number(number);
    }
}

// ---------------------------------------------------------------------------
// Initializer application
// ---------------------------------------------------------------------------

/// Writes `ffi.new`'s initializer arguments into the cdata at the top of stack.
///
/// `arg_top` is how many Lua arguments the call supplied, captured before the
/// cdata was pushed; the initializer slots are `base ..= arg_top`.
fn apply_initializer(
    _state: &mut crate::FfiState,
    api: StackApi,
    ty: &Type,
    count: Option<u64>,
    arg_top: c_int,
) -> Result<(), String> {
    let payload = match api.to_user_data(-1) {
        pointer if !pointer.is_null() => pointer as *mut u8,
        _ => return Ok(()),
    };
    let header = match unsafe { header_at(payload) } {
        Some(header) => header,
        None => return Ok(()),
    };
    let elements = count.unwrap_or(header.count);

    // The first initializer is argument 2 (argument 1 is the type); for an
    // unbound array the count already consumed argument 2.
    let base = if count.is_some() { 3 } else { 2 };
    if arg_top < base {
        return Ok(());
    }

    // SAFETY: `payload` is the fresh cdata; its value begins at `HEADER_SIZE`.
    unsafe {
        let value = value_bytes(payload, 0);
        match ty {
            Type::Array { of, .. } => {
                write_array_initializer(api, value, of, elements, base, arg_top)
            }
            Type::Record(record) => write_record_initializer(api, value, record, base),
            _ => write_scalar_initializer(api, value, ty, base),
        }
    }
    Ok(())
}

/// One initializer per element, or one Lua table whose entries are the elements.
///
/// # Safety
///
/// `value` must point at `elements * of.size()` writable bytes.
unsafe fn write_array_initializer(
    api: StackApi,
    value: *mut u8,
    of: &Type,
    elements: u64,
    base: c_int,
    arg_top: c_int,
) {
    // A single table initializer: `ffi.new("int[2]", {-1, 100})`.
    if arg_top == base && api.is_table(base) {
        for element in 0..elements as usize {
            api.raw_get_i(base, element as i64 + 1);
            write_scalar_from_top(api, value.add(element * of.size()), of);
            // Pop the element pushed by `raw_get_i`.
            api.set_top(-2);
        }
        return;
    }
    // Otherwise one argument per element, up to what the call supplied.
    for element in 0..elements as usize {
        let index = base + element as c_int;
        if index > arg_top || api.type_of(index) <= 0 {
            break;
        }
        write_scalar_from_index(api, value.add(element * of.size()), of, index);
    }
}

/// Struct initializer: positional values fill fields in order.
///
/// # Safety
///
/// `value` must point at the record's writable storage.
unsafe fn write_record_initializer(
    api: StackApi,
    value: *mut u8,
    record: &crate::ctype::Record,
    base: c_int,
) {
    for (position, field) in record.fields.iter().enumerate() {
        let index = base + position as c_int;
        if api.type_of(index) <= 0 {
            break;
        }
        write_scalar_from_index(api, value.add(field.offset), &field.ty, index);
    }
}

/// # Safety
///
/// `slot` must point at `ty`'s writable storage.
unsafe fn write_scalar_initializer(api: StackApi, slot: *mut u8, ty: &Type, index: c_int) {
    if api.type_of(index) > 0 {
        write_scalar_from_index(api, slot, ty, index);
    }
}

/// Writes the value at `index` into `slot` as `ty`.
///
/// # Safety
///
/// `slot` must point at `ty`'s writable storage inside a live cdata.
unsafe fn write_scalar_from_index(api: StackApi, slot: *mut u8, ty: &Type, index: c_int) {
    match ty {
        Type::Scalar(Scalar::Bool) => *slot = u8::from(api.to_boolean(index)),
        Type::Scalar(Scalar::Int { bits, .. }) => {
            let value = api.to_integer(index).unwrap_or(0) as u64;
            write_unsigned(
                std::slice::from_raw_parts_mut(slot, (*bits / 8) as usize),
                *bits,
                value,
            );
        }
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            let value = api.to_number(index).unwrap_or(0.0) as f32;
            std::ptr::copy_nonoverlapping(value.to_bits().to_le_bytes().as_ptr(), slot, 4);
        }
        Type::Scalar(Scalar::Float { .. }) => {
            let value = api.to_number(index).unwrap_or(0.0);
            std::ptr::copy_nonoverlapping(value.to_bits().to_le_bytes().as_ptr(), slot, 8);
        }
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            let word = pointer_word(api, index);
            write_unsigned(std::slice::from_raw_parts_mut(slot, 8), 64, word);
        }
        Type::Array { .. } | Type::Record(_) | Type::Void => {}
    }
}

/// Same, reading the value from the stack top.
///
/// # Safety
///
/// `slot` must point at `ty`'s writable storage.
unsafe fn write_scalar_from_top(api: StackApi, slot: *mut u8, ty: &Type) {
    write_scalar_from_index(api, slot, ty, -1);
}

/// The machine word a Lua value represents in a pointer slot.
///
/// A pointer-typed cdata contributes **the pointer it holds**, not the address of
/// its own storage: `ffi.cast('void*', p)` and passing `p` to a C function must
/// see `p`'s value.  An array cdata contributes its first element's address (its
/// data), which is how `ffi.cast('const char*', buffer)` reads it.
fn pointer_word(api: StackApi, index: c_int) -> u64 {
    match api.type_of(index) {
        lua_type::NIL => 0,
        lua_type::USERDATA => {
            let payload = api.to_user_data(index) as *mut u8;
            if payload.is_null() {
                return 0;
            }
            // SAFETY: a cdata this module allocated carries a header.
            unsafe {
                let Some(header) = header_at(payload) else {
                    // A foreign userdata: its own address is the best answer.
                    return payload as usize as u64;
                };
                let body = value_bytes(payload, 0);
                match header.category {
                    // An array or struct: the address of its data.
                    crate::cdata::CATEGORY_BUFFER => body as usize as u64,
                    // A scalar or pointer: the word stored in its bytes.
                    _ => read_unsigned(
                        std::slice::from_raw_parts(body, (header.len as usize).clamp(1, 8)),
                        (header.len as u16 * 8).min(64),
                    ),
                }
            }
        }
        lua_type::STRING => string_pointer(api, index),
        lua_type::BOOLEAN => u64::from(api.to_boolean(index)),
        _ => api.to_integer(index).unwrap_or(0) as u64,
    }
}

/// The address of a Lua string's bytes (LuaJIT's `ffi.cast('const char*', s)`).
fn string_pointer(api: StackApi, index: c_int) -> u64 {
    api.string_pointer(index)
        .map(|pointer| pointer as usize as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// ffi.cast
// ---------------------------------------------------------------------------

/// `ffi.cast(ct, v)`.
///
/// * `ct` function pointer + a Lua closure: acquire a trampoline slot and return
///   a userdata carrying its address (see `callback.rs`);
/// * `ct` a null pointer: return `nil` (the `ptr == nil` idiom);
/// * `ct` a non-null pointer or an array: a userdata;
/// * `ct` a scalar/integer type: a Lua number.
pub(crate) fn cast(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let ty = ctype_argument(state, api, 1)?;

        // A closure cast to a function pointer.
        if matches!(ty, Type::FunctionPointer { .. }) && api.is_function(2) {
            let handle = state
                .callbacks
                .acquire(api, &ty, state.limits.max_callbacks)?;
            let address = api.callback_addr(handle.family, handle.slot);
            let type_id = state.types.intern(ty.clone());
            allocate(api, type_id, &ty, None, state.limits.max_allocation)?;
            if let Some(payload) = non_null(api.to_user_data(-1)) {
                // SAFETY: the fresh pointer-typed cdata has 8 bytes of storage.
                unsafe {
                    let value = value_bytes(payload as *mut u8, 0);
                    write_unsigned(
                        std::slice::from_raw_parts_mut(value, 8),
                        64,
                        address as usize as u64,
                    );
                }
                record_callback_handle(api, -1, handle);
            }
            attach_cdata_metatable(api);
            return Ok(1);
        }

        // The word to reinterpret, from a cdata or a plain value.
        //
        // A cdata source contributes:
        // * its held pointer, when casting pointer-to-pointer or to an integer;
        // * its data address, when it is an array or struct being viewed through
        //   a pointer type (`ffi.cast('int32_t*', buf)`).
        let word = if api.type_of(2) == lua_type::USERDATA {
            if ty.is_pointer() || ty.is_integer() {
                // A pointer cast from a buffer wants the buffer's address; from
                // another pointer it wants that pointer's value.  `pointer_word`
                // already distinguishes the two by the header category.
                pointer_word(api, 2)
            } else {
                cdata_word(state, api, 2)?
            }
        } else {
            match api.type_of(2) {
                0 => 0,
                4 => string_pointer(api, 2),
                1 => u64::from(api.to_boolean(2)),
                _ => api.to_integer(2).unwrap_or(0) as u64,
            }
        };

        // A null pointer becomes nil, which is what `ptr == nil` tests.
        if ty.is_pointer() && word == 0 {
            api.push_nil();
            return Ok(1);
        }

        // A scalar/integer cast becomes a Lua number (D3.3: tonumber(value) must
        // see the value, including 0).
        if let Type::Scalar(_) = ty {
            push_cast_scalar(api, &ty, word);
            return Ok(1);
        }

        // Everything else is a userdata holding the word as a pointer.
        let type_id = state.types.intern(ty.clone());
        allocate(api, type_id, &ty, None, state.limits.max_allocation)?;
        // SAFETY: the fresh cdata has room for a pointer.
        unsafe {
            if let Some(payload) = non_null(api.to_user_data(-1)) {
                let value = value_bytes(payload as *mut u8, 0);
                write_unsigned(std::slice::from_raw_parts_mut(value, 8), 64, word);
            }
        }
        attach_cdata_metatable(api);
        Ok(1)
    })
}

/// Pushes a cast scalar as a Lua number, reinterpreting the word per `ty`.
fn push_cast_scalar(api: StackApi, ty: &Type, word: u64) {
    match ty {
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            api.push_number(f64::from(f32::from_bits(word as u32)))
        }
        Type::Scalar(Scalar::Float { .. }) => api.push_number(f64::from_bits(word)),
        Type::Scalar(Scalar::Bool) => api.push_boolean(word != 0),
        Type::Scalar(Scalar::Int { bits, signed }) => {
            let bytes = word.to_le_bytes();
            api.push_integer(read_integer(&bytes, *bits, *signed));
        }
        _ => api.push_integer(word as i64),
    }
}

/// A cdata's word: its scalar value, or the pointer it holds.
fn cdata_word(state: &mut crate::FfiState, api: StackApi, index: c_int) -> Result<u64, String> {
    let payload = non_null(api.to_user_data(index))
        .ok_or_else(|| String::from("ffi: expected a cdata value"))?;
    let payload = payload as *mut u8;
    let header = unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
    let ty = state
        .types
        .get(header.type_id)
        .ok_or_else(|| String::from("ffi: cdata type was dropped"))?;
    let length = (header.len as usize).clamp(1, 8);
    // SAFETY: `length` bytes are the value's storage.
    let bytes = unsafe { std::slice::from_raw_parts(value_bytes(payload, 0), length) };
    Ok(match &*ty {
        Type::Scalar(Scalar::Float { .. }) => read_unsigned(bytes, (length as u16) * 8),
        Type::Scalar(Scalar::Int { bits, signed }) => read_integer(bytes, *bits, *signed) as u64,
        Type::Pointer { .. } | Type::FunctionPointer { .. } => read_pointer(bytes),
        _ => 0,
    })
}

// ---------------------------------------------------------------------------
// ffi.typeof / ffi.sizeof / ffi.offsetof
// ---------------------------------------------------------------------------

/// `ffi.typeof(ct)`: a ctype value re-usable as `ffi.cast`'s first argument.
pub(crate) fn typeof_(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        // `ffi.typeof(cdata)` also works in LuaJIT; accept both.
        let ty = if api.type_of(1) == lua_type::USERDATA {
            let payload = api.to_user_data(1) as *mut u8;
            // SAFETY: a cdata this module allocated carries a header.
            let header =
                unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
            state
                .types
                .get(header.type_id)
                .map(|ty| (*ty).clone())
                .ok_or_else(|| String::from("ffi: cdata type was dropped"))?
        } else {
            ctype_argument(state, api, 1)?
        };
        let id = state.types.intern(ty.clone());
        push_ctype(api, id, &ty);
        Ok(1)
    })
}

/// `ffi.sizeof(ct)`.
pub(crate) fn sizeof(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let ty = ctype_argument(state, api, 1)?;
        api.push_integer(ty.size() as i64);
        Ok(1)
    })
}

/// `ffi.offsetof(ct, field)`.
pub(crate) fn offsetof(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let ty = ctype_argument(state, api, 1)?;
        let Type::Record(record) = ty else {
            return Err(String::from("ffi: ffi.offsetof expects a struct type"));
        };
        let name = type_argument(api, 2)?;
        let offset = field_offset(&record, &name)
            .ok_or_else(|| format!("ffi: struct '{}' has no field '{name}'", record.name))?;
        api.push_integer(offset as i64);
        Ok(1)
    })
}

// ---------------------------------------------------------------------------
// ffi.string / ffi.fill / ffi.cdef / ffi.abi / ffi.istype / ffi.gc
// ---------------------------------------------------------------------------

/// `ffi.string(p[, n])`.
///
/// A cdata knows how many bytes it owns, so a read that would run past that is
/// rejected instead of walking into whatever follows the allocation.  A raw
/// pointer read is the caller's contract, exactly as in LuaJIT: an explicit `n`
/// is honoured, and an unbounded read stops at the first NUL or the byte cap,
/// whichever comes first.
pub(crate) fn string(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let (address, extent) = data_address_and_extent(state, api, 1)?;
        if address == 0 {
            return Err(String::from("ffi: ffi.string on a NULL pointer"));
        }
        let requested = api.to_integer(2).map(|value| value as usize);
        if let (Some(requested), Some(extent)) = (requested, extent) {
            if requested > extent {
                return Err(format!(
                    "ffi: ffi.string of {requested} bytes exceeds the {extent} bytes this cdata \
                     declares"
                ));
            }
        }
        let scan_cap = if crate::limits::Limits::is_unlimited(state.limits.max_allocation) {
            crate::limits::Limits::MAX_ALLOCATION
        } else {
            state.limits.max_allocation
        };
        // SAFETY: the caller supplies a readable address.  An address with a known
        // extent is readable for exactly that many bytes and no further; a raw
        // pointer is the caller's contract, exactly as in LuaJIT.
        let bytes = unsafe {
            match requested {
                Some(length) => std::slice::from_raw_parts(address as *const u8, length).to_vec(),
                // An unbounded read stops at the first NUL, never past the bytes
                // this cdata owns (when that is known) and never past the cap.
                None => {
                    let limit = extent.unwrap_or(scan_cap).min(scan_cap);
                    read_to_nul(address as *const u8, limit)
                }
            }
        };
        api.push_lstring(&bytes);
        Ok(1)
    })
}

/// Scans at most `limit` bytes for a NUL and returns what precedes it.
///
/// # Safety
///
/// `pointer` must name at least `limit` readable bytes.
unsafe fn read_to_nul(pointer: *const u8, limit: usize) -> Vec<u8> {
    let mut length = 0usize;
    while length < limit && *pointer.add(length) != 0 {
        length += 1;
    }
    std::slice::from_raw_parts(pointer, length).to_vec()
}

/// `ffi.fill(p, n[, c])`.
///
/// A cdata knows how many bytes it owns, so a fill that would run past that is
/// rejected instead of overwriting whatever follows the allocation.  A raw
/// pointer is the caller's contract, exactly as in LuaJIT.
pub(crate) fn fill(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let (address, extent) = data_address_and_extent(state, api, 1)?;
        let length = api
            .to_integer(2)
            .ok_or_else(|| String::from("ffi: ffi.fill expects a byte count"))?;
        if length < 0 {
            return Err(String::from("ffi: ffi.fill byte count is negative"));
        }
        let length = length as usize;
        if let Some(extent) = extent {
            if length > extent {
                return Err(format!(
                    "ffi: ffi.fill of {length} bytes exceeds the {extent} bytes this cdata \
                     declares"
                ));
            }
        }
        if !crate::limits::Limits::is_unlimited(state.limits.max_allocation)
            && length > state.limits.max_allocation
        {
            return Err(format!(
                "ffi: ffi.fill of {length} bytes exceeds the {} byte cap",
                state.limits.max_allocation
            ));
        }
        let byte = api.to_integer(3).unwrap_or(0) as u8;
        if address != 0 && length > 0 {
            // SAFETY: the caller supplies an address and length; this is the same
            // contract LuaJIT's ffi.fill has.
            unsafe { std::ptr::write_bytes(address as *mut u8, byte, length) };
        }
        Ok(0)
    })
}

/// `ffi.cdef[[ declarations ]]`: record, never raise.
pub(crate) fn cdef(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let text = type_argument(api, 1)?;
        state.cdefs.record(&text);
        Ok(0)
    })
}

/// `ffi.abi(flag)`.
pub(crate) fn abi(api: StackApi) -> Result<c_int, String> {
    let flag = type_argument(api, 1).unwrap_or_default();
    let value = matches!(flag.as_str(), "le" | "64bit" | "win");
    api.push_boolean(value);
    Ok(1)
}

/// `ffi.limits([{field = value, ...}])`: report or deliberately raise this
/// state's resource caps.
///
/// No argument (or `nil`) reports the caps as a table, with an uncapped field
/// shown as the string `"unlimited"`.  A table argument applies every entry and
/// also returns the resulting caps, so a program can read back what it set.
///
/// This entry does not exist in LuaJIT, so no existing program reaches it by
/// accident: the default stays capped for everyone who never calls it.
///
/// Every entry is validated before any is applied, so a misspelt field or a
/// non-positive number leaves the caps exactly as they were.
pub(crate) fn limits_op(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        // No argument at all is `LUA_TNONE` (-1), not nil (0); both mean
        // "report the caps".
        if api.type_of(1) > lua_type::NIL && !api.is_table(1) {
            return Err(String::from(
                "ffi: ffi.limits expects a table of limits, or no argument to report them",
            ));
        }

        if api.is_table(1) {
            let requested = collect_limit_entries(api)?;
            // Both the field name and the value were validated while reading the
            // table, so this loop cannot fail: the caps are either all applied or
            // untouched, never half-applied.
            for (field, setting) in requested {
                state.limits.set(&field, setting)?;
            }
        }

        push_limits_table(api, &state.limits);
        Ok(1)
    })
}

/// Reads `{ field = value, ... }` at stack index 1, validating every entry.
///
/// The table is walked with `next`, which also rejects a non-string key: a limit
/// table keyed by anything but a name is a mistake, not something to ignore.
/// An unknown field is rejected here rather than at apply time, which is what
/// keeps a typo from applying half of the table.
fn collect_limit_entries(api: StackApi) -> Result<Vec<(String, crate::limits::Setting)>, String> {
    let mut requested = Vec::new();
    api.push_nil();
    while api.next(1) {
        // Stack: [table, key, value].  Check the key's type *before* converting
        // it: `to_bytes` would turn a numeric key into a string in place, and the
        // check would then wrongly pass.
        if api.type_of(-2) != lua_type::STRING {
            return Err(String::from("ffi: a limit name must be a string"));
        }
        let field = api
            .to_bytes(-2)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .ok_or_else(|| String::from("ffi: a limit name must be a string"))?;
        if !crate::limits::Limits::FIELDS.contains(&field.as_str()) {
            return Err(format!(
                "ffi: unknown limit '{field}'; expected one of {}",
                crate::limits::Limits::FIELDS.join(", ")
            ));
        }
        // A string value means `"unlimited"`; anything else must convert to an
        // integer.  Read the two separately: `to_bytes` would also turn a number
        // into its spelling, which would then fail the string comparison.
        let (integer, text) = if api.type_of(-1) == lua_type::STRING {
            (
                None,
                api.to_bytes(-1)
                    .and_then(|bytes| String::from_utf8(bytes).ok()),
            )
        } else {
            (api.to_integer(-1), None)
        };
        requested.push((
            field,
            crate::limits::Limits::parse_setting(integer, text.as_deref())?,
        ));
        // Keep the key, drop the value, for the next `next`.
        api.set_top(-2);
    }
    Ok(requested)
}

/// Pushes the current caps as a table, leaving it at the stack top.
fn push_limits_table(api: StackApi, limits: &crate::limits::Limits) {
    api.create_table(0, crate::limits::Limits::FIELDS.len() as c_int);
    for field in crate::limits::Limits::FIELDS {
        match limits.get(field) {
            Some(value) if crate::limits::Limits::is_unlimited(value) => api.push_str("unlimited"),
            Some(value) => api.push_integer(value as i64),
            None => api.push_nil(),
        }
        api.set_field(-2, field);
    }
}

/// `ffi.istype(ct, v)`.
pub(crate) fn is_type(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let ty = ctype_argument(state, api, 1)?;
        // A scalar cdata is a Lua number, so match the numeric type of the value.
        if api.type_of(2) == lua_type::NUMBER && ty.is_integer() {
            api.push_boolean(true);
            return Ok(1);
        }
        if api.type_of(2) != lua_type::USERDATA {
            api.push_boolean(false);
            return Ok(1);
        }
        let payload = api.to_user_data(2) as *mut u8;
        let actual = if payload.is_null() {
            None
        } else {
            // SAFETY: a cdata this module allocated carries a header.
            unsafe { header_at(payload) }.and_then(|header| state.types.get(header.type_id))
        };
        let matches = actual
            .map(|actual| crate::cdata::types_equal(&actual, &ty))
            .unwrap_or(false);
        api.push_boolean(matches);
        Ok(1)
    })
}

/// `ffi.gc(cdata, finalizer)`: accepted and ignored (a cdata is plain memory).
pub(crate) fn gc(api: StackApi) -> Result<c_int, String> {
    api.push_value(1);
    Ok(1)
}

// ---------------------------------------------------------------------------
// The cdata metatable
// ---------------------------------------------------------------------------

/// Installs the shared cdata metatable on the userdata at the top of the stack.
///
/// Precondition and postcondition: the userdata is the top stack value.  The
/// metatable is built once and cached at `ffi[CDataMetatable]`.
fn attach_cdata_metatable(api: StackApi) {
    // Find or build the metatable, leaving it above the userdata.
    api.get_global("ffi");
    if api.is_table(-1) {
        api.get_field(-1, CDATA_METATABLE);
        if api.is_table(-1) {
            // Stack: [userdata, ffi, metatable] -> drop ffi, keeping mt.
            api.remove(-2);
            apply_metatable_to_top(api);
            return;
        }
        // No cached metatable yet; drop the nil and the ffi reference.
        api.set_top(-3);
    } else {
        // No `ffi` table (a cdata built before `require` returned): drop it.
        api.set_top(-2);
    }

    // Build the metatable: __index, __newindex, __tostring, __call.
    api.create_table(0, 6);
    for (op, name) in [
        (Op::Index, "__index"),
        (Op::NewIndex, "__newindex"),
        (Op::ToString, "__tostring"),
        (Op::Call, "__call"),
    ] {
        api.ffi_push_function(op as c_int);
        api.set_field(-2, name);
    }
    api.push_boolean(true);
    api.set_field(-2, CDATA_METATABLE);

    // Cache it at `ffi[CDataMetatable]` when the module table exists.
    api.get_global("ffi");
    if api.is_table(-1) {
        api.push_value(-2);
        api.set_field(-2, CDATA_METATABLE);
    }
    api.set_top(-2);

    // Stack: [userdata, metatable] -> attach and drop the metatable.
    apply_metatable_to_top(api);
}

/// Applies the metatable above the userdata to it, then drops the metatable.
///
/// Expects `[.., userdata, metatable]` and leaves `[.., userdata]`.
/// `lua_setmetatable(-2)` pops the metatable from the top and installs it on the
/// object at -2, which is exactly the userdata.
fn apply_metatable_to_top(api: StackApi) {
    api.set_metatable(-2);
}

// ---------------------------------------------------------------------------
// cdata indexing
// ---------------------------------------------------------------------------

/// `cdata[index]`, `cdata.field`, `ffi.C.name`, or a library table's symbol.
pub(crate) fn index(api: StackApi) -> Result<c_int, String> {
    if api.is_table(1) {
        return index_table(api);
    }
    with_state(api, index_cdata)
}

/// `__index` for a table: `ffi.C`, a loaded-library table, or a ctype value.
fn index_table(api: StackApi) -> Result<c_int, String> {
    // `ffi.C`?  It carries KIND_C_FIELD.
    api.raw_get_field(1, KIND_C_FIELD);
    let is_c = api.to_boolean(-1);
    api.set_top(-2);
    if is_c {
        return resolve_c_symbol(api);
    }

    // A library table?  It carries LIBRARY_FIELD with the library name.
    api.raw_get_field(1, LIBRARY_FIELD);
    let library_name = api
        .to_bytes(-1)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    api.set_top(-2);
    if let Some(library_name) = library_name {
        let symbol = type_argument(api, 2)?;
        return with_state(api, |state, api| {
            resolve_library_symbol(state, api, &library_name, &symbol)
        });
    }

    // A ctype value's fields are looked up directly.
    let name = type_argument(api, 2)?;
    api.get_field(1, &name);
    Ok(1)
}

/// `ffi.C.name`: return a callable that resolves and calls the symbol.
///
/// The value returned by `__index` is a table carrying the symbol name and a
/// `__call` metatable entry (the `Op::Call` dispatcher).  When Lua later calls
/// `C.foo(a, b)`, the dispatcher receives the table as its first argument and
/// reads the name from it.
fn resolve_c_symbol(api: StackApi) -> Result<c_int, String> {
    let name = type_argument(api, 2)?;
    if crate::ffi::executable_symbol(&name).is_none() {
        return Err(format!("ffi: symbol '{name}' was not found"));
    }
    push_symbol_callable(api, &name);
    Ok(1)
}

/// Pushes a callable table for the C symbol `name`.
///
/// The `__call` entry lives in the table's metatable, not the table itself:
/// `t(args)` consults `getmetatable(t).__call`, never `t.__call`.
fn push_symbol_callable(api: StackApi, name: &str) {
    api.create_table(0, 2);
    api.push_str(name);
    api.set_field(-2, CFUNC_FIELD);
    api.create_table(0, 1);
    api.ffi_push_function(Op::Call as c_int);
    api.set_field(-2, "__call");
    api.set_metatable(-2);
}

/// A loaded library's symbol: resolve through the library and push a callable.
fn resolve_library_symbol(
    state: &mut crate::FfiState,
    api: StackApi,
    library_name: &str,
    symbol: &str,
) -> Result<c_int, String> {
    let library = state
        .libraries
        .iter()
        .find(|library| library.name == library_name)
        .ok_or_else(|| format!("ffi: library '{library_name}' is not loaded"))?;
    if library.resolve(symbol).is_none() {
        return Err(format!(
            "ffi: symbol '{symbol}' was not found in '{library_name}'"
        ));
    }
    push_symbol_callable(api, symbol);
    Ok(1)
}

/// `__index` for a cdata: array element or struct field.
fn index_cdata(state: &mut crate::FfiState, api: StackApi) -> Result<c_int, String> {
    let payload = non_null(api.to_user_data(1))
        .ok_or_else(|| String::from("ffi: indexed value is not a cdata"))?;
    let payload = payload as *mut u8;
    let header = unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
    let ty = state
        .types
        .get(header.type_id)
        .ok_or_else(|| String::from("ffi: cdata type was dropped"))?;

    match &*ty {
        Type::Array { of, .. } => {
            let element = api
                .to_integer(2)
                .ok_or_else(|| String::from("ffi: array index must be an integer"))?;
            if element < 0 || element as u64 >= header.count {
                return Err(format!(
                    "ffi: array index {element} is outside [0, {})",
                    header.count
                ));
            }
            let offset = (element as usize) * of.size();
            // SAFETY: `offset` is inside the allocated element range.
            unsafe {
                let slot = value_bytes(payload, 0).add(offset);
                push_typed_value(state, api, of, slot);
            }
            Ok(1)
        }
        Type::Record(record) => {
            let name = type_argument(api, 2)?;
            let field = find_field(record, &name)
                .ok_or_else(|| format!("ffi: struct '{}' has no field '{name}'", record.name))?;
            let offset = field_offset(record, &name).unwrap_or(field.offset);
            // SAFETY: the field offset is inside the struct's computed size.
            unsafe {
                let slot = value_bytes(payload, 0).add(offset);
                push_typed_value(state, api, &field.ty.clone(), slot);
            }
            Ok(1)
        }
        // A pointer is indexable: `ip[i]` reads `*(int32_t*)(base + i*4)`.
        // The bound is the pointee's size; the caller is responsible for staying
        // within the memory the pointer names, exactly as in LuaJIT.
        Type::Pointer { to, .. } => {
            let element = api
                .to_integer(2)
                .ok_or_else(|| String::from("ffi: pointer index must be an integer"))?;
            if element < 0 {
                return Err(String::from("ffi: negative pointer index"));
            }
            // SAFETY: the held pointer value names readable memory; this is the
            // same contract LuaJIT's pointer indexing has.
            let bytes = unsafe { std::slice::from_raw_parts(value_bytes(payload, 0), 8) };
            let base = read_pointer(bytes);
            let offset = (element as usize) * to.size().max(1);
            unsafe {
                let slot = (base as *mut u8).wrapping_add(offset);
                push_typed_value(state, api, to, slot);
            }
            Ok(1)
        }
        _ => Err(String::from("ffi: this cdata type cannot be indexed")),
    }
}

/// Pushes the Lua value at `slot` interpreted as `ty`.
///
/// A scalar becomes a Lua number; a pointer becomes a userdata (or nil).
///
/// # Safety
///
/// `slot` must point at `ty`'s storage inside a live cdata.
unsafe fn push_typed_value(state: &mut crate::FfiState, api: StackApi, ty: &Type, slot: *mut u8) {
    match ty {
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            let mut raw = [0u8; 4];
            std::ptr::copy_nonoverlapping(slot, raw.as_mut_ptr(), 4);
            api.push_number(f64::from(f32::from_bits(u32::from_le_bytes(raw))));
        }
        Type::Scalar(Scalar::Float { .. }) => {
            let mut raw = [0u8; 8];
            std::ptr::copy_nonoverlapping(slot, raw.as_mut_ptr(), 8);
            api.push_number(f64::from_bits(u64::from_le_bytes(raw)));
        }
        Type::Scalar(Scalar::Bool) => api.push_boolean(*slot != 0),
        Type::Scalar(Scalar::Int { bits, signed }) => {
            let bytes = std::slice::from_raw_parts(slot, (*bits / 8) as usize);
            api.push_integer(read_integer(bytes, *bits, *signed));
        }
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            let bytes = std::slice::from_raw_parts(slot, 8);
            let word = read_pointer(bytes);
            if word == 0 {
                api.push_nil();
            } else {
                let type_id = state.types.intern(ty.clone());
                let _ = push_pointer_cdata(api, type_id, word, state.limits.max_allocation);
            }
        }
        Type::Array { .. } | Type::Record(_) | Type::Void => api.push_nil(),
    }
}

/// Pushes a pointer-typed cdata holding `word`, with the cdata metatable.
///
/// `max_allocation` is the state's current cap; a pointer cdata is eight bytes,
/// so it only fails when the cap was deliberately lowered below that.
fn push_pointer_cdata(api: StackApi, type_id: u32, word: u64, max_allocation: usize) -> Option<()> {
    let ty = Type::Pointer {
        to: Box::new(Type::Void),
        is_const: false,
    };
    allocate(api, type_id, &ty, None, max_allocation).ok()?;
    let payload = non_null(api.to_user_data(-1))? as *mut u8;
    // SAFETY: the fresh pointer cdata has 8 bytes of value storage.
    unsafe {
        let value = value_bytes(payload, 0);
        write_unsigned(std::slice::from_raw_parts_mut(value, 8), 64, word);
    }
    attach_cdata_metatable(api);
    Some(())
}

/// `cdata[index] = value` / `cdata.field = value`.
pub(crate) fn newindex(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let payload = non_null(api.to_user_data(1))
            .ok_or_else(|| String::from("ffi: assigned value is not a cdata"))?;
        let payload = payload as *mut u8;
        let header = unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
        let ty = state
            .types
            .get(header.type_id)
            .ok_or_else(|| String::from("ffi: cdata type was dropped"))?;

        let (slot, element_ty) = match &*ty {
            Type::Array { of, .. } => {
                let element = api
                    .to_integer(2)
                    .ok_or_else(|| String::from("ffi: array index must be an integer"))?;
                if element < 0 || element as u64 >= header.count {
                    return Err(format!("ffi: array index {element} is out of bounds"));
                }
                let offset = (element as usize) * of.size();
                // SAFETY: `offset` is inside the allocation.
                (
                    unsafe { value_bytes(payload, 0).add(offset) },
                    (**of).clone(),
                )
            }
            Type::Record(record) => {
                let name = type_argument(api, 2)?;
                let field = find_field(record, &name).ok_or_else(|| {
                    format!("ffi: struct '{}' has no field '{name}'", record.name)
                })?;
                let offset = field_offset(record, &name).unwrap_or(field.offset);
                // SAFETY: the field offset is inside the struct.
                (
                    unsafe { value_bytes(payload, 0).add(offset) },
                    field.ty.clone(),
                )
            }
            // `ip[i] = v` writes through the held pointer.
            Type::Pointer { to, .. } => {
                let element = api
                    .to_integer(2)
                    .ok_or_else(|| String::from("ffi: pointer index must be an integer"))?;
                if element < 0 {
                    return Err(String::from("ffi: negative pointer index"));
                }
                // SAFETY: the held pointer names writable memory; the caller is
                // responsible for staying within it, as in LuaJIT.
                let bytes = unsafe { std::slice::from_raw_parts(value_bytes(payload, 0), 8) };
                let base = read_pointer(bytes);
                let offset = (element as usize) * to.size().max(1);
                ((base as *mut u8).wrapping_add(offset), (**to).clone())
            }
            _ => return Err(String::from("ffi: this cdata type is not assignable")),
        };

        // SAFETY: `slot` points at `element_ty`'s storage inside the cdata.
        unsafe { write_scalar_from_index(api, slot, &element_ty, 3) };
        Ok(0)
    })
}

/// The address and the known byte extent of what `index` names.
///
/// * an array cdata: its first element's address and the bytes it owns;
/// * a struct cdata: its address and its declared size, which is what LuaJIT
///   reads when `ffi.string`/`ffi.fill` is handed a record;
/// * a pointer cdata: the pointed-to address, with `None` because the size is
///   whatever the pointed-to object is — exactly LuaJIT's contract;
/// * anything else (a scalar, `void`): a clear error rather than a silent zero,
///   so `ffi.string(42)` raises instead of reading address 0.
fn data_address_and_extent(
    state: &mut crate::FfiState,
    api: StackApi,
    index: c_int,
) -> Result<(u64, Option<usize>), String> {
    let payload =
        non_null(api.to_user_data(index)).ok_or_else(|| String::from("ffi: expected a cdata"))?;
    let payload = payload as *mut u8;
    let header = unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
    let ty = state
        .types
        .get(header.type_id)
        .ok_or_else(|| String::from("ffi: cdata type was dropped"))?;
    match &*ty {
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            let bytes = unsafe { std::slice::from_raw_parts(value_bytes(payload, 0), 8) };
            Ok((read_pointer(bytes), None))
        }
        Type::Array { of, .. } => {
            let address = unsafe { value_bytes(payload, 0) as usize as u64 };
            let extent = (header.count as usize).saturating_mul(of.size());
            Ok((address, Some(extent)))
        }
        Type::Record(record) => {
            let address = unsafe { value_bytes(payload, 0) as usize as u64 };
            Ok((address, Some(record.size)))
        }
        _ => Err(String::from(
            "ffi: expected a pointer, array or struct cdata; a scalar has no buffer to read",
        )),
    }
}

// ---------------------------------------------------------------------------
// tostring / call
// ---------------------------------------------------------------------------

/// `tostring(cdata)`.
pub(crate) fn to_string(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let payload =
            non_null(api.to_user_data(1)).ok_or_else(|| String::from("ffi: bad cdata"))?;
        let payload = payload as *mut u8;
        let header = unsafe { header_at(payload) }.ok_or_else(|| String::from("ffi: bad cdata"))?;
        let ty = state
            .types
            .get(header.type_id)
            .ok_or_else(|| String::from("ffi: cdata type was dropped"))?;
        let length = (header.len as usize).min(8);
        let bytes = unsafe { std::slice::from_raw_parts(value_bytes(payload, 0), length) };
        let text = match &*ty {
            Type::Pointer { .. } | Type::FunctionPointer { .. } => {
                format!("cdata<{}>: 0x{:016X}", ty.display(), read_pointer(bytes))
            }
            _ => match tonumber_value(&ty, bytes) {
                Some(number) if number.fract() == 0.0 => {
                    format!("cdata<{}>: {}", ty.display(), number as i64)
                }
                Some(number) => format!("cdata<{}>: {number}", ty.display()),
                None => format!("cdata<{}>", ty.display()),
            },
        };
        api.push_str(&text);
        Ok(1)
    })
}

/// `callee(...)`: either a resolved C symbol call or a ctype construction.
///
/// A `ffi.C.name` / library-symbol callee is a table carrying CFUNC_FIELD; its
/// `__call` is this op.  Any other call reaches a ctype value's construction,
/// which behaves like `ffi.new`.
pub(crate) fn call(api: StackApi) -> Result<c_int, String> {
    // `ffi.C` etc: the callable's symbol name.  Read raw, because the table's own
    // `__index` is this very handler.
    if api.is_table(1) {
        api.raw_get_field(1, CFUNC_FIELD);
        let name = api
            .to_bytes(-1)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        api.set_top(-2);
        if let Some(name) = name {
            return call_c_symbol(api, &name);
        }
    }
    new_(api)
}

/// Calls a resolved C symbol with the arguments after the callee.
///
/// # Why the native call runs outside the state borrow
///
/// A C call can do two things that break a live [`with_state`] guard:
///
/// * **re-enter this module** — an event handler, a comparator, any callback
///   cast with `ffi.cast` runs Lua code while the C call is still on the stack,
///   and that Lua code calls `ffi.*` again;
/// * **raise a Lua error** — `lua_error` `longjmp`s straight back to the nearest
///   protected Lua boundary, crossing this Rust frame without running its
///   destructors.
///
/// Either one would leave the thread-local `RefCell` permanently borrowed (the
/// first panics with "already borrowed", the second strands the guard and every
/// later `ffi` call fails), so the state is borrowed twice, briefly: once to
/// resolve and prepare, once to publish the result.  Nothing between the two
/// borrows touches `FfiState`.
fn call_c_symbol(api: StackApi, name: &str) -> Result<c_int, String> {
    // Borrow 1: resolve the signature and symbol, check the arity, prepare the
    // call site.  All of it is pure bookkeeping; no native code runs here.
    let (signature, symbol, mut site) = with_state(api, |state, api| {
        let signature = state.cdefs.function(name).cloned().ok_or_else(|| {
            format!("ffi: no cdef signature for '{name}'; declare it before calling it")
        })?;
        let symbol = crate::ffi::executable_symbol(name)
            .or_else(|| {
                state
                    .libraries
                    .iter()
                    .find_map(|library| library.resolve(name))
            })
            .ok_or_else(|| format!("ffi: symbol '{name}' was not resolved"))?;

        let arg_count = signature.args.len();
        let supplied = api.get_top() - 1;
        if (supplied as usize) < arg_count {
            return Err(format!(
                "ffi: '{name}' expects {arg_count} arguments, got {supplied}"
            ));
        }
        let site = crate::dynlib::CallSite::new(signature.ret.clone(), signature.args.clone())?;
        Ok((signature, symbol, site))
    })?;

    // Borrow-free: marshal the arguments and invoke.  No `RefCell` guard is live
    // across this block, so a re-entrant or raising callback cannot strand it.
    let arg_count = signature.args.len();
    let mut slots = vec![0u128; arg_count.max(1)];
    let mut slot_pointers: Vec<*mut std::os::raw::c_void> = Vec::with_capacity(arg_count);
    for (position, argument) in signature.args.iter().enumerate() {
        let value_index = 2 + position as c_int;
        write_argument_word(api, value_index, argument, &mut slots[position]);
        slot_pointers.push(&mut slots[position] as *mut u128 as *mut std::os::raw::c_void);
    }
    let mut result = 0u128;
    // SAFETY: each slot holds an argument of the prepared type; `result` is
    // 16 bytes and 8-aligned.
    unsafe {
        site.call(
            symbol,
            &mut result as *mut u128 as *mut std::os::raw::c_void,
            &mut slot_pointers,
        );
    }

    // Borrow 2: publish the result.  `push_call_result` interns the return type,
    // which is the only state it needs.
    with_state(api, |state, api| {
        push_call_result(api, state, &signature.ret, &result);
        Ok(1)
    })
}

/// Writes argument `index` as `ty` into a 16-byte `slot`.
fn write_argument_word(api: StackApi, index: c_int, ty: &Type, slot: &mut u128) {
    let bytes = unsafe { std::slice::from_raw_parts_mut(slot as *mut u128 as *mut u8, 16) };
    match ty {
        Type::Scalar(Scalar::Float { .. }) => {
            if let Some(number) = api.to_number(index) {
                bytes[..8].copy_from_slice(&number.to_bits().to_le_bytes());
            }
        }
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            let word = pointer_word(api, index);
            bytes[..8].copy_from_slice(&word.to_le_bytes());
        }
        Type::Scalar(Scalar::Int { bits, .. }) => {
            let value = api.to_integer(index).unwrap_or(0) as u64;
            let count = ((*bits / 8) as usize).min(8);
            bytes[..count].copy_from_slice(&value.to_le_bytes()[..count]);
        }
        Type::Scalar(Scalar::Bool) => bytes[0] = u8::from(api.to_boolean(index)),
        _ => {}
    }
}

/// Pushes a C call's result per its declared return type.
fn push_call_result(api: StackApi, state: &mut crate::FfiState, ty: &Type, slot: &u128) {
    let bytes = unsafe { std::slice::from_raw_parts(slot as *const u128 as *const u8, 16) };
    match ty {
        Type::Void => {}
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            let raw = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
            api.push_number(f64::from(f32::from_bits(raw)));
        }
        Type::Scalar(Scalar::Float { .. }) => {
            let raw = u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]));
            api.push_number(f64::from_bits(raw));
        }
        Type::Scalar(Scalar::Bool) => api.push_boolean(bytes[0] != 0),
        Type::Scalar(Scalar::Int { bits, signed }) => {
            api.push_integer(read_integer(bytes, *bits, *signed));
        }
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            let word = read_pointer(bytes);
            if word == 0 {
                api.push_nil();
            } else {
                let type_id = state.types.intern(ty.clone());
                let _ = push_pointer_cdata(api, type_id, word, state.limits.max_allocation);
            }
        }
        _ => api.push_nil(),
    }
}

// ---------------------------------------------------------------------------
// ffi.load
// ---------------------------------------------------------------------------

/// `ffi.load(name)`: open a library and return a table whose `__index` resolves
/// its exports.
pub(crate) fn load(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let name = type_argument(api, 1)?;
        if state.libraries.len() >= state.limits.max_libraries
            && !state.libraries.iter().any(|library| library.name == name)
        {
            return Err(format!(
                "ffi: {} libraries already loaded; the cap is {}",
                state.libraries.len(),
                state.limits.max_libraries
            ));
        }
        if !state.libraries.iter().any(|library| library.name == name) {
            let library = crate::dynlib::LoadedLibrary::open(&name)?;
            state.libraries.push(library);
        }
        // The library table: `{ __kwx_ffi_library = name }` with a metatable
        // `__index` that resolves the library's exports.
        api.create_table(0, 2);
        api.push_str(&name);
        api.set_field(-2, LIBRARY_FIELD);
        api.create_table(0, 1);
        api.ffi_push_function(Op::Index as c_int);
        api.set_field(-2, "__index");
        api.set_metatable(-2);
        Ok(1)
    })
}

// ---------------------------------------------------------------------------
// Callback invocation and release
// ---------------------------------------------------------------------------

/// Routes a trampoline call into the Lua closure it holds.
pub(crate) fn run_callback(
    api: StackApi,
    family: c_int,
    slot: c_int,
    words: &[u64; 6],
) -> Result<u64, String> {
    // Snapshot everything the call needs from the state, then drop the borrow: a
    // callback may re-enter the module (e.g. `ffi.new` inside the Lua body), and
    // holding the `RefCell` across the `pcall` would panic with "already
    // borrowed".  Only type ids are snapshotted; the pushes happen borrow-free.
    let (ty, reference, argument_ids, max_allocation) = with_state(api, |state, _api| {
        if state.callbacks.is_released(family, slot) {
            return Err(String::from(
                "ffi: callback invoked after release(); the slot is gone",
            ));
        }
        let (ty, reference) = match state.callbacks.get(family, slot) {
            Some(entry) if entry.reference >= 0 => (entry.ty.clone(), entry.reference),
            Some(_) => return Err(String::from("ffi: callback slot lost its closure")),
            None => return Err(format!("ffi: no callback at family {family}, slot {slot}")),
        };
        let argument_ids = match &ty {
            Type::FunctionPointer { args, .. } => args
                .iter()
                .map(|argument| {
                    if argument.is_pointer() {
                        Some(state.types.intern(argument.clone()))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        Ok((ty, reference, argument_ids, state.limits.max_allocation))
    })?;

    let registry = api.registry_index();
    // The trampoline fires from *inside* a C call made by `call_c_symbol`, so this
    // frame is not a Lua C-function boundary: `set_top(0)` would discard the
    // arguments and locals of the enclosing `ffi_dispatch`.  Save the entry top
    // and restore exactly it, which is the only stack discipline Lua allows here.
    let base = api.get_top();
    api.raw_get_i(registry, i64::from(reference));
    if !api.is_function(-1) {
        api.set_top(base);
        return Err(String::from(
            "ffi: callback closure is no longer a function",
        ));
    }
    let Type::FunctionPointer { args, .. } = &ty else {
        api.set_top(base);
        return Err(String::from("ffi: callback has a non-function type"));
    };
    let arity = family_arity(family).min(args.len());
    for (position, argument) in args.iter().take(arity).enumerate() {
        push_callback_argument(
            api,
            argument,
            words[position],
            argument_ids.get(position).copied().flatten(),
            max_allocation,
        );
    }
    // The borrow is released; the Lua body may call back into the module.
    let status = api.pcall(arity as c_int, 1, 0);
    if !status.is_ok() {
        let message = api
            .to_bytes(-1)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_else(|| String::from("(callback raised a non-string error)"));
        api.set_top(base);
        return Err(message);
    }
    let word = return_word(api, &ty);
    api.set_top(base);
    Ok(word)
}

/// Pushes one callback argument as a Lua value per its declared type.
///
/// `pointer_type_id` is the pre-interned type id for a pointer-typed argument and
/// `max_allocation` the state's cap, so this function takes no state borrow and
/// the callback may re-enter the module freely.
fn push_callback_argument(
    api: StackApi,
    ty: &Type,
    word: u64,
    pointer_type_id: Option<u32>,
    max_allocation: usize,
) {
    match ty {
        Type::Scalar(Scalar::Float { bits: 32 }) => {
            api.push_number(f64::from(f32::from_bits(word as u32)))
        }
        Type::Scalar(Scalar::Float { .. }) => api.push_number(f64::from_bits(word)),
        Type::Scalar(Scalar::Bool) => api.push_boolean(word != 0),
        Type::Scalar(Scalar::Int { bits, signed }) => {
            let bytes = word.to_le_bytes();
            api.push_integer(read_integer(&bytes, *bits, *signed));
        }
        Type::Pointer { .. } | Type::FunctionPointer { .. } => {
            if word == 0 {
                api.push_nil();
            } else if let Some(type_id) = pointer_type_id {
                let _ = push_pointer_cdata(api, type_id, word, max_allocation);
            } else {
                api.push_nil();
            }
        }
        _ => api.push_nil(),
    }
}

/// The word a callback's single Lua result becomes for the C caller.
fn return_word(api: StackApi, ty: &Type) -> u64 {
    let Type::FunctionPointer { ret, .. } = ty else {
        return 0;
    };
    match &**ret {
        Type::Void => 0,
        Type::Scalar(Scalar::Float { .. }) => api.to_number(-1).map(|n| n.to_bits()).unwrap_or(0),
        Type::Scalar(Scalar::Int { .. }) => api.to_integer(-1).unwrap_or(0) as u64,
        Type::Pointer { .. } => 0,
        _ => api.to_integer(-1).unwrap_or(0) as u64,
    }
}

/// `release(handle)`: frees a cast closure's trampoline slot.
pub(crate) fn release(api: StackApi) -> Result<c_int, String> {
    with_state(api, |state, api| {
        let (family, slot) = if api.type_of(1) == lua_type::NUMBER {
            let packed = api
                .to_integer(1)
                .ok_or_else(|| String::from("ffi: bad handle"))?;
            unpack_handle(packed)
        } else if api.type_of(1) == lua_type::USERDATA {
            read_callback_handle(api, 1)?
        } else {
            return Err(String::from(
                "ffi: release expects a handle or a callback cdata",
            ));
        };
        state
            .callbacks
            .release(api, CallbackHandle { family, slot });
        Ok(0)
    })
}

/// Packs a `(family, slot)` pair into one integer handle.
fn pack_handle(handle: CallbackHandle) -> i64 {
    ((handle.family as i64) << 16) | (handle.slot as i64 & 0xFFFF)
}

fn unpack_handle(packed: i64) -> (c_int, c_int) {
    (
        ((packed >> 16) & 0xFFFF) as c_int,
        (packed & 0xFFFF) as c_int,
    )
}

/// Records a callback handle on the cdata at `index` so `release` can find it.
///
/// The cdata metatable is shared across every cdata, so it cannot carry per-value
/// data.  The handle goes into the header's otherwise-unused `count` word (a
/// function-pointer value is one 8-byte word, so `count` has no meaning there).
fn record_callback_handle(api: StackApi, index: c_int, handle: CallbackHandle) {
    let payload = api.to_user_data(index) as *mut u8;
    if payload.is_null() {
        return;
    }
    // SAFETY: a cdata this module allocated carries the header at its start.
    unsafe {
        let header = payload as *mut crate::cdata::CData;
        (*header).count = pack_handle(handle) as u64;
    }
}

/// The callback handle a callback cdata records.
fn read_callback_handle(api: StackApi, index: c_int) -> Result<(c_int, c_int), String> {
    let payload = api.to_user_data(index) as *mut u8;
    if payload.is_null() {
        return Err(String::from("ffi: value is not a callback cdata"));
    }
    // SAFETY: a cdata this module allocated carries the header at its start.
    let packed = unsafe { (*(payload as *const crate::cdata::CData)).count as i64 };
    if packed == 0 {
        return Err(String::from("ffi: cdata has no callback handle"));
    }
    Ok(unpack_handle(packed))
}

/// `Some(pointer)` when it is non-null.
fn non_null(pointer: *mut std::os::raw::c_void) -> Option<*mut std::os::raw::c_void> {
    (!pointer.is_null()).then_some(pointer)
}
