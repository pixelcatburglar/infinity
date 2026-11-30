-- Compile authored eligibility and lifetime rules into the closed policy.
return {
    Compile = function(input)
        return input.authored
    end,
}
