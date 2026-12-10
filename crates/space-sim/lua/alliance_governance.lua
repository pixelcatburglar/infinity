-- Alliance governance and existing corporation election policy share one generation.
register.content {
    key = 'alliance_governance',
    schema_version = 1,
    content_version = '1',
    datasets = {},
    state_schema = 'alliance_governance_v1',
    operations = { 'Compile' },
    progress_rules = {},
}

register.content {
    key = 'corporation_standings',
    schema_version = 1,
    content_version = '1',
    datasets = {},
    state_schema = 'corporation_standings_v1',
    operations = { 'Compile' },
    progress_rules = {},
}
