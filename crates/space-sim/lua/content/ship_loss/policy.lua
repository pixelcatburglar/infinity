-- Compile authored drop, lifetime, exclusion and settlement rules into the
-- closed policy. The authored data is already the immutable rule set.
return {
    Compile = function(input)
        return input.authored
    end,
}
