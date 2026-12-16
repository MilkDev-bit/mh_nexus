//! Lectura de un CFDI 4.0 de nómina (complemento Nómina 1.2), el que
//! timbra CONTPAQi Nóminas (o cualquier otro sistema de nómina).
//!
//! Rechaza lo que no se puede importar (no es CFDI 4.0 tipo N, sin timbre,
//! sin complemento 1.2, moneda distinta de MXN). Las diferencias de sumas
//! internas NO rechazan: se guardan como `issues` para revisarlas.
//! No valida sello ni estatus ante el SAT.
//! Defensas: tamaño máximo, sin DOCTYPE (sin XXE), profundidad máxima y
//! máximo de conceptos.

use chrono::NaiveDate;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use rust_decimal::Decimal;
use std::str::FromStr;
use uuid::Uuid;

pub const MAX_XML_BYTES: usize = 512 * 1024;
const MAX_DEPTH: usize = 32;
pub const MAX_LINES: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConceptLine {
    /// P = percepción, D = deducción, O = otro pago.
    pub kind: char,
    pub sat_type: String,
    pub code: String,
    pub concept: String,
    pub taxed: Decimal,
    pub exempt: Decimal,
    pub amount: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayrollCfdi {
    pub sat_uuid: Uuid,
    pub issuer_rfc: String,
    pub employee_rfc: String,
    pub employee_name: String,
    pub curp: Option<String>,
    pub employee_number: Option<String>,
    pub nss: Option<String>,
    pub department: Option<String>,
    pub position: Option<String>,
    pub daily_salary: Option<Decimal>,
    pub payroll_type: char,
    pub payment_date: NaiveDate,
    pub period_start: NaiveDate,
    pub period_end: NaiveDate,
    pub days_paid: Decimal,
    pub perceptions: Decimal,
    pub deductions: Decimal,
    pub other_payments: Decimal,
    pub isr_withheld: Decimal,
    pub imss_withheld: Decimal,
    pub net: Decimal,
    pub lines: Vec<ConceptLine>,
    pub issues: Vec<String>,
}

fn attr(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|_| "atributo XML inválido".to_string())?;
        if a.key.local_name().as_ref() == name {
            let v = a
                .unescape_value()
                .map_err(|_| "valor XML inválido".to_string())?;
            let v = v.trim().to_string();
            return Ok(if v.is_empty() { None } else { Some(v) });
        }
    }
    Ok(None)
}

fn amount(v: Option<&String>, field: &str) -> Result<Decimal, String> {
    match v {
        None => Ok(Decimal::ZERO),
        Some(s) => {
            let d = mh_core::parse_amount(s).map_err(|_| format!("{field} inválido"))?;
            if d.is_sign_negative() || d.scale() > 2 {
                return Err(format!("{field} inválido"));
            }
            Ok(d)
        }
    }
}

fn date(v: Option<&String>, field: &str) -> Result<NaiveDate, String> {
    let s = v.ok_or_else(|| format!("falta {field}"))?;
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("{field} inválida"))
}

fn text(v: Option<String>, max: usize) -> Option<String> {
    v.map(|s| s.chars().take(max).collect())
}

#[derive(Default)]
struct Raw {
    comprobante: Option<Vec<Option<String>>>,
    issuer_rfc: Option<String>,
    receiver: Option<(Option<String>, Option<String>)>,
    nomina: Option<Vec<Option<String>>>,
    nomina_count: usize,
    nomina_receptor: Option<Vec<Option<String>>>,
    total_taxes_withheld: Option<String>,
    uuid: Option<String>,
    lines: Vec<(char, Vec<Option<String>>)>,
}

