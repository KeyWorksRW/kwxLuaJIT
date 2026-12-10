-- 5.1 only: `loadstring` and `setfenv` are absent from 5.2 onward.
local environment = setmetatable({}, { __index = _G })
local chunk = loadstring("return 1 + 1")
setfenv(chunk, environment)
return chunk()
