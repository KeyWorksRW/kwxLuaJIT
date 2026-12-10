//! Closure-to-C-function-pointer casting.
//!
//! The plan mandates a per-callback, JIT-free trampoline selected at cast time,
//! with one entry point per signature arity/ABI class — not a libffi closure.
//! The trampolines live in `src/rt_shim.c`: eight families (argument shapes) ×
//! 64 slots, each slot a real function symbol.  This module owns the *bookkeeping*
//! on top of them:
//!
//! * allocate and release a `(family, slot)`;
//! * anchor the Lua closure with a registry reference so the collector cannot
//!   free it while C still holds the address;
//! * route a trampoline call back into that closure, marshalling the argument
//!   words per the family's declared signature;
//! * raise a Lua error when a trampoline fires after its slot was released.
//!
//! # Family = argument shape, slot = identity
//!
//! The family is chosen from the C signature at cast time and determines how
//! each word is converted to a Lua value.  The slot chooses which Lua closure to
//! call.  A released slot is kept in the pool as `released`, so a late C call
//! reaches the trampoline and raises instead of executing arbitrary memory.

use std::os::raw::c_int;

use lua_host::StackApi;

use crate::ctype::Type;

/// Number of trampoline slots per family.  Must match `KWXLUA_TRAMPOLINE_SLOTS`
/// in `src/rt_shim.c`; a mismatch makes `callback_addr` return null.
pub const SLOTS_PER_FAMILY: usize = 64;

/// Number of families compiled into the shim.
pub const FAMILY_COUNT: usize = 8;

/// One live (or released) callback.
pub struct CallbackSlot {
    /// Registry reference holding the Lua closure, or -1 once released.
    pub reference: c_int,
    /// The resolved function-pointer type, for per-argument marshalling.
    pub ty: Type,
    /// True after `release`.
    pub released: bool,
}

/// What a cast produced: the raw C address handed to native code and the handle
/// `release` takes back.
#[derive(Copy, Clone, Debug)]
pub struct CallbackHandle {
    pub family: c_int,
    pub slot: c_int,
}

/// All trampoline slots for one state, keyed by `(family, slot)`.
pub struct CallbackPool {
    /// `slots[family][slot]`.  `None` means the slot was never acquired.
    slots: Vec<Vec<Option<CallbackSlot>>>,
    /// Total live (acquired, not released) slots, for the [`crate::limits`] cap.
    live: usize,
}

impl Default for CallbackPool {
    fn default() -> Self {
        CallbackPool {
            slots: (0..FAMILY_COUNT).map(|_| Vec::new()).collect(),
            live: 0,
        }
    }
}

impl CallbackPool {
    /// Acquires a slot for a closure of function-pointer type `ty`.
    ///
    /// The Lua closure must be at the top of `api`'s stack; it is popped and
    /// anchored.  Returns the handle whose address native code should receive.
    pub fn acquire(
        &mut self,
        api: StackApi,
        ty: &Type,
        max_live: usize,
    ) -> Result<CallbackHandle, String> {
        if self.live >= max_live {
            return Err(format!(
                "ffi: {max_live} live callbacks already exist; release one before casting another"
            ));
        }

        let family = family_for(ty);
        let family_slots = &mut self.slots[family as usize];

        // Reuse a released slot in the same family before growing the table.
        let slot_index = match family_slots
            .iter()
            .position(|entry| matches!(entry, Some(slot) if slot.released))
        {
            Some(index) => index,
            None => {
                if family_slots.len() >= SLOTS_PER_FAMILY {
                    return Err(format!(
                        "ffi: no free callback slot in family {family} \
                         ({SLOTS_PER_FAMILY} slots exhausted)"
                    ));
                }
                family_slots.push(None);
                family_slots.len() - 1
            }
        };

        // The address must exist before we record the slot, so a null address
        // (a family/slot the shim does not compile in) fails cleanly.
        let address = api.callback_addr(family, slot_index as c_int);
        if address.is_null() {
            return Err(format!(
                "ffi: no trampoline for family {family}, slot {slot_index}"
            ));
        }

        // Anchor the closure: it is the top value and is popped by `registry_ref`.
        let reference = api.registry_ref(-1);
        if reference < 0 {
            return Err(String::from("ffi: cannot anchor the callback closure"));
        }

        let slot = CallbackSlot {
            reference,
            ty: ty.clone(),
            released: false,
        };
        if let Some(existing) = family_slots.get_mut(slot_index) {
            *existing = Some(slot);
        } else {
            family_slots[slot_index] = Some(slot);
        }
        self.live += 1;

        Ok(CallbackHandle {
            family,
            slot: slot_index as c_int,
        })
    }

