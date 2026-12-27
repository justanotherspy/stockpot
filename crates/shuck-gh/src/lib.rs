//! GitHub access for shuck: the REST and GraphQL client ([`gh`]), working out
//! which pull request or run to look at ([`target`]), and the on-disk cache
//! ([`cache`]).

pub mod cache;
pub mod checkout;
pub mod gh;
pub mod reviews;
pub mod security;
pub mod tags;
pub mod target;
pub mod token;
