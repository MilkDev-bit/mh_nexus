//! Catálogo de cuentas.

use crate::{require, AccountingError};
use mh_core::CompanyId;
use mh_db::{Membership, Tx};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Account {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub nature: String,
    pub sat_code: Option<String>,
    pub parent_id: Option<Uuid>,
    pub postable: bool,
    pub active: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    pub code: String,
    pub name: String,
    pub nature: String,
    pub sat_code: Option<String>,
    pub parent_code: Option<String>,
    #[serde(default = "yes")]
    pub postable: bool,
}

fn yes() -> bool {
    true
}

/// Catálogo base (PROPUESTA: revisar con el contador de cada razón social).
/// (código, nombre, naturaleza, código agrupador SAT, padre, de detalle)
pub type BaseAccount = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    bool,
);
pub const BASE_CHART: &[BaseAccount] = &[
    ("100", "Activo", "D", None, None, false),
    ("102", "Bancos", "D", None, Some("100"), false),
    (
        "102-01",
        "Bancos nacionales",
        "D",
        Some("102.01"),
        Some("102"),
        true,
    ),
    ("105", "Clientes", "D", None, Some("100"), false),
    (
        "105-01",
        "Clientes nacionales",
        "D",
        Some("105.01"),
        Some("105"),
        true,
    ),
    (
        "115-01",
        "Inventario",
        "D",
        Some("115.01"),
        Some("100"),
        true,
    ),
    (
        "118-01",
        "IVA acreditable pagado",
        "D",
        Some("118.01"),
        Some("100"),
        true,
    ),
    (
        "119-01",
        "IVA pendiente de pago",
        "D",
        Some("119.01"),
        Some("100"),
        true,
    ),
    ("200", "Pasivo", "A", None, None, false),
    (
        "201-01",
        "Proveedores nacionales",
        "A",
        Some("201.01"),
        Some("200"),
        true,
    ),
    (
        "208-01",
        "IVA trasladado cobrado",
        "A",
        Some("208.01"),
        Some("200"),
        true,
    ),
    (
        "209-01",
        "IVA trasladado no cobrado",
        "A",
        Some("209.01"),
        Some("200"),
        true,
    ),
    ("300", "Capital", "A", None, None, false),
    (
        "301-01",
        "Capital social",
        "A",
        Some("301.01"),
        Some("300"),
        true,
    ),
    ("400", "Ingresos", "A", None, None, false),
    (
        "401-01",
        "Ventas y/o servicios gravados a la tasa general",
        "A",
        Some("401.01"),
        Some("400"),
        true,
    ),
    ("500", "Costos", "D", None, None, false),
    (
        "501-01",
        "Costo de venta",
        "D",
        Some("501.01"),
        Some("500"),
        true,
    ),
    ("600", "Gastos", "D", None, None, false),
    (
        "601-84",
        "Otros gastos generales",
        "D",
        Some("601.84"),
        Some("600"),
        true,
    ),
    (
        "700",
        "Resultado integral de financiamiento",
        "D",
        None,
        None,
        false,
    ),
    (
        "701-10",
        "Comisiones bancarias",
        "D",
        Some("701.10"),
        Some("700"),
        true,
    ),
];

pub async fn list(tx: &mut Tx, m: &Membership) -> Result<Vec<Account>, AccountingError> {
    require(m)?;
    Ok(sqlx::query_as(
        "SELECT id, code, name, nature::text AS nature, sat_code, parent_id, postable, active \
         FROM mh.accounts ORDER BY code",
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn create(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
    a: NewAccount,
) -> Result<Account, AccountingError> {
    require(m)?;
    if a.nature != "D" && a.nature != "A" {
        return Err(AccountingError::Invalid("naturaleza D o A".into()));
    }
    let parent: Option<Uuid> = match &a.parent_code {
        Some(code) => Some(
            sqlx::query_as::<_, (Uuid, bool)>(
                "SELECT id, postable FROM mh.accounts WHERE code = $1",
            )
            .bind(code)
            .fetch_optional(&mut **tx)
            .await?
            .map(|(id, postable)| {
                if postable {
                    Err(AccountingError::Invalid(
                        "la cuenta padre debe ser de acumulación".into(),
                    ))
                } else {
                    Ok(id)
                }
            })
            .ok_or_else(|| AccountingError::Invalid("no existe la cuenta padre".into()))??,
        ),
        None => None,
    };
    Ok(sqlx::query_as(
        "INSERT INTO mh.accounts (company_id, code, name, nature, sat_code, parent_id, postable) \
         VALUES ($1, $2, btrim($3), $4, $5, $6, $7) \
         RETURNING id, code, name, nature::text AS nature, sat_code, parent_id, postable, active",
    )
    .bind(company.0)
    .bind(a.code.trim())
    .bind(&a.name)
    .bind(&a.nature)
    .bind(
        a.sat_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    )
    .bind(parent)
    .bind(a.postable)
    .fetch_one(&mut **tx)
    .await?)
}

/// Carga el catálogo base si la empresa aún no tiene cuentas.
pub async fn load_base(
    tx: &mut Tx,
    company: CompanyId,
    m: &Membership,
) -> Result<usize, AccountingError> {
    require(m)?;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.accounts")
        .fetch_one(&mut **tx)
        .await?;
    if n > 0 {
        return Err(AccountingError::Conflict(
            "la razón social ya tiene catálogo".into(),
        ));
    }
    for (code, name, nature, sat, parent, postable) in BASE_CHART {
        create(
            tx,
            company,
            m,
            NewAccount {
                code: (*code).into(),
                name: (*name).into(),
                nature: (*nature).into(),
                sat_code: sat.map(Into::into),
                parent_code: parent.map(Into::into),
                postable: *postable,
            },
        )
        .await?;
    }
    Ok(BASE_CHART.len())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountPatch {
    pub name: Option<String>,
    pub active: Option<bool>,
}

pub async fn update(
    tx: &mut Tx,
    m: &Membership,
    id: Uuid,
    p: AccountPatch,
) -> Result<Account, AccountingError> {
    require(m)?;
    sqlx::query_as(
        "UPDATE mh.accounts SET name = coalesce(btrim($2), name), active = coalesce($3, active) \
         WHERE id = $1 \
         RETURNING id, code, name, nature::text AS nature, sat_code, parent_id, postable, active",
    )
    .bind(id)
    .bind(p.name)
    .bind(p.active)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(AccountingError::NotFound)
}
