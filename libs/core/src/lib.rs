//! Shared business capabilities, organized by domain.
//!
//! Authentication coordinates user, organization, and persisted session workflows.
//! HTTP cookie transport and concrete email delivery remain separate work.

pub mod authentication;
pub mod authorization;
pub mod catalog;
pub mod compression;
pub mod facing_models;
pub mod integrated;
pub mod mail;
pub mod organization;
pub mod persistent;
pub mod preference;
pub mod user;

pub mod analytics;
pub mod onboarding;
