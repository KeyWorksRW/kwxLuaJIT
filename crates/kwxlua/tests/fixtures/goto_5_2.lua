-- 5.2 or newer: `goto` and a label are syntax errors in 5.1.
local total = 0
for index = 1, 3 do
    if index == 2 then goto continue end
    total = total + index
    ::continue::
end
return total
