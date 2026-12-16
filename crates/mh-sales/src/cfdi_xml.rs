//! Lectura acotada de un CFDI 4.0 de proveedor con `quick-xml`.
//!
//! Extrae lo necesario para conciliar contra la OC: versión, tipo, UUID del
//! timbre, RFC emisor y receptor, subtotal, descuento, total y moneda.
//! **No** valida sello, certificado ni estatus ante el SAT: eso requiere el
//! servicio de verificación del SAT y queda como `sat_status = pending`.
//! Defensas: tamaño máximo, rechazo de DOCTYPE (sin entidades externas ni
//! XXE: quick-xml no las resuelve) y profundidad máxima.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rust_decimal::Decimal;
use std::str::FromStr;
use uuid::Uuid;

pub const MAX_XML_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplierCfdi {
    pub sat_uuid: Uuid,
    pub issuer_rfc: String,
    pub receiver_rfc: String,
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub total: Decimal,
    pub currency: String,
    pub kind: String,
}

fn attr(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|_| "atributo XML inválido".to_string())?;
        if a.key.local_name().as_ref() == name {
            let v = a
                .unescape_value()
                .map_err(|_| "valor XML inválido".to_string())?;
            return Ok(Some(v.into_owned()));
        }
    }
    Ok(None)
}

fn dec(v: Option<String>, field: &str) -> Result<Decimal, String> {
    let v = v.ok_or_else(|| format!("falta {field}"))?;
    mh_core::parse_amount(&v).map_err(|_| format!("{field} inválido"))
}

pub fn parse(xml: &[u8]) -> Result<SupplierCfdi, String> {
    if xml.len() > MAX_XML_BYTES {
        return Err("XML demasiado grande".into());
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let (mut comprobante, mut emisor, mut receptor, mut uuid) = (None, None, None, None);
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("XML mal formado: {e}"))?;
        match ev {
            Event::DocType(_) => return Err("DOCTYPE no permitido".into()),
            Event::Start(ref e) | Event::Empty(ref e) => {
                if matches!(ev, Event::Start(_)) {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return Err("XML demasiado profundo".into());
                    }
                }
                match e.local_name().as_ref() {
                    b"Comprobante" if comprobante.is_none() => {
                        comprobante = Some((
                            attr(e, b"Version")?,
                            attr(e, b"TipoDeComprobante")?,
                            attr(e, b"SubTotal")?,
                            attr(e, b"Descuento")?,
                            attr(e, b"Total")?,
                            attr(e, b"Moneda")?,
                        ));
                    }
                    b"Emisor" if emisor.is_none() => emisor = attr(e, b"Rfc")?,
                    b"Receptor" if receptor.is_none() => receptor = attr(e, b"Rfc")?,
                    b"TimbreFiscalDigital" if uuid.is_none() => uuid = attr(e, b"UUID")?,
                    _ => {}
                }
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    let (version, kind, subtotal, discount, total, currency) =
        comprobante.ok_or("no es un CFDI (falta Comprobante)")?;
    if version.as_deref() != Some("4.0") {
        return Err("solo se aceptan CFDI 4.0".into());
    }
    let kind = kind.ok_or("falta TipoDeComprobante")?;
    if kind != "I" && kind != "E" {
        return Err("tipo de comprobante no soportado para compras".into());
    }
    let sat_uuid =
        Uuid::from_str(&uuid.ok_or("CFDI sin timbre fiscal")?).map_err(|_| "UUID inválido")?;
    let upper = |s: Option<String>, f: &str| {
        s.map(|v| v.trim().to_uppercase())
            .filter(|v| mh_core::rfc::is_valid_rfc(v))
            .ok_or_else(|| format!("RFC {f} inválido"))
    };
    Ok(SupplierCfdi {
        sat_uuid,
        issuer_rfc: upper(emisor, "emisor")?,
        receiver_rfc: upper(receptor, "receptor")?,
        subtotal: dec(subtotal, "SubTotal")?,
        discount: discount.map_or(Ok(Decimal::ZERO), |d| dec(Some(d), "Descuento"))?,
        total: dec(total, "Total")?,
        currency: currency.unwrap_or_else(|| "MXN".into()),
        kind,
    })
}

#[cfg(test)]
pub(crate) fn sample(
    uuid: &str,
    issuer: &str,
    receiver: &str,
    subtotal: &str,
    total: &str,
) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<cfdi:Comprobante xmlns:cfdi="http://www.sat.gob.mx/cfd/4" xmlns:tfd="http://www.sat.gob.mx/TimbreFiscalDigital"
  Version="4.0" TipoDeComprobante="I" SubTotal="{subtotal}" Total="{total}" Moneda="MXN" Exportacion="01">
  <cfdi:Emisor Rfc="{issuer}" Nombre="PROVEEDOR FICTICIO" RegimenFiscal="601"/>
  <cfdi:Receptor Rfc="{receiver}" Nombre="RECEPTOR" UsoCFDI="G03" DomicilioFiscalReceptor="64000" RegimenFiscalReceptor="601"/>
  <cfdi:Conceptos><cfdi:Concepto ClaveProdServ="30111601" Cantidad="1" Descripcion="Cemento" ValorUnitario="{subtotal}" Importe="{subtotal}" ObjetoImp="02"/></cfdi:Conceptos>
  <cfdi:Complemento><tfd:TimbreFiscalDigital Version="1.1" UUID="{uuid}" FechaTimbrado="2026-12-01T10:00:00"/></cfdi:Complemento>
</cfdi:Comprobante>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    const U: &str = "6F9A1C2B-3D4E-4F50-8A9B-0C1D2E3F4A5B";

    #[test]
    fn parses_basic_cfdi() {
        let x = sample(U, "PFI200101AA1", "MSE150301AB1", "1000.00", "1160.00");
        let c = parse(x.as_bytes()).expect("cfdi");
        assert_eq!(c.issuer_rfc, "PFI200101AA1");
        assert_eq!(c.receiver_rfc, "MSE150301AB1");
        assert_eq!(c.subtotal, dec!(1000.00));
        assert_eq!(c.total, dec!(1160.00));
        assert_eq!(c.sat_uuid.to_string().to_uppercase(), U);
    }

    #[test]
    fn rejects_doctype_and_xxe() {
        let x = format!(
            "<?xml version=\"1.0\"?><!DOCTYPE r [<!ENTITY x SYSTEM \"file:///etc/passwd\">]>{}",
            sample(U, "PFI200101AA1", "MSE150301AB1", "1", "1")
                .split_once("?>")
                .map(|p| p.1)
                .unwrap_or("")
        );
        assert_eq!(parse(x.as_bytes()), Err("DOCTYPE no permitido".into()));
    }

    #[test]
    fn rejects_non_40_untimbrado_and_garbage() {
        let v33 = sample(U, "PFI200101AA1", "MSE150301AB1", "1", "1")
            .replace("Version=\"4.0\"", "Version=\"3.3\"");
        assert!(parse(v33.as_bytes()).is_err());
        let no_tfd = sample(U, "PFI200101AA1", "MSE150301AB1", "1", "1")
            .replace("TimbreFiscalDigital", "Otro");
        assert!(parse(no_tfd.as_bytes()).is_err());
        assert!(parse(b"<a><b></a>").is_err());
        let sci = sample(U, "PFI200101AA1", "MSE150301AB1", "1e3", "1");
        assert!(parse(sci.as_bytes()).is_err());
    }
}
