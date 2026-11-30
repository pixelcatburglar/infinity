-- Compile once per generation; transactional consumers execute only typed Rust values.
return {
    Compile = function(data)
        return data
    end,
}
