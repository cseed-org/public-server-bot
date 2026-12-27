//! Answers to direct @mentions. Not built yet.

use super::Registry;
use crate::config::Reader;

pub const NAME: &str = "mentions";

pub const MIGRATIONS: &[&str] = &[];

pub fn register(_reader: &mut Reader<'_>, _registry: &mut Registry) {}
