//! Facturación de ingresos CFDI 4.0 y cobranza (REP, Pagos 2.0).
//!
//! Crate separado de `mh-sales` según ADR 0002 (invoicing-cfdi es el primer
//! candidato a servicio propio). Reutiliza `SalesError` para que la API
//! traduzca errores igual en todos los módulos.
//!
//! Lo que NO hace todavía (y por qué):
//! * Sellar con el CSD: los certificados no se guardan en MH Nexus.
//! * Timbrar ante un PAC real: requiere contrato y credenciales del PAC.
//!   Mientras tanto existe [`pac::Pac::Simulated`], marcado en cada fila y
//!   en el XML como simulación sin validez fiscal.

pub mod catalogs;
pub mod invoices;
pub mod pac;
pub mod payments;
pub mod xml;

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use mh_core::Role;
use mh_db::Membership;
use mh_sales::SalesError;

/// Crean, timbran y cancelan facturas.
pub const WRITE_ROLES: &[Role] = &[Role::Billing];
/// Registran cobros y emiten REP.
pub const PAYMENT_ROLES: &[Role] = &[Role::Billing, Role::Payments];
/// Consultan facturas y cobranza.
pub const READ_ROLES: &[Role] = &[Role::Billing, Role::Payments, Role::Sales];

pub(crate) fn forbid_unless(m: &Membership, roles: &[Role]) -> Result<(), SalesError> {
    if m.has_any_role(roles) {
        Ok(())
    } else {
        Err(SalesError::Forbidden)
    }
}

/// Hora local del lugar de expedición para `Fecha`/`FechaPago`.
/// Se usa la hora del centro (UTC−6, sin horario de verano desde 2022).
/// Pendiente: zonas con otro huso (Quintana Roo, Sonora, Baja California,
/// franja fronteriza con horario de verano) según el CP de la razón social.
pub fn mx_local(t: DateTime<Utc>) -> NaiveDateTime {
    (t - Duration::hours(6)).naive_utc()
}