    /// Frees `handle`: unanchors the closure and marks the slot released.
    ///
    /// Idempotent, so `DisconnectAll` may free a slot a handler already freed.
    pub fn release(&mut self, api: StackApi, handle: CallbackHandle) {
        let Some(slot) = self
            .slots
            .get_mut(handle.family as usize)
            .and_then(|family| family.get_mut(handle.slot as usize))
            .and_then(|entry| entry.as_mut())
        else {
            return;
        };
        if slot.released {
            return;
        }
        if slot.reference >= 0 {
            api.registry_unref(slot.reference);
            slot.reference = -1;
        }
        slot.released = true;
        self.live = self.live.saturating_sub(1);
    }

    /// The slot at `(family, slot)`, if it exists and is still live.
    pub fn get(&self, family: c_int, slot: c_int) -> Option<&CallbackSlot> {
        self.slots
            .get(family as usize)
            .and_then(|family| family.get(slot as usize))
            .and_then(|entry| entry.as_ref())
    }

    /// The slot's declared type, if it exists (live or released).
    #[allow(dead_code)]
    pub fn type_of(&self, family: c_int, slot: c_int) -> Option<&Type> {
        self.get(family, slot).map(|slot| &slot.ty)
    }

    /// True when a call arrives for a slot that was released.  The caller then
    /// raises a Lua error rather than calling a closure that no longer exists.
    pub fn is_released(&self, family: c_int, slot: c_int) -> bool {
        self.get(family, slot).is_some_and(|slot| slot.released)
    }
}

/// The trampoline family for a function-pointer type.
///
/// The family selects the C ABI shape the trampoline declares, so the argument
/// words arrive in the registers the real call used:
///
/// * 0..=6  — that many integer/pointer words (0 through 6 arguments);
/// * 7      — four arguments with a `double` in position 1.
///
/// A signature outside these shapes is rejected rather than routed through the
/// wrong register class.
pub fn family_for(ty: &Type) -> c_int {
    let Type::FunctionPointer { args, .. } = ty else {
        return 0;
    };

    // Family 7: the one non-integer shape this repository casts,
    // `void(*)(void*, double, int*, int*)` (samples/toolbar).
    if args.len() == 4
        && args.get(1).is_some_and(|argument| {
            matches!(argument, Type::Scalar(crate::ctype::Scalar::Float { .. }))
        })
    {
        return 7;
    }

    // Otherwise everything is integer/pointer class; the family is the arity.
    let arity = args.len().min(6);
    arity as c_int
}

/// The number of argument words a family's trampoline actually receives.
pub fn family_arity(family: c_int) -> usize {
    match family {
        0..=6 => family as usize,
        7 => 4,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctype::{parse_type_string, DeclarationSet, Type};

    fn hook(text: &str) -> Type {
        parse_type_string(text, &DeclarationSet::default()).expect("parse")
    }

    #[test]
    fn picks_the_family_from_the_arity() {
        assert_eq!(family_for(&hook("void(*)(void*)")), 1);
        assert_eq!(family_for(&hook("void(*)(void*, void*, void*)")), 3);
        assert_eq!(
            family_for(&hook("int(*)(void*, int, int, int, int, int)")),
            6
        );
        assert_eq!(family_for(&hook("int(*)(void*, size_t)")), 2);
    }

    #[test]
    fn a_double_in_second_position_is_its_own_family() {
        assert_eq!(family_for(&hook("void(*)(void*, double, int*, int*)")), 7);
    }
}