fn read(xml: &[u8]) -> Result<Raw, String> {
    if xml.len() > MAX_XML_BYTES {
        return Err("XML demasiado grande".into());
    }
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    // Profundidad en la que abrió el complemento de nómina (para distinguir
    // cfdi:Emisor/Receptor de nomina12:Emisor/Receptor).
    let mut in_nomina: Option<usize> = None;
    let mut r = Raw::default();
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("XML mal formado: {e}"))?;
        match ev {
            Event::DocType(_) => return Err("DOCTYPE no permitido".into()),
            Event::Start(ref e) | Event::Empty(ref e) => {
                let is_start = matches!(ev, Event::Start(_));
                if is_start {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return Err("XML demasiado profundo".into());
                    }
                }
                let name = e.local_name();
                match (name.as_ref(), in_nomina.is_some()) {
                    (b"Comprobante", false) if r.comprobante.is_none() => {
                        r.comprobante = Some(vec![
                            attr(e, b"Version")?,
                            attr(e, b"TipoDeComprobante")?,
                            attr(e, b"SubTotal")?,
                            attr(e, b"Descuento")?,
                            attr(e, b"Total")?,
                            attr(e, b"Moneda")?,
                        ]);
                    }
                    (b"Emisor", false) if r.issuer_rfc.is_none() => {
                        r.issuer_rfc = attr(e, b"Rfc")?;
                    }
                    (b"Receptor", false) if r.receiver.is_none() => {
                        r.receiver = Some((attr(e, b"Rfc")?, attr(e, b"Nombre")?));
                    }
                    (b"Nomina", false) => {
                        r.nomina_count += 1;
                        if r.nomina.is_none() {
                            r.nomina = Some(vec![
                                attr(e, b"Version")?,
                                attr(e, b"TipoNomina")?,
                                attr(e, b"FechaPago")?,
                                attr(e, b"FechaInicialPago")?,
                                attr(e, b"FechaFinalPago")?,
                                attr(e, b"NumDiasPagados")?,
                                attr(e, b"TotalPercepciones")?,
                                attr(e, b"TotalDeducciones")?,
                                attr(e, b"TotalOtrosPagos")?,
                            ]);
                        }
                        if is_start {
                            in_nomina = Some(depth);
                        }
                    }
                    (b"Receptor", true) if r.nomina_receptor.is_none() => {
                        r.nomina_receptor = Some(vec![
                            attr(e, b"Curp")?,
                            attr(e, b"NumEmpleado")?,
                            attr(e, b"NumSeguridadSocial")?,
                            attr(e, b"Departamento")?,
                            attr(e, b"Puesto")?,
                            attr(e, b"SalarioDiarioIntegrado")?,
                        ]);
                    }
                    (b"Deducciones", true) => {
                        r.total_taxes_withheld = attr(e, b"TotalImpuestosRetenidos")?;
                    }
                    (b"Percepcion", true) => r.lines.push((
                        'P',
                        vec![
                            attr(e, b"TipoPercepcion")?,
                            attr(e, b"Clave")?,
                            attr(e, b"Concepto")?,
                            attr(e, b"ImporteGravado")?,
                            attr(e, b"ImporteExento")?,
                        ],
                    )),
                    (b"Deduccion", true) => r.lines.push((
                        'D',
                        vec![
                            attr(e, b"TipoDeduccion")?,
                            attr(e, b"Clave")?,
                            attr(e, b"Concepto")?,
                            attr(e, b"Importe")?,
                        ],
                    )),
                    (b"OtroPago", true) => r.lines.push((
                        'O',
                        vec![
                            attr(e, b"TipoOtroPago")?,
                            attr(e, b"Clave")?,
                            attr(e, b"Concepto")?,
                            attr(e, b"Importe")?,
                        ],
                    )),
                    (b"TimbreFiscalDigital", false) if r.uuid.is_none() => {
                        r.uuid = attr(e, b"UUID")?;
                    }
                    _ => {}
                }
                if r.lines.len() > MAX_LINES {
                    return Err("demasiados conceptos".into());
                }
            }
            Event::End(ref e) => {
                if e.local_name().as_ref() == b"Nomina" && in_nomina == Some(depth) {
                    in_nomina = None;
                }
                depth = depth.saturating_sub(1);
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(r)
}

