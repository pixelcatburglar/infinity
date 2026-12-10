-- Ordinary Abyss publication policy. Scheduling weights, geometry and loot
-- are server-authored, not a recovered private distribution. No tick calls Lua.
return {
    Compile = function(input)
        if input.provenance ~= "server-authored" then
            error("unknown Abyss provenance")
        end
        if input.version ~= "abyssal-authored-1" then
            error("unsupported Abyss content version")
        end
        return input.version
    end
}
