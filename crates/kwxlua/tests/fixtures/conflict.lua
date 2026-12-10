-- Needs 5.3 for `//` and only runs on 5.1 because of `unpack`: no release fits.
local values = { 4, 5 }
local first = unpack(values)
return first // 2
