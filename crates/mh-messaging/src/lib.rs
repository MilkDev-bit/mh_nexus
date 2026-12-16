//! Mensajería interna por razón social.
//!
//! * Los datos viven en Postgres bajo RLS: solo los integrantes de una
//!   conversación la leen o escriben (`011_messaging.sql`).
//! * El tiempo real ([`hub`]) solo avisa "hay algo nuevo en la conversación X";
//!   el cliente vuelve a pedir los mensajes por HTTP, donde aplica RLS. Así un
//!   aviso nunca lleva contenido.

pub mod error;
pub mod hub;
pub mod store;

pub use error::MessagingError;
