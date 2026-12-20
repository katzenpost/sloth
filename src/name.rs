//! Your name in groups: the name sloth mints into its vouchers and introduces itself with.

use std::path::Path;

use pigeonhole_protocols::secret::Secret;

/// The name to start with, for the state in `dir` sealed with `key`: the one `given`, asked for
/// on the first start or given with --name; none otherwise, the state having it.
pub fn settle(_dir: &Path, _key: Option<&Secret>, given: Option<&str>, _ask: &mut dyn FnMut() -> String) -> Result<String, String> {
    Ok(given.unwrap_or_default().to_string())
}
