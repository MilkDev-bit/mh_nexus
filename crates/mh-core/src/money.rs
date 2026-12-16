//! Importes y cantidades decimales. Se transportan como cadenas en JSON.

use rust_decimal::Decimal;
use std::str::FromStr;

/// Escala máxima aceptada en importes y cantidades (coincide con `numeric(20,6)`).
pub const MAX_SCALE: u32 = 6;
/// Límite absoluto (coincide con el dominio `mh.money_amount`).
pub const MAX_ABS: i64 = 100_000_000_000_000; // 1e14

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AmountError {
    #[error("importe no es un decimal válido")]
    Invalid,
    #[error("importe excede {MAX_SCALE} decimales")]
    Scale,
    #[error("importe fuera de rango")]
    Range,
}

/// Convierte una cadena a `Decimal` validando formato, escala y rango.
/// No acepta notación científica, NaN ni infinitos.
pub fn parse_amount(s: &str) -> Result<Decimal, AmountError> {
    let s = s.trim();
    let valid = !s.is_empty()
        && s.chars()
            .enumerate()
            .all(|(i, c)| c.is_ascii_digit() || c == '.' || (i == 0 && c == '-'));
    if !valid {
        return Err(AmountError::Invalid);
    }
    let d = Decimal::from_str(s).map_err(|_| AmountError::Invalid)?;
    if d.scale() > MAX_SCALE {
        return Err(AmountError::Scale);
    }
    if d.abs() >= Decimal::from(MAX_ABS) {
        return Err(AmountError::Range);
    }
    Ok(d)
}

/// Subtotal de una línea de Explosión de Insumos: `quantity * unit_cost`.
/// Mismo cálculo que la columna generada en PostgreSQL (sin redondeo).
pub fn budget_line_subtotal(quantity: Decimal, unit_cost: Decimal) -> Decimal {
    quantity * unit_cost
}

/// Redondeo a 2 decimales para presentación MXN/USD (mitad hacia arriba,
/// como el redondeo aritmético usado por el SAT en importes).
pub fn round_currency(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
}

/// Deserializa un importe **solo desde cadena** (rechaza números JSON para
/// evitar pérdidas por flotante en el cliente) y valida escala y rango.
pub mod serde_amount {
    use super::parse_amount;
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let s = String::deserialize(d)?;
        parse_amount(&s).map_err(serde::de::Error::custom)
    }

    pub mod option {
        use super::*;
        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
            match Option::<String>::deserialize(d)? {
                None => Ok(None),
                Some(s) => parse_amount(&s).map(Some).map_err(serde::de::Error::custom),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn parses_plain_decimals() {
        assert_eq!(parse_amount("1234.50"), Ok(dec!(1234.50)));
        assert_eq!(parse_amount("-0.000001"), Ok(dec!(-0.000001)));
    }

    #[test]
    fn rejects_floats_tricks() {
        for bad in ["1e3", "NaN", "inf", "", "1,000.00", "0x10", " - 1"] {
            assert_eq!(parse_amount(bad), Err(AmountError::Invalid), "{bad}");
        }
        assert_eq!(parse_amount("1.0000001"), Err(AmountError::Scale));
        assert_eq!(parse_amount("100000000000000"), Err(AmountError::Range));
    }

    #[test]
    fn subtotal_is_exact() {
        // 0.1 * 3 en float daría 0.30000000000000004
        assert_eq!(budget_line_subtotal(dec!(3), dec!(0.1)), dec!(0.3));
        assert_eq!(
            budget_line_subtotal(dec!(12.5), dec!(184.32)),
            dec!(2304.000)
        );
    }

    #[test]
    fn rounding_half_up() {
        assert_eq!(round_currency(dec!(2.345)), dec!(2.35));
        assert_eq!(round_currency(dec!(-2.345)), dec!(-2.35));
        assert_eq!(round_currency(dec!(2.344)), dec!(2.34));
    }

    #[test]
    fn deserializer_rejects_json_numbers() {
        #[derive(serde::Deserialize)]
        struct T {
            #[serde(deserialize_with = "serde_amount::deserialize")]
            v: Decimal,
        }
        let ok = serde_json::from_str::<T>(r#"{"v":"10.50"}"#).map(|t| t.v);
        assert_eq!(ok.ok(), Some(dec!(10.50)));
        assert!(serde_json::from_str::<T>(r#"{"v":10.5}"#).is_err());
        assert!(serde_json::from_str::<T>(r#"{"v":"1e2"}"#).is_err());
    }

    #[test]
    fn decimals_serialize_as_strings() {
        let json = serde_json::to_string(&dec!(1500.25)).unwrap_or_default();
        assert_eq!(json, "\"1500.25\"");
    }
}