pub fn parse(xml: &[u8]) -> Result<PayrollCfdi, String> {
    let r = read(xml)?;
    let c = r.comprobante.ok_or("no es un CFDI (falta Comprobante)")?;
    if c[0].as_deref() != Some("4.0") {
        return Err("solo se aceptan CFDI 4.0".into());
    }
    if c[1].as_deref() != Some("N") {
        return Err("no es un CFDI de nómina (TipoDeComprobante debe ser N)".into());
    }
    if c[5].as_deref().unwrap_or("MXN") != "MXN" {
        return Err("solo se acepta nómina en MXN".into());
    }
    let n = r.nomina.ok_or("falta el complemento de nómina")?;
    if n[0].as_deref() != Some("1.2") {
        return Err("solo se acepta el complemento Nómina 1.2".into());
    }
    if r.nomina_count > 1 {
        return Err("CFDI con más de un complemento de nómina: no soportado".into());
    }
    let sat_uuid = Uuid::from_str(r.uuid.as_deref().ok_or("CFDI sin timbre fiscal")?)
        .map_err(|_| "UUID inválido")?;
    let rfc = |s: Option<String>, f: &str| {
        s.map(|v| v.to_uppercase())
            .filter(|v| mh_core::rfc::is_valid_rfc(v))
            .ok_or_else(|| format!("RFC {f} inválido"))
    };
    let issuer_rfc = rfc(r.issuer_rfc, "emisor")?;
    let (recv_rfc, recv_name) = r.receiver.ok_or("falta Receptor")?;
    let employee_rfc = rfc(recv_rfc, "del trabajador")?;
    if employee_rfc.len() != 13 {
        return Err("el RFC del trabajador debe ser de persona física".into());
    }
    let employee_name = text(recv_name, 254).ok_or("falta el nombre del trabajador")?;
    let payroll_type = match n[1].as_deref() {
        Some("O") => 'O',
        Some("E") => 'E',
        _ => return Err("TipoNomina inválido".into()),
    };
    let payment_date = date(n[2].as_ref(), "FechaPago")?;
    let period_start = date(n[3].as_ref(), "FechaInicialPago")?;
    let period_end = date(n[4].as_ref(), "FechaFinalPago")?;
    if period_start > period_end {
        return Err("el periodo de pago está invertido".into());
    }
    let days_paid = n[5]
        .as_deref()
        .and_then(|s| Decimal::from_str(s).ok())
        .filter(|d| !d.is_sign_negative() && d.scale() <= 3 && *d < Decimal::from(10_000))
        .ok_or("NumDiasPagados inválido")?;
    let perceptions = amount(n[6].as_ref(), "TotalPercepciones")?;
    let deductions = amount(n[7].as_ref(), "TotalDeducciones")?;
    let other_payments = amount(n[8].as_ref(), "TotalOtrosPagos")?;
    let net = amount(c[4].as_ref(), "Total")?;

    let recv = r.nomina_receptor.unwrap_or_else(|| vec![None; 6]);
    let curp = recv[0].clone().map(|s| s.to_uppercase());
    let daily_salary = match recv[5].as_ref() {
        None => None,
        Some(_) => Some(amount(recv[5].as_ref(), "SalarioDiarioIntegrado")?),
    };

    let mut lines = Vec::with_capacity(r.lines.len());
    for (kind, v) in r.lines {
        let sat_type = v[0]
            .clone()
            .filter(|t| t.len() == 3 && t.bytes().all(|b| b.is_ascii_digit()))
            .ok_or("tipo de concepto SAT inválido")?;
        let code = text(v[1].clone(), 15).ok_or("concepto sin clave")?;
        let concept = text(v[2].clone(), 100).ok_or("concepto sin descripción")?;
        let (taxed, exempt, amt) = if kind == 'P' {
            let t = amount(v[3].as_ref(), "ImporteGravado")?;
            let e = amount(v[4].as_ref(), "ImporteExento")?;
            (t, e, t + e)
        } else {
            (
                Decimal::ZERO,
                Decimal::ZERO,
                amount(v[3].as_ref(), "Importe")?,
            )
        };
        lines.push(ConceptLine {
            kind,
            sat_type,
            code,
            concept,
            taxed,
            exempt,
            amount: amt,
        });
    }

    let sum = |k: char| -> Decimal { lines.iter().filter(|l| l.kind == k).map(|l| l.amount).sum() };
    let sum_type = |t: &str| -> Decimal {
        lines
            .iter()
            .filter(|l| l.kind == 'D' && l.sat_type == t)
            .map(|l| l.amount)
            .sum()
    };
    // Catálogo c_TipoDeduccion: 001 = Seguridad social, 002 = ISR.
    let imss_withheld = sum_type("001");
    let isr_withheld = sum_type("002");

    let mut issues = Vec::new();
    let mut check = |cond: bool, msg: String| {
        if !cond {
            issues.push(msg);
        }
    };
    check(
        sum('P') == perceptions,
        format!(
            "percepciones: conceptos suman {} y el total dice {perceptions}",
            sum('P')
        ),
    );
    check(
        sum('D') == deductions,
        format!(
            "deducciones: conceptos suman {} y el total dice {deductions}",
            sum('D')
        ),
    );
    check(
        sum('O') == other_payments,
        format!(
            "otros pagos: conceptos suman {} y el total dice {other_payments}",
            sum('O')
        ),
    );
    let expected_net = perceptions + other_payments - deductions;
    check(
        net == expected_net,
        format!(
            "neto: el CFDI dice {net} y percepciones + otros pagos - deducciones = {expected_net}"
        ),
    );
    if let Some(t) = r.total_taxes_withheld.as_ref() {
        let t = amount(Some(t), "TotalImpuestosRetenidos")?;
        check(
            t == isr_withheld,
            format!(
                "ISR: TotalImpuestosRetenidos dice {t} y los conceptos 002 suman {isr_withheld}"
            ),
        );
    }
    let subtotal = amount(c[2].as_ref(), "SubTotal")?;
    let discount = amount(c[3].as_ref(), "Descuento")?;
    check(
        subtotal == perceptions + other_payments,
        format!("SubTotal {subtotal} no es percepciones + otros pagos"),
    );
    check(
        discount == deductions,
        format!("Descuento {discount} no es igual a deducciones"),
    );
    if isr_withheld + imss_withheld > deductions {
        return Err("ISR + IMSS exceden el total de deducciones".into());
    }

    Ok(PayrollCfdi {
        sat_uuid,
        issuer_rfc,
        employee_rfc,
        employee_name,
        curp: curp.filter(|c| c.len() == 18),
        employee_number: text(recv[1].clone(), 15),
        nss: recv[2]
            .clone()
            .filter(|s| s.len() <= 15 && s.bytes().all(|b| b.is_ascii_digit())),
        department: text(recv[3].clone(), 100),
        position: text(recv[4].clone(), 100),
        daily_salary,
        payroll_type,
        payment_date,
        period_start,
        period_end,
        days_paid,
        perceptions,
        deductions,
        other_payments,
        isr_withheld,
        imss_withheld,
        net,
        lines,
        issues,
    })
}

