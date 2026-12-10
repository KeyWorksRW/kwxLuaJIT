-- 5.2 only: `bit32` arrived in 5.2 and was removed in 5.3, so this script must
-- neither fall back to 5.1 (where the library does not exist) nor reach 5.3.
local flag = bit32.band(0x0F, 0x03)
return bit32.bor(flag, 0x10)
