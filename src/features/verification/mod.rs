//! Email verification: DMs, forms, codes and the Member role. Not built yet.

use super::Registry;
use crate::config::Reader;

pub const NAME: &str = "verification";

pub const MIGRATIONS: &[&str] = &[];

pub fn register(_reader: &mut Reader<'_>, _registry: &mut Registry) {}
