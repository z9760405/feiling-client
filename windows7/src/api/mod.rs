//! API 模組 - 管理 HTTP Client 和 Session 持久化

mod client;
pub(crate) use client::CollectionConfig;
pub mod device_note;
pub mod network_test;
mod session;

pub use client::{ApiClient, CustomerContractStatusResponse, NotificationItem, API_CLIENT};
pub(crate) use session::SessionManager;
