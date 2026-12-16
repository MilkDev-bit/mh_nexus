//! Clientes/proveedores y productos de la razón social activa.

use crate::{require, SalesError};
use mh_core::Role;
use mh_db::{Membership, Tx};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewParty {
    pub legal_name: String,
    #[serde(default)]
    pub rfc: Option<String>,
    #[serde(default)]
    pub is_customer: bool,
    #[serde(default)]
    pub is_supplier: bool,
    #[serde(default)]
    pub tax_regime: Option<String>,
    #[serde(default)]
    pub postal_code: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Party {
    pub id: Uuid,
    pub legal_name: String,
    pub rfc: Option<String>,
    pub is_customer: bool,
    pub is_supplier: bool,
}

pub async fn create_party(tx: &mut Tx, m: &Membership, p: NewParty) -> Result<Party, SalesError> {
    let roles: &[Role] = match (p.is_customer, p.is_supplier) {
        (_, true) => &[Role::Purchasing, Role::Sales],
        _ => &[Role::Sales, Role::Billing],
    };
    require(m, roles)?;
    if p.legal_name.trim().is_empty() {
        return Err(SalesError::Invalid("legal_name vacío".into()));
    }
    if let Some(rfc) = &p.rfc {
        if !mh_core::rfc::is_valid_rfc(rfc) {
            return Err(SalesError::Invalid("rfc_invalido".into()));
        }
    }
    Ok(sqlx::query_as::<_, Party>(
        "INSERT INTO mh.parties (company_id, legal_name, rfc, is_customer, is_supplier, tax_regime, postal_code)
         VALUES (mh.current_company_id(), $1, $2, $3, $4, $5, $6)
         RETURNING id, legal_name, rfc::text AS rfc, is_customer, is_supplier",
    )
    .bind(p.legal_name.trim())
    .bind(p.rfc)
    .bind(p.is_customer)
    .bind(p.is_supplier)
    .bind(p.tax_regime)
    .bind(p.postal_code)
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn list_parties(tx: &mut Tx, customers: bool) -> Result<Vec<Party>, SalesError> {
    Ok(sqlx::query_as::<_, Party>(
        "SELECT id, legal_name, rfc::text AS rfc, is_customer, is_supplier FROM mh.parties
         WHERE CASE WHEN $1 THEN is_customer ELSE is_supplier END ORDER BY legal_name",
    )
    .bind(customers)
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProduct {
    pub name: String,
    pub unit: String,
    #[serde(default)]
    pub sku: Option<String>,
    #[serde(default)]
    pub sat_product_key: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Product {
    pub id: Uuid,
    pub sku: Option<String>,
    pub name: String,
    pub unit: String,
}

pub async fn create_product(
    tx: &mut Tx,
    m: &Membership,
    p: NewProduct,
) -> Result<Product, SalesError> {
    require(m, &[Role::Sales, Role::Purchasing])?;
    Ok(sqlx::query_as::<_, Product>(
        "INSERT INTO mh.products (company_id, name, unit, sku, sat_product_key)
         VALUES (mh.current_company_id(), $1, $2, $3, $4) RETURNING id, sku, name, unit",
    )
    .bind(p.name.trim())
    .bind(p.unit.trim())
    .bind(p.sku)
    .bind(p.sat_product_key)
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn list_products(tx: &mut Tx) -> Result<Vec<Product>, SalesError> {
    Ok(
        sqlx::query_as::<_, Product>("SELECT id, sku, name, unit FROM mh.products ORDER BY name")
            .fetch_all(&mut **tx)
            .await?,
    )
}
