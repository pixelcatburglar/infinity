-- Server-authored ship clone bay policy compiler.
-- Compile maps the authored policy document onto the typed values the server
-- executes mechanically; the invitation duration is converted to FILETIME
-- ticks (100 ns units, client blue time).
return {
    Compile = function(input)
        local authored = input.authored
        return {
            installation_fee_isk = authored.installation_fee_isk,
            installation_payee = authored.installation_payee,
            invitation_ticks = authored.invitation_seconds * input.ticks_per_second,
            recloner = authored.recloner,
            landing_meters = authored.landing_meters,
        }
    end,
}
