-- Compile once per content generation; Rust owns authoritative current-member reads.
return {
    Compile = function(data)
        return data
    end,
}
