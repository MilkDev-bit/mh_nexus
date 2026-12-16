//! Roles y permisos por empresa. Coinciden con los CHECK de 001_init.sql.

use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Operations,
    Hr,
    Sales,
    Billing,
    Purchasing,
    Payments,
    /// Contabilidad: catálogo, pólizas, periodos y conciliación bancaria.
    Accounting,
    Admin,
}

impl FromStr for Role {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "operations" => Self::Operations,
            "hr" => Self::Hr,
            "sales" => Self::Sales,
            "billing" => Self::Billing,
            "purchasing" => Self::Purchasing,
            "payments" => Self::Payments,
            "accounting" => Self::Accounting,
            "admin" => Self::Admin,
            _ => return Err(()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "CAN_VIEW_PROFITABILITY")]
    ViewProfitability,
    #[serde(rename = "CAN_VIEW_GROUP_CONSOLIDATION")]
    ViewGroupConsolidation,
    #[serde(rename = "CAN_MANAGE_CSD")]
    ManageCsd,
    #[serde(rename = "CAN_AUTHORIZE_PAYMENTS")]
    AuthorizePayments,
}

impl FromStr for Permission {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "CAN_VIEW_PROFITABILITY" => Self::ViewProfitability,
            "CAN_VIEW_GROUP_CONSOLIDATION" => Self::ViewGroupConsolidation,
            "CAN_MANAGE_CSD" => Self::ManageCsd,
            "CAN_AUTHORIZE_PAYMENTS" => Self::AuthorizePayments,
            _ => return Err(()),
        })
    }
}
