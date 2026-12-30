//! Kill points for crash tests. Only debug builds have them: a release build never reads the variable.

/// Ends the process at once, as a kill would, when `VELOPACK_FAILPOINT` names this point.
pub fn hit(name: &str) {
    #[cfg(debug_assertions)]
    if std::env::var("VELOPACK_FAILPOINT").is_ok_and(|point| point == name) {
        std::process::exit(EXIT_CODE);
    }
    #[cfg(not(debug_assertions))]
    let _ = name;
}

/// The exit code of a process that ended at a kill point.
pub const EXIT_CODE: i32 = 99;
