//! Shared contract for every Coocoo crate and client.
//!
//! - [`wire`]: request/response/event envelopes exchanged over `/ws`.
//! - [`types`]: domain objects (hosts, projects, agents, timeline, browser).
//! - [`bus`]: in-process event fan-out ([`Emitter`]) and per-connection sinks ([`ConnSink`]).
//! - [`ApiError`]: the only error type that crosses a subsystem boundary.
//! - [`Orchestrator`]: routed calls back into the daemon (local or peer host).
//! - [`feed`]: what is finished in the projects (`feed.*`).
//! - [`pages`]: what runs and can be looked at in a browser (`pages.*`).
//! - [`improver`]: what belongs to the Improver (settings, findings, posts, orders).
//! - [`insights`]: the usage log contract (events, agent ledger, who caused a request).
//! - [`paths`], [`util`]: storage locations, atomic JSON persistence, ids, clocks.
//! - [`quota_news`]: one message per provider limit, however many hosts hit it.
//! - [`cgroup`]: workload cgroups, so systemd-oomd can kill one workload instead of the daemon.
//!
//! Subsystem crates (`coocoo-agents`, `coocoo-browser`, `coocoo-workspace`) depend only on this
//! crate; `coocoo-core` wires them together.

pub mod bus;
pub mod cgroup;
pub mod error;
pub mod feed;
pub mod improver;
pub mod insights;
pub mod orchestrator;
pub mod pages;
pub mod paths;
pub mod quota_news;
pub mod types;
pub mod util;
pub mod wire;

pub use bus::{ConnSink, Emitter};
pub use error::{ApiError, ApiResult};
pub use feed::*;
pub use improver::*;
pub use orchestrator::Orchestrator;
pub use pages::*;
pub use paths::Paths;
pub use quota_news::QuotaNews;
pub use types::*;
pub use wire::*;

/// Protocol version advertised in `system.hello`; bump on breaking wire changes.
pub const PROTOCOL_VERSION: u32 = 1;
