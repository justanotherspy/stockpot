//! GitHub access for shuck and skim: the REST and GraphQL client ([`gh`]),
//! working out which pull request or run to look at ([`target`]), and the
//! on-disk cache ([`cache`]). Repositories ([`repos`]), pull requests as a
//! reviewer reads them ([`pulls`]) and what protects a repository
//! ([`settings`]) only read. The one way to change anything on GitHub is
//! [`mod@write`], which needs a permit that only an applied plan has.

pub mod cache;
pub mod checkout;
pub mod gh;
pub mod pulls;
pub mod repos;
pub mod reviews;
pub mod security;
pub mod settings;
pub mod stub;
pub mod tags;
pub mod target;
pub mod token;
pub mod write;
