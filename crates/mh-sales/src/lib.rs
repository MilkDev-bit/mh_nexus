//! Ventas y Explosión de Insumos: casos de uso con permisos por rol.
//!
//! Cada función recibe la transacción de [`mh_db::begin_company_tx`] (RLS
//! ya limita a la razón social activa) y la membresía del usuario. Los
//! permisos se verifican aquí, no en el transporte, para que valgan igual
//! desde HTTP, workers o pruebas.

pub mod catalog;
pub mod cfdi_xml;
pub mod error;
pub mod orders;
pub mod profitability;
pub mod projects;
pub mod purchases;
pub mod rich_text;

pub use error::SalesError;

use mh_core::Role;
use mh_db::Membership;

pub(crate) fn require(m: &Membership, roles: &[Role]) -> Result<(), SalesError> {
    if m.has_any_role(roles) {
        Ok(())
    } else {
        Err(SalesError::Forbidden)
    }
}
