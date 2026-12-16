//! Paquete de migración `mh-odoo-v1`.
//!
//! Lo produce `tools/odoo_export.py` leyendo Odoo por XML-RPC (o a mano
//! desde exportaciones CSV). El script resuelve los campos de Odoo Studio y
//! entrega una forma estable: este módulo solo valida esa forma.
//! Importes y cantidades como cadenas decimales (nunca flotantes).

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::str::FromStr;

pub const FORMAT: &str = "mh-odoo-v1";
pub const MAX_PACKAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_RECORDS: usize = 50_000;
pub const MAX_LINES: usize = 2_000;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub format: String,
    /// RFC de la razón social en Odoo: debe ser el de la empresa activa.
    pub company_vat: String,
    pub exported_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub partners: Vec<Partner>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub sale_orders: Vec<SaleOrder>,
    #[serde(default)]
    pub invoices: Vec<Invoice>,
    #[serde(default)]
    pub expenses: Vec<Expense>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Partner {
    pub odoo_id: i64,
    pub name: String,
    pub vat: Option<String>,
    pub fiscal_regime: Option<String>,
    pub zip: Option<String>,
    #[serde(default)]
    pub customer: bool,
    #[serde(default)]
    pub supplier: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetLine {
    pub sequence: Option<i32>,
    pub description: String,
    pub unit: Option<String>,
    pub quantity: String,
    pub unit_cost: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub odoo_id: i64,
    pub name: String,
    /// Nombre de la etapa en Odoo (p. ej. "WM Activas").
    pub stage: Option<String>,
    #[serde(default = "yes")]
    pub active: bool,
    pub sale_order_odoo_id: Option<i64>,
    #[serde(default)]
    pub lines: Vec<BudgetLine>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OrderLine {
    pub description: String,
    pub unit: Option<String>,
    pub quantity: String,
    pub unit_price: String,
    /// "0", "0.08" o "0.16".
    pub tax_rate: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SaleOrder {
    pub odoo_id: i64,
    /// Folio de Odoo (S00xxx); se conserva.
    pub name: String,
    pub partner_odoo_id: i64,
    /// draft | sent | sale | done | cancel
    pub state: String,
    pub date: Option<NaiveDate>,
    pub currency: String,
    pub client_order_ref: Option<String>,
    /// x_studio_nombre_del_proyectoobra
    pub project_name: Option<String>,
    /// x_studio_proyecto
    pub project_odoo_id: Option<i64>,
    #[serde(default)]
    pub lines: Vec<OrderLine>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Invoice {
    pub odoo_id: i64,
    pub name: String,
    pub move_type: String,
    pub state: String,
    pub partner_odoo_id: i64,
    pub invoice_date: NaiveDate,
    pub currency: String,
    pub amount_untaxed: String,
    pub amount_tax: String,
    pub amount_total: String,
    pub amount_residual: String,
    pub payment_state: String,
    pub cfdi_uuid: Option<String>,
    pub cfdi_usage: Option<String>,
    /// Origen (normalmente el folio de la orden de venta).
    pub invoice_origin: Option<String>,
    pub project_odoo_id: Option<i64>,
    pub project_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expense {
    pub odoo_id: i64,
    pub name: String,
    pub date: NaiveDate,
    pub employee: Option<String>,
    pub total_amount: String,
    pub currency: String,
    pub state: String,
    pub project_odoo_id: Option<i64>,
    pub project_name: Option<String>,
}

/// Importe no negativo con hasta 2 decimales (cantidades: hasta 6).
pub fn money(s: &str, scale: u32) -> Result<Decimal, String> {
    let d = mh_core::parse_amount(s).map_err(|_| format!("importe inválido: {s}"))?;
    if d.is_sign_negative() || d.scale() > scale {
        return Err(format!("importe inválido: {s}"));
    }
    Ok(d)
}

pub fn tax_rate(s: &str) -> Result<Decimal, String> {
    let d = Decimal::from_str(s.trim()).map_err(|_| format!("tasa inválida: {s}"))?;
    let d = d.normalize();
    for ok in ["0", "0.08", "0.16"] {
        if d == Decimal::from_str(ok).unwrap_or_default() {
            return Ok(d);
        }
    }
    Err(format!("tasa de IVA no soportada: {s}"))
}

/// Folio S00xxx de una referencia libre (p. ej. `invoice_origin`).
pub fn find_order_folio(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'S' && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            let end = i + 1 + digits;
            if digits >= 5 && (end == b.len() || !b[end].is_ascii_alphanumeric()) {
                return Some(s[i..end].to_string());
            }
        }
        i += 1;
    }
    None
}

/// Validación estructural. Los problemas por registro se calculan al
/// preparar; aquí solo lo que hace inutilizable el paquete completo.
pub fn validate(p: &Package) -> Result<(), String> {
    if p.format != FORMAT {
        return Err(format!("formato no soportado (se espera {FORMAT})"));
    }
    let total = p.partners.len()
        + p.projects.len()
        + p.sale_orders.len()
        + p.invoices.len()
        + p.expenses.len();
    if total == 0 {
        return Err("el paquete está vacío".into());
    }
    if total > MAX_RECORDS {
        return Err(format!("máximo {MAX_RECORDS} registros por paquete"));
    }
    fn unique<I: Iterator<Item = i64>>(it: I, what: &str) -> Result<(), String> {
        let mut seen = HashSet::new();
        for id in it {
            if id <= 0 || !seen.insert(id) {
                return Err(format!("{what}: id de Odoo repetido o inválido ({id})"));
            }
        }
        Ok(())
    }
    unique(p.partners.iter().map(|x| x.odoo_id), "contactos")?;
    unique(p.projects.iter().map(|x| x.odoo_id), "proyectos")?;
    unique(p.sale_orders.iter().map(|x| x.odoo_id), "órdenes")?;
    unique(p.invoices.iter().map(|x| x.odoo_id), "facturas")?;
    unique(p.expenses.iter().map(|x| x.odoo_id), "gastos")?;
    if p.projects.iter().any(|x| x.lines.len() > MAX_LINES)
        || p.sale_orders.iter().any(|x| x.lines.len() > MAX_LINES)
    {
        return Err(format!("máximo {MAX_LINES} partidas por documento"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_order_folio_in_free_text() {
        assert_eq!(find_order_folio("S00123").as_deref(), Some("S00123"));
        assert_eq!(
            find_order_folio("Pedido S00045, anticipo").as_deref(),
            Some("S00045")
        );
        assert_eq!(find_order_folio("XS00045"), None);
        assert_eq!(find_order_folio("S0012"), None);
        assert_eq!(find_order_folio("S00123A"), None);
        assert_eq!(find_order_folio(""), None);
    }

    #[test]
    fn tax_rates_and_amounts() {
        assert!(tax_rate("0.16").is_ok());
        assert!(tax_rate("0.160000").is_ok());
        assert!(tax_rate("0.0").is_ok());
        assert!(tax_rate("0.1").is_err());
        assert!(money("12.50", 2).is_ok());
        assert!(money("-1", 2).is_err());
        assert!(money("1e3", 2).is_err());
        assert!(money("1.234", 2).is_err());
    }

    #[test]
    fn rejects_bad_packages() {
        let mut p: Package = serde_json::from_str(
            r#"{"format":"mh-odoo-v1","company_vat":"MSE150301AB1","exported_at":null,
               "partners":[{"odoo_id":1,"name":"A","vat":null,"fiscal_regime":null,"zip":null}]}"#,
        )
        .expect("json");
        assert!(validate(&p).is_ok());
        p.partners.push(p.partners[0].clone());
        assert!(validate(&p).is_err());
        p.partners.clear();
        assert!(validate(&p).is_err());
        assert!(serde_json::from_str::<Package>(
            r#"{"format":"mh-odoo-v1","company_vat":"X","exported_at":null,"otro":1}"#
        )
        .is_err());
    }
}
