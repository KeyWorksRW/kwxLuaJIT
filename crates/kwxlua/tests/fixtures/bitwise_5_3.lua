-- 5.3 or newer: integer division and bitwise operators.
local flags = (1 << 3) | 2
local masked = ~flags & 0xFF
local halved = masked // 2
return halved >> 1
