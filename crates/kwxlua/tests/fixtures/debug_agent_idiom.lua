-- The evaluate_expression idiom from lua/wx/debug_agent.lua:702-711.
local function evaluate(expr, environment)
    local chunk, err = loadstring("return " .. expr)
    if not chunk then
        chunk, err = loadstring(expr)
    end
    if not chunk then
        return false, "compile error: " .. tostring(err)
    end

    setfenv(chunk, environment)
    local ok, result = pcall(chunk)
    if not ok then
        return false, "runtime error: " .. tostring(result)
    end
    return true, result
end

return evaluate("1 + 1", {})
