-- Resource facts stay in the SDE. This policy owns their public version family.
return {
    Compile = function(resources)
        return { resources = resources, major = 1, minor = 0, patch = 0 }
    end,
    SelectVersion = function(current, requested, historical)
        if current == requested then
            if historical then return 'current' end
            return 'unchanged'
        end
        if historical then return 'retained' end
        return 'current'
    end,
}
