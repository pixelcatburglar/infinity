-- Automatic ship killmarks are an authored policy, not a client handler.
register.content {
    key = 'auto_killmarks',
    schema_version = 1,
    content_version = '1',
    datasets = {},
    state_schema = 'auto_killmarks_v1',
    operations = { 'Compile' },
    progress_rules = {},
}
