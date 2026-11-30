-- Ordinary ship-loss physical policy is authored content, not a client handler.
register.content {
    key = 'ship_loss',
    schema_version = 1,
    content_version = '1',
    datasets = {},
    state_schema = 'ship_loss_v1',
    operations = { 'Compile' },
    progress_rules = {},
}
