//! Клиент REST API Яндекс Трекера.
//!
//! Слои:
//! - [`dto`] — структуры ровно как в JSON;
//! - `convert` — перевод в доменные типы `ft-core`;
//! - [`TrackerClient`] — методы API и разбор ошибок;
//! - [`HttpTransport`] — граница с сетью, заменяемая в тестах.
//!
//! Особенности Трекера, которые учтены в коде, собраны в `docs/api-notes.md`.

pub mod auth;
mod client;
mod cloud;
mod convert;
mod credentials;
mod directory;
mod dto;
mod error;
mod organizations;
mod query;
mod transport;
mod ureq_transport;
pub mod write;

pub use auth::{AccessToken, AuthError, OauthClient, OauthConfig, PkceCode};
pub use client::{IssuePage, TrackerClient, EXPAND_DECORATION};
pub use cloud::CloudClient;
pub use credentials::{Credentials, OrgKind, Organization, Token};
pub use directory::DirectoryClient;
pub use error::ApiError;
pub use organizations::FoundOrganization;
pub use query::IssueQuery;
pub use transport::{
    HttpRequest, HttpResponse, HttpTransport, Method, RateLimiter, RequestClass, TransportError,
};
pub use ureq_transport::UreqTransport;
pub use write::{AttachmentUpload, FieldValue, IssuePatch, NewIssue, TrackerWriter, WriteAccess};
