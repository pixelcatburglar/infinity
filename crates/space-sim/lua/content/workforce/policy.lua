local policy = {}
function policy.Compile(input)
    return { version = input.version, max_import_sources = input.max_import_sources }
end
return policy