/// CFDI de nómina ficticio para pruebas y demo (sin sello real).
#[derive(Debug, Clone)]
pub struct Sample<'a> {
    pub uuid: &'a str,
    pub issuer: &'a str,
    pub employee_rfc: &'a str,
    pub name: &'a str,
    pub curp: &'a str,
    pub number: &'a str,
    pub start: &'a str,
    pub end: &'a str,
    pub pay: &'a str,
    /// Sueldo (percepción 001, gravado).
    pub salary: &'a str,
    pub isr: &'a str,
    pub imss: &'a str,
    pub subsidy: &'a str,
}

pub fn sample_xml(s: &Sample<'_>) -> String {
    let d = |v: &str| Decimal::from_str(v).unwrap_or_default();
    let (sal, isr, imss, sub) = (d(s.salary), d(s.isr), d(s.imss), d(s.subsidy));
    let ded = isr + imss;
    let sub_total = sal + sub;
    let total = sub_total - ded;
    let otros = if sub.is_zero() {
        String::new()
    } else {
        format!(
            r#"<nomina12:OtrosPagos><nomina12:OtroPago TipoOtroPago="002" Clave="SUB" Concepto="Subsidio para el empleo" Importe="{sub}"><nomina12:SubsidioAlEmpleo SubsidioCausado="{sub}"/></nomina12:OtroPago></nomina12:OtrosPagos>"#
        )
    };
    let total_otros = if sub.is_zero() {
        String::new()
    } else {
        format!(r#" TotalOtrosPagos="{sub}""#)
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<cfdi:Comprobante xmlns:cfdi="http://www.sat.gob.mx/cfd/4" xmlns:nomina12="http://www.sat.gob.mx/nomina12" xmlns:tfd="http://www.sat.gob.mx/TimbreFiscalDigital"
  Version="4.0" TipoDeComprobante="N" SubTotal="{sub_total}" Descuento="{ded}" Total="{total}" Moneda="MXN" Exportacion="01" MetodoPago="PUE" LugarExpedicion="64000">
  <cfdi:Emisor Rfc="{issuer}" Nombre="EMPRESA FICTICIA" RegimenFiscal="601"/>
  <cfdi:Receptor Rfc="{rfc}" Nombre="{name}" DomicilioFiscalReceptor="64000" RegimenFiscalReceptor="605" UsoCFDI="CN01"/>
  <cfdi:Conceptos><cfdi:Concepto ClaveProdServ="84111505" Cantidad="1" ClaveUnidad="ACT" Descripcion="Pago de nómina" ValorUnitario="{sub_total}" Importe="{sub_total}" Descuento="{ded}" ObjetoImp="01"/></cfdi:Conceptos>
  <cfdi:Complemento>
    <nomina12:Nomina Version="1.2" TipoNomina="O" FechaPago="{pay}" FechaInicialPago="{start}" FechaFinalPago="{end}" NumDiasPagados="15.000" TotalPercepciones="{sal}" TotalDeducciones="{ded}"{total_otros}>
      <nomina12:Emisor RegistroPatronal="Y0000000000"/>
      <nomina12:Receptor Curp="{curp}" NumSeguridadSocial="12345678901" FechaInicioRelLaboral="2024-01-08" Antigüedad="P101W" TipoContrato="01" TipoRegimen="02" NumEmpleado="{number}" Departamento="Obra" Puesto="Residente" PeriodicidadPago="04" SalarioDiarioIntegrado="650.00" ClaveEntFed="NLE"/>
      <nomina12:Percepciones TotalSueldos="{sal}" TotalGravado="{sal}" TotalExento="0.00">
        <nomina12:Percepcion TipoPercepcion="001" Clave="P001" Concepto="Sueldo" ImporteGravado="{sal}" ImporteExento="0.00"/>
      </nomina12:Percepciones>
      <nomina12:Deducciones TotalOtrasDeducciones="{imss}" TotalImpuestosRetenidos="{isr}">
        <nomina12:Deduccion TipoDeduccion="001" Clave="D001" Concepto="IMSS" Importe="{imss}"/>
        <nomina12:Deduccion TipoDeduccion="002" Clave="D002" Concepto="ISR" Importe="{isr}"/>
      </nomina12:Deducciones>
      {otros}
    </nomina12:Nomina>
    <tfd:TimbreFiscalDigital Version="1.1" UUID="{uuid}" FechaTimbrado="{pay}T10:00:00"/>
  </cfdi:Complemento>
</cfdi:Comprobante>"#,
        issuer = s.issuer,
        rfc = s.employee_rfc,
        name = s.name,
        curp = s.curp,
        number = s.number,
        pay = s.pay,
        start = s.start,
        end = s.end,
        uuid = s.uuid,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    pub(crate) fn base() -> Sample<'static> {
        Sample {
            uuid: "1B2C3D4E-5F60-4A7B-8C9D-0E1F2A3B4C5D",
            issuer: "MSE150301AB1",
            employee_rfc: "PEGJ900101AB1",
            name: "JUAN PEREZ GARCIA",
            curp: "PEGJ900101HNLRRN09",
            number: "17",
            start: "2026-12-01",
            end: "2026-12-15",
            pay: "2026-12-15",
            salary: "9750.00",
            isr: "1050.40",
            imss: "245.10",
            subsidy: "0",
        }
    }

    #[test]
    fn parses_receipt_and_totals() {
        let p = parse(sample_xml(&base()).as_bytes()).expect("nómina");
        assert_eq!(p.employee_rfc, "PEGJ900101AB1");
        assert_eq!(p.issuer_rfc, "MSE150301AB1");
        assert_eq!(p.payroll_type, 'O');
        assert_eq!(p.perceptions, dec!(9750.00));
        assert_eq!(p.isr_withheld, dec!(1050.40));
        assert_eq!(p.imss_withheld, dec!(245.10));
        assert_eq!(p.net, dec!(8454.50));
        assert_eq!(p.days_paid, dec!(15.000));
        assert_eq!(p.lines.len(), 3);
        assert_eq!(p.curp.as_deref(), Some("PEGJ900101HNLRRN09"));
        assert!(p.issues.is_empty(), "{:?}", p.issues);
    }

    #[test]
    fn subsidy_is_other_payment() {
        let s = Sample {
            salary: "3000.00",
            isr: "0.00",
            imss: "80.00",
            subsidy: "120.00",
            ..base()
        };
        let p = parse(sample_xml(&s).as_bytes()).expect("nómina");
        assert_eq!(p.other_payments, dec!(120.00));
        assert_eq!(p.net, dec!(3040.00));
        assert!(p.issues.is_empty(), "{:?}", p.issues);
    }

    #[test]
    fn inconsistent_totals_become_issues() {
        let x = sample_xml(&base()).replace("Total=\"8454.50\"", "Total=\"8500.00\"");
        let p = parse(x.as_bytes()).expect("se importa con observaciones");
        assert_eq!(p.issues.len(), 1, "{:?}", p.issues);
        assert!(p.issues[0].starts_with("neto"));
    }

    #[test]
    fn rejects_wrong_documents() {
        let ok = sample_xml(&base());
        let ingreso = ok.replace("TipoDeComprobante=\"N\"", "TipoDeComprobante=\"I\"");
        assert!(parse(ingreso.as_bytes()).is_err());
        let v11 = ok.replace("Version=\"1.2\"", "Version=\"1.1\"");
        assert!(parse(v11.as_bytes()).is_err());
        let usd = ok.replace("Moneda=\"MXN\"", "Moneda=\"USD\"");
        assert!(parse(usd.as_bytes()).is_err());
        let no_tfd = ok.replace("TimbreFiscalDigital", "Otro");
        assert!(parse(no_tfd.as_bytes()).is_err());
        let moral = ok.replace("Rfc=\"PEGJ900101AB1\"", "Rfc=\"CFN180710Q42\"");
        assert!(parse(moral.as_bytes()).is_err());
        let neg = ok.replace("ImporteGravado=\"9750.00\"", "ImporteGravado=\"-1\"");
        assert!(parse(neg.as_bytes()).is_err());
        let doctype = ok.replacen(
            "<cfdi:Comprobante",
            "<!DOCTYPE r [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><cfdi:Comprobante",
            1,
        );
        assert_eq!(
            parse(doctype.as_bytes()),
            Err("DOCTYPE no permitido".into())
        );
        assert!(parse(b"<a><b></a>").is_err());
    }
}
