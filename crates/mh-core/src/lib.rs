//! Tipos de dominio compartidos por todos los servicios de MH Nexus.
//!
//! Regla: el dinero, las cantidades y los tipos de cambio son `Decimal`.
//! El lint `clippy::float_arithmetic` está en `deny` en todo el workspace.

pub mod ids;
pub mod money;
pub mod rbac;
pub mod rfc;

pub use ids::{CompanyId, UserId};
pub use money::{budget_line_subtotal, parse_amount, round_currency, AmountError};
pub use rbac::{Permission, Role};
