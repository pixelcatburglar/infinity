-- Ship clone bay policy is an authored package, not an RPC or event handler.
register.content {
    key = "ship_clone_bays",
    schema_version = 1,
    content_version = "2",
    datasets = {},
    state_schema = "ship_clone_bays_v1",
    operations = { "Compile" },
    progress_rules = {},
}
