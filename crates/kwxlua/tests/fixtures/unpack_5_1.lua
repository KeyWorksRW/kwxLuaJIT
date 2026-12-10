-- 5.1 only: `unpack` is a global in 5.1 and absent from 5.2 onward.
local values = { 1, 2, 3 }
local first, second = unpack(values)
return first + second
