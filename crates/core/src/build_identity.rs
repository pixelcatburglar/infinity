//! Compile-time source revision stamped by the build environment.
//! Fixed in the binary without runtime reads or allocation; without the
//! variable the commit is `dev`. No client mirror or game data.

/// The commit stamped by `INFINITY_BUILD_COMMIT` at compile time, or `dev`.
pub fn commit() -> &'static str {
    option_env!("INFINITY_BUILD_COMMIT").unwrap_or("dev")
}

