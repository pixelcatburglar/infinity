//! One process-wide default game configuration for economic unit tests.

pub(crate) fn init_config() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| { infinity_config::init_game(Default::default()).unwrap(); });
}
