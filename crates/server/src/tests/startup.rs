//! Production startup rejects disabled gameplay Lua before database or listeners.
//! A child process isolates global configuration, logging and panic-hook state.

const NAME: &str = "tests::startup::disabled_lua_is_rejected_before_database_startup";
const CHILD: &str = "INFINITY_DISABLED_LUA_CHILD";

#[test]
fn disabled_lua_is_rejected_before_database_startup() {
    if std::env::var_os(CHILD).is_some() {
        let error = crate::main().expect_err("required gameplay policies cannot be disabled");
        assert_eq!(error.to_string(), "Lua must be enabled for required gameplay content policies");
        return;
    }
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("startup-disabled-{}-{id}.toml", std::process::id()));
    std::fs::write(&path, "[lua]\nenabled = false\n[database]\nhost = '127.0.0.1'\nport = 1\n").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"]).env_clear().env(CHILD, "1").env("CONFIG", &path).status();
    std::fs::remove_file(path).unwrap();
    assert!(status.unwrap().success(), "disabled-Lua startup child failed");
}
