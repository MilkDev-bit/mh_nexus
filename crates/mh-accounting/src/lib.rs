//! Contabilidad y bancos.
//!
//! * Catálogo de cuentas con código agrupador SAT, periodos mensuales y
//!   pólizas en partida doble. Las reglas duras (cuadre, periodo abierto,
//!   inmutabilidad de lo contabilizado) viven en `012_accounting.sql`.
//! * Bancos: importación de estados de cuenta (CSV) sin duplicados y
//!   conciliación renglón contra renglón.
//!
//! Lo que NO hace todavía: XML de contabilidad electrónica (catálogo,
//! balanza, pólizas) ni pólizas automáticas desde facturas, compras y cobros.

pub mod banks;
pub mod chart;
pub mod entries;
pub mod periods;
pub mod reports;

use mh_core::Role;
use mh_db::Membership;
pub use mh_sales::SalesError as AccountingError;

/// Contabilidad y admin. (La política RLS exige lo mismo.)
pub const ROLES: &[Role] = &[Role::Accounting];

pub(crate) fn require(m: &Membership) -> Result<(), AccountingError> {
    if m.has_any_role(ROLES) {
        Ok(())
    } else {
        Err(AccountingError::Forbidden)
    }
}
