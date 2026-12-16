//! Manejadores por sistema de origen. Cada uno corre dentro de un SAVEPOINT
//! con la empresa de la llave ya fijada (RLS).
//!
//! Regla de negocio (MH, 16-dic-2026): la Explosión de Insumos y la
//! rentabilidad cuentan SOLO compras y gastos registrados en Nexus. Por eso
//! las entregas y devoluciones de material de contrataciones-mh
//! (`inventory.issued` / `inventory.returned`) se guardan en la bandeja como
//! registro y NO generan salidas de almacén ni costo en la obra.

use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub enum Outcome {
    /// Se aplicó; referencia al registro creado.
    Applied(Uuid),
    /// Evento válido que solo se registra (no modifica datos de negocio).
    Ignored,
}

type Sp<'a> = Transaction<'a, Postgres>;

pub async fn dispatch(
    _sp: &mut Sp<'_>,
    source: &str,
    event_type: &str,
    _event_id: &str,
    _data: &Value,
) -> Result<Outcome, String> {
    match (source, event_type) {
        // Solo registro: no cuentan en la Explosión ni en la rentabilidad.
        ("contrataciones-mh", "inventory.issued" | "inventory.returned") => Ok(Outcome::Ignored),
        _ => Ok(Outcome::Ignored),
    }
}
