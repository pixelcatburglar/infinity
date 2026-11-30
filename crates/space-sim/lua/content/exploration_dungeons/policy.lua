-- Closed publication policy. Provenance is descriptive identity, never a
-- runtime fallback switch. Both sources compile to the same completion modes.
return {
    Compile = function(input)
        if input.provenance ~= "existing_server_authoring" and
           input.provenance ~= "exported_layout_with_retained_author_policy" then
            error("unknown exploration provenance")
        end
        if input.completion == "encounters" then return "encounters" end
        if input.completion == "containers" then return "containers" end
        if input.completion == "resources" then return "resources" end
        error("unknown exploration completion")
    end
}
